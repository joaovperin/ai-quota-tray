use std::ffi::OsStr;
use std::fs::File;
use std::io::Read;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::FromRawHandle;
use std::ptr;
use windows_sys::Win32::Foundation::{
    CloseHandle, SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE,
    WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CreateProcessW, GetExitCodeProcess, WaitForSingleObject, CREATE_NEW_CONSOLE,
    PROCESS_INFORMATION, STARTF_USESHOWWINDOW, STARTF_USESTDHANDLES, STARTUPINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

pub struct HiddenOutput {
    pub exit_code: u32,
    pub stdout: String,
    pub stderr: String,
}

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

fn quote_arg(a: &str) -> String {
    if a.contains([' ', '\t', '"']) {
        format!("\"{}\"", a.replace('"', "\\\""))
    } else {
        a.to_string()
    }
}

/// Executa um programa de console com um console oculto herdável (`CREATE_NEW_CONSOLE` + `SW_HIDE`)
/// e pipes redirecionados (`stdout`/`stderr`), evitando a piscada de janela de terminal
/// quando o processo pai dispara processos-filhos (como `language_server_windows_x64.exe`).
pub fn run_hidden_with_inherited_console(
    program: &str,
    args: &[&str],
    timeout_ms: u32,
) -> Result<HiddenOutput, String> {
    let mut cmd_parts = vec![quote_arg(program)];
    for a in args {
        cmd_parts.push(quote_arg(a));
    }
    let mut cmd_line = to_wide_null(&cmd_parts.join(" "));

    unsafe {
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: ptr::null_mut(),
            bInheritHandle: 1,
        };

        let mut stdout_read: HANDLE = ptr::null_mut();
        let mut stdout_write: HANDLE = ptr::null_mut();
        if CreatePipe(&mut stdout_read, &mut stdout_write, &sa, 0) == 0 {
            return Err(format!(
                "Falha ao criar pipe stdout: {}",
                std::io::Error::last_os_error()
            ));
        }
        SetHandleInformation(stdout_read, HANDLE_FLAG_INHERIT, 0);

        let mut stderr_read: HANDLE = ptr::null_mut();
        let mut stderr_write: HANDLE = ptr::null_mut();
        if CreatePipe(&mut stderr_read, &mut stderr_write, &sa, 0) == 0 {
            CloseHandle(stdout_read);
            CloseHandle(stdout_write);
            return Err(format!(
                "Falha ao criar pipe stderr: {}",
                std::io::Error::last_os_error()
            ));
        }
        SetHandleInformation(stderr_read, HANDLE_FLAG_INHERIT, 0);

        let nul_name = to_wide_null("NUL");
        let stdin_nul = CreateFileW(
            nul_name.as_ptr(),
            FILE_GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            &sa,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            ptr::null_mut(),
        );

        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        si.dwFlags = STARTF_USESHOWWINDOW | STARTF_USESTDHANDLES;
        si.wShowWindow = SW_HIDE as u16;
        si.hStdInput = if stdin_nul != INVALID_HANDLE_VALUE {
            stdin_nul
        } else {
            ptr::null_mut()
        };
        si.hStdOutput = stdout_write;
        si.hStdError = stderr_write;

        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();

        let created = CreateProcessW(
            ptr::null(),
            cmd_line.as_mut_ptr(),
            ptr::null(),
            ptr::null(),
            1,
            CREATE_NEW_CONSOLE,
            ptr::null(),
            ptr::null(),
            &si,
            &mut pi,
        );

        CloseHandle(stdout_write);
        CloseHandle(stderr_write);
        if stdin_nul != INVALID_HANDLE_VALUE {
            CloseHandle(stdin_nul);
        }

        if created == 0 {
            let err = std::io::Error::last_os_error();
            CloseHandle(stdout_read);
            CloseHandle(stderr_read);
            return Err(format!("Falha ao executar `{}`: {}", program, err));
        }

        let out_file = File::from_raw_handle(stdout_read as _);
        let err_file = File::from_raw_handle(stderr_read as _);

        let out_thread = std::thread::spawn(move || {
            let mut f = out_file;
            let mut buf = Vec::new();
            let _ = f.read_to_end(&mut buf);
            String::from_utf8_lossy(&buf).to_string()
        });

        let err_thread = std::thread::spawn(move || {
            let mut f = err_file;
            let mut buf = Vec::new();
            let _ = f.read_to_end(&mut buf);
            String::from_utf8_lossy(&buf).to_string()
        });

        let wait_res = WaitForSingleObject(pi.hProcess, timeout_ms);
        if wait_res == WAIT_TIMEOUT {
            CloseHandle(pi.hThread);
            CloseHandle(pi.hProcess);
            return Err(format!(
                "Tempo limite ({}s) excedido ao aguardar `{}`.",
                timeout_ms / 1000,
                program
            ));
        }

        let mut exit_code: u32 = 1;
        GetExitCodeProcess(pi.hProcess, &mut exit_code);
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);

        let stdout = out_thread.join().unwrap_or_default();
        let stderr = err_thread.join().unwrap_or_default();

        Ok(HiddenOutput {
            exit_code,
            stdout,
            stderr,
        })
    }
}
