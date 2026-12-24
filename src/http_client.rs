use std::ffi::{c_void, OsStr};
use std::os::windows::ffi::OsStrExt;
use std::ptr;
use windows_sys::Win32::Networking::WinHttp::{
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
    WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE,
    WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024; // 2 MiB

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

struct WinHttpHandle(*mut c_void);

impl WinHttpHandle {
    fn new(raw: *mut c_void) -> Option<Self> {
        if raw.is_null() {
            None
        } else {
            Some(Self(raw))
        }
    }

    fn as_ptr(&self) -> *mut c_void {
        self.0
    }
}

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
            self.0 = ptr::null_mut();
        }
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

#[derive(Debug, PartialEq, Eq)]
struct ParsedUrl<'a> {
    secure: bool,
    host: &'a str,
    port: u16,
    path_and_query: &'a str,
}

fn parse_url(url: &str) -> Result<ParsedUrl<'_>, String> {
    let (secure, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(format!("URL inválida (esperado http:// ou https://): {}", url));
    };

    let (authority, path_and_query) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };

    if authority.is_empty() {
        return Err(format!("URL sem host: {}", url));
    }

    let default_port = if secure { 443 } else { 80 };
    let (host, port) = if let Some((h, p_str)) = authority.rsplit_once(':') {
        let p = p_str
            .parse::<u16>()
            .map_err(|_| format!("Porta inválida na URL: {}", url))?;
        (h, p)
    } else {
        (authority, default_port)
    };

    Ok(ParsedUrl {
        secure,
        host,
        port,
        path_and_query,
    })
}

/// Executa uma requisição HTTP(S) GET usando WinHTTP nativo do Windows
/// (TLS Schannel nativo, proxy automático do sistema, zero spawn de processo).
pub fn get_json(
    url: &str,
    user_agent: &str,
    headers: &[(&str, &str)],
    timeout_ms: i32,
) -> Result<HttpResponse, String> {
    let (status, bytes) = get_bytes(url, user_agent, headers, timeout_ms, MAX_RESPONSE_BYTES)?;
    Ok(HttpResponse { status, body: String::from_utf8_lossy(&bytes).into_owned() })
}

pub fn get_bytes(
    url: &str,
    user_agent: &str,
    headers: &[(&str, &str)],
    timeout_ms: i32,
    max_bytes: usize,
) -> Result<(u16, Vec<u8>), String> {
    let parsed = parse_url(url)?;
    let ua_w = to_wide_null(user_agent);
    let host_w = to_wide_null(parsed.host);
    let verb_w = to_wide_null("GET");
    let path_w = to_wide_null(parsed.path_and_query);

    unsafe {
        let session_raw = WinHttpOpen(
            ua_w.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            ptr::null(),
            ptr::null(),
            0,
        );
        let session = WinHttpHandle::new(session_raw)
            .or_else(|| {
                WinHttpHandle::new(WinHttpOpen(
                    ua_w.as_ptr(),
                    WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                    ptr::null(),
                    ptr::null(),
                    0,
                ))
            })
            .ok_or_else(|| {
                format!(
                    "Falha ao abrir sessão WinHTTP: {}",
                    std::io::Error::last_os_error()
                )
            })?;

        let resolve_ms = timeout_ms.min(10_000).max(2_000);
        let connect_ms = timeout_ms.min(10_000).max(2_000);
        let send_ms = timeout_ms.max(5_000);
        let recv_ms = timeout_ms.max(5_000);
        let _ = WinHttpSetTimeouts(session.as_ptr(), resolve_ms, connect_ms, send_ms, recv_ms);

        let connect = WinHttpHandle::new(WinHttpConnect(
            session.as_ptr(),
            host_w.as_ptr(),
            parsed.port,
            0,
        ))
        .ok_or_else(|| {
            format!(
                "Falha ao conectar em {}: {}",
                parsed.host,
                std::io::Error::last_os_error()
            )
        })?;

        let flags = if parsed.secure { WINHTTP_FLAG_SECURE } else { 0 };
        let request = WinHttpHandle::new(WinHttpOpenRequest(
            connect.as_ptr(),
            verb_w.as_ptr(),
            path_w.as_ptr(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            flags,
        ))
        .ok_or_else(|| {
            format!(
                "Falha ao abrir requisição HTTP para {}: {}",
                parsed.host,
                std::io::Error::last_os_error()
            )
        })?;

        for (k, v) in headers {
            let line = format!("{}: {}\r\n", k, v);
            let line_w = to_wide_null(&line);
            let ok = WinHttpAddRequestHeaders(
                request.as_ptr(),
                line_w.as_ptr(),
                u32::MAX,
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            );
            if ok == 0 {
                return Err(format!(
                    "Falha ao adicionar header `{}`: {}",
                    k,
                    std::io::Error::last_os_error()
                ));
            }
        }

        if WinHttpSendRequest(
            request.as_ptr(),
            ptr::null(),
            0,
            ptr::null(),
            0,
            0,
            0,
        ) == 0
        {
            return Err(format!(
                "Falha de rede ao consultar {}: {}",
                parsed.host,
                std::io::Error::last_os_error()
            ));
        }

        if WinHttpReceiveResponse(request.as_ptr(), ptr::null_mut()) == 0 {
            return Err(format!(
                "Sem resposta de {}: {}",
                parsed.host,
                std::io::Error::last_os_error()
            ));
        }

        let mut status_code: u32 = 0;
        let mut status_len: u32 = std::mem::size_of::<u32>() as u32;
        if WinHttpQueryHeaders(
            request.as_ptr(),
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            ptr::null(),
            &mut status_code as *mut u32 as *mut c_void,
            &mut status_len,
            ptr::null_mut(),
        ) == 0
        {
            return Err(format!(
                "Falha ao ler status HTTP de {}: {}",
                parsed.host,
                std::io::Error::last_os_error()
            ));
        }

        let mut body_bytes: Vec<u8> = Vec::new();
        loop {
            let mut avail: u32 = 0;
            if WinHttpQueryDataAvailable(request.as_ptr(), &mut avail) == 0 {
                return Err(format!(
                    "Falha ao ler resposta de {}: {}",
                    parsed.host,
                    std::io::Error::last_os_error()
                ));
            }
            if avail == 0 {
                break;
            }
            if body_bytes.len().saturating_add(avail as usize) > max_bytes {
                return Err(format!(
                    "Resposta de {} excedeu o limite seguro de {} bytes.",
                    parsed.host, max_bytes
                ));
            }

            let mut chunk = vec![0u8; avail as usize];
            let mut read: u32 = 0;
            if WinHttpReadData(
                request.as_ptr(),
                chunk.as_mut_ptr() as *mut c_void,
                avail,
                &mut read,
            ) == 0
            {
                return Err(format!(
                    "Falha ao baixar corpo HTTP de {}: {}",
                    parsed.host,
                    std::io::Error::last_os_error()
                ));
            }
            if read == 0 {
                break;
            }
            body_bytes.extend_from_slice(&chunk[..read as usize]);
        }

        Ok((status_code.min(u16::MAX as u32) as u16, body_bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_https_and_http_urls() {
        let u1 = parse_url("https://chatgpt.com/backend-api/wham/usage").unwrap();
        assert!(u1.secure);
        assert_eq!(u1.host, "chatgpt.com");
        assert_eq!(u1.port, 443);
        assert_eq!(u1.path_and_query, "/backend-api/wham/usage");

        let u2 = parse_url("https://api.anthropic.com/api/oauth/usage?foo=1").unwrap();
        assert!(u2.secure);
        assert_eq!(u2.host, "api.anthropic.com");
        assert_eq!(u2.port, 443);
        assert_eq!(u2.path_and_query, "/api/oauth/usage?foo=1");

        let u3 = parse_url("http://127.0.0.1:8080/health").unwrap();
        assert!(!u3.secure);
        assert_eq!(u3.host, "127.0.0.1");
        assert_eq!(u3.port, 8080);
        assert_eq!(u3.path_and_query, "/health");

        assert!(parse_url("ftp://example.com/a").is_err());
    }
}
