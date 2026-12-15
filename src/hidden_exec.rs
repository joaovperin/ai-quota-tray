use serde::{Deserialize, Serialize};
use std::ffi::{c_void, OsStr};
use std::fs::File;
use std::io::Read;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::FromRawHandle;
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};
use windows_sys::Win32::Foundation::{
    CloseHandle, SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE,
    WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};
use windows_sys::Win32::System::Console::{
    ClosePseudoConsole, CreatePseudoConsole, COORD, HPCON,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::StationsAndDesktops::{CloseDesktop, CreateDesktopW, HDESK};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
    InitializeProcThreadAttributeList, ResumeThread, TerminateProcess, UpdateProcThreadAttribute,
    WaitForSingleObject, CREATE_NO_WINDOW, CREATE_SUSPENDED, EXTENDED_STARTUPINFO_PRESENT,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, STARTF_USESHOWWINDOW, STARTF_USESTDHANDLES,
    STARTUPINFOEXW, STARTUPINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

/// Permissões completas de desktop Win32 (`DESKTOP_ALL_ACCESS` = `STANDARD_RIGHTS_REQUIRED | 0x1FF`).
const DESKTOP_ALL_ACCESS: u32 = 0x000F_01FF;

static DESKTOP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecStrategy {
    CreateNoWindow,
    HiddenDesktop,
    ConPty,
    ConPtyHiddenDesktop,
}

impl Default for ExecStrategy {
    fn default() -> Self {
        Self::HiddenDesktop
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecStrategyInfo {
    pub id: ExecStrategy,
    pub label: &'static str,
    pub badge: &'static str,
    pub description: &'static str,
}

impl ExecStrategy {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::CreateNoWindow => "create_no_window",
            Self::HiddenDesktop => "hidden_desktop",
            Self::ConPty => "conpty",
            Self::ConPtyHiddenDesktop => "conpty_hidden_desktop",
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            Self::CreateNoWindow => "CREATE_NO_WINDOW (Headless)",
            Self::HiddenDesktop => "Desktop Oculto (CreateDesktopW)",
            Self::ConPty => "ConPTY (Pseudo Console)",
            Self::ConPtyHiddenDesktop => "ConPTY + Desktop Oculto",
        }
    }

    pub fn all_infos() -> Vec<ExecStrategyInfo> {
        vec![
            ExecStrategyInfo {
                id: Self::CreateNoWindow,
                label: "1. CREATE_NO_WINDOW",
                badge: "Baseline",
                description: "Modo headless padrão do Win32. Leve, mas subprocessos que forçam CREATE_NEW_CONSOLE ou DETACHED_PROCESS ainda podem piscar.",
            },
            ExecStrategyInfo {
                id: Self::HiddenDesktop,
                label: "2. Desktop Oculto",
                badge: "Isolamento",
                description: "Executa toda a árvore de processos em um desktop Win32 invisível (CreateDesktopW). Qualquer janela de filho/neto nasce fora da tela.",
            },
            ExecStrategyInfo {
                id: Self::ConPty,
                label: "3. ConPTY (Pseudo Console)",
                badge: "Win10/11",
                description: "Anexa um terminal virtual headless real via CreatePseudoConsole, evitando janela de console e delegação para o Windows Terminal.",
            },
            ExecStrategyInfo {
                id: Self::ConPtyHiddenDesktop,
                label: "4. ConPTY + Desktop Oculto",
                badge: "Blindagem Dupla",
                description: "Combina Pseudo Console + Desktop Win32 invisível. Bloqueia tanto o handoff do Windows Terminal quanto janelas de subprocessos.",
            },
        ]
    }

    fn uses_conpty(self) -> bool {
        matches!(self, Self::ConPty | Self::ConPtyHiddenDesktop)
    }

    fn uses_hidden_desktop(self) -> bool {
        matches!(self, Self::HiddenDesktop | Self::ConPtyHiddenDesktop)
    }
}

pub struct HiddenOutput {
    pub exit_code: u32,
    pub stdout: String,
    pub stderr: String,
}

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

fn quote_arg(a: &str) -> String {
    if a.is_empty() {
        return "\"\"".to_string();
    }
    if a.contains([' ', '\t', '"']) {
        format!("\"{}\"", a.replace('"', "\\\""))
    } else {
        a.to_string()
    }
}

unsafe fn create_kill_on_close_job() -> HANDLE {
    let job = CreateJobObjectW(ptr::null(), ptr::null());
    if job.is_null() {
        return ptr::null_mut();
    }
    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    let ok = SetInformationJobObject(
        job,
        JobObjectExtendedLimitInformation,
        &info as *const _ as *const c_void,
        std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
    );
    if ok == 0 {
        CloseHandle(job);
        return ptr::null_mut();
    }
    job
}

struct HiddenDesktopGuard {
    handle: HDESK,
    name_wide: Vec<u16>,
}

impl HiddenDesktopGuard {
    unsafe fn create() -> Result<Self, String> {
        let seq = DESKTOP_SEQ.fetch_add(1, Ordering::Relaxed);
        let name = format!("AIQuotaHidden_{}_{}", std::process::id(), seq);
        let name_wide = to_wide_null(&name);
        let handle = CreateDesktopW(
            name_wide.as_ptr(),
            ptr::null(),
            ptr::null(),
            0,
            DESKTOP_ALL_ACCESS,
            ptr::null(),
        );
        if handle.is_null() {
            return Err(format!(
                "CreateDesktopW falhou ao criar desktop oculto `{}`: {}",
                name,
                std::io::Error::last_os_error()
            ));
        }
        Ok(Self { handle, name_wide })
    }
}

impl Drop for HiddenDesktopGuard {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                CloseDesktop(self.handle);
            }
            self.handle = ptr::null_mut();
        }
    }
}

struct ConPtyGuard {
    hpc: HPCON,
    pty_in_write: HANDLE,
    drain_thread: Option<std::thread::JoinHandle<()>>,
}

impl ConPtyGuard {
    unsafe fn create() -> Result<Self, String> {
        let mut pty_in_read: HANDLE = ptr::null_mut();
        let mut pty_in_write: HANDLE = ptr::null_mut();
        if CreatePipe(&mut pty_in_read, &mut pty_in_write, ptr::null(), 0) == 0 {
            return Err(format!(
                "Falha ao criar pipe de entrada do ConPTY: {}",
                std::io::Error::last_os_error()
            ));
        }

        let mut pty_out_read: HANDLE = ptr::null_mut();
        let mut pty_out_write: HANDLE = ptr::null_mut();
        if CreatePipe(&mut pty_out_read, &mut pty_out_write, ptr::null(), 0) == 0 {
            CloseHandle(pty_in_read);
            CloseHandle(pty_in_write);
            return Err(format!(
                "Falha ao criar pipe de saída do ConPTY: {}",
                std::io::Error::last_os_error()
            ));
        }

        let mut hpc: HPCON = 0;
        let size = COORD { X: 120, Y: 30 };
        let hr = CreatePseudoConsole(size, pty_in_read, pty_out_write, 0, &mut hpc);

        // O ConPTY duplica os handles internamente; fechamos os lados dele no pai imediatamente.
        CloseHandle(pty_in_read);
        CloseHandle(pty_out_write);

        if hr != 0 || hpc == 0 {
            CloseHandle(pty_in_write);
            CloseHandle(pty_out_read);
            return Err(format!(
                "CreatePseudoConsole falhou (HRESULT=0x{:08X}).",
                hr as u32
            ));
        }

        // Drena continuamente a saída do ConPTY para evitar bloqueio se algum filho escrever em CONOUT$.
        let pty_out_file = File::from_raw_handle(pty_out_read as _);
        let drain_thread = std::thread::spawn(move || {
            let mut f = pty_out_file;
            let mut sink = [0u8; 4096];
            while let Ok(n) = f.read(&mut sink) {
                if n == 0 {
                    break;
                }
            }
        });

        Ok(Self {
            hpc,
            pty_in_write,
            drain_thread: Some(drain_thread),
        })
    }

    /// Fecha o ConPTY na ordem segura (fecha input -> ClosePseudoConsole -> aguarda EOF da thread drenadora).
    fn shutdown(&mut self) {
        unsafe {
            if !self.pty_in_write.is_null() {
                CloseHandle(self.pty_in_write);
                self.pty_in_write = ptr::null_mut();
            }
            if self.hpc != 0 {
                ClosePseudoConsole(self.hpc);
                self.hpc = 0;
            }
        }
        if let Some(t) = self.drain_thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for ConPtyGuard {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Executa um comando de console usando a estratégia selecionada em runtime,
/// capturando `stdout`/`stderr` limpos em pipes dedicados e encerrando toda a árvore
/// de processos via Job Object ao concluir ou em caso de timeout.
pub fn run_hidden_command_with_strategy(
    program: &str,
    args: &[&str],
    timeout_ms: u32,
    strategy: ExecStrategy,
) -> Result<HiddenOutput, String> {
    let mut cmd_parts = vec![quote_arg(program)];
    for a in args {
        cmd_parts.push(quote_arg(a));
    }
    let mut cmd_line = to_wide_null(&cmd_parts.join(" "));

    unsafe {
        // 1. Recursos opcionais conforme a estratégia escolhida
        let mut desktop_guard = if strategy.uses_hidden_desktop() {
            Some(HiddenDesktopGuard::create()?)
        } else {
            None
        };

        let mut conpty_guard = if strategy.uses_conpty() {
            Some(ConPtyGuard::create()?)
        } else {
            None
        };

        // 2. Pipes de stdout/stderr limpos e stdin NUL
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

        let mut inherit_handles: Vec<HANDLE> = Vec::with_capacity(3);
        inherit_handles.push(stdout_write);
        inherit_handles.push(stderr_write);
        if stdin_nul != INVALID_HANDLE_VALUE {
            inherit_handles.push(stdin_nul);
        }

        // 3. Lista de atributos de processo (HANDLE_LIST + opcionalmente PSEUDOCONSOLE)
        let attr_count: u32 = if conpty_guard.is_some() { 2 } else { 1 };
        let mut attr_size: usize = 0;
        InitializeProcThreadAttributeList(ptr::null_mut(), attr_count, 0, &mut attr_size);
        let word_count = (attr_size + std::mem::size_of::<usize>() - 1) / std::mem::size_of::<usize>();
        let mut attr_buf: Vec<usize> = vec![0usize; word_count.max(1)];
        let attr_list: LPPROC_THREAD_ATTRIBUTE_LIST =
            attr_buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;

        let mut attr_ready = InitializeProcThreadAttributeList(attr_list, attr_count, 0, &mut attr_size) != 0;
        if attr_ready {
            attr_ready = UpdateProcThreadAttribute(
                attr_list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                inherit_handles.as_mut_ptr() as *mut c_void,
                inherit_handles.len() * std::mem::size_of::<HANDLE>(),
                ptr::null_mut(),
                ptr::null_mut(),
            ) != 0;
        }
        if attr_ready {
            if let Some(ref pty) = conpty_guard {
                // Atenção Win32: em PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE passa-se o PRÓPRIO handle HPCON, não &hpc.
                attr_ready = UpdateProcThreadAttribute(
                    attr_list,
                    0,
                    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                    pty.hpc as *mut c_void,
                    std::mem::size_of::<HPCON>(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                ) != 0;
            }
        }

        if strategy.uses_conpty() && !attr_ready {
            DeleteProcThreadAttributeList(attr_list);
            CloseHandle(stdout_write);
            CloseHandle(stderr_write);
            CloseHandle(stdout_read);
            CloseHandle(stderr_read);
            if stdin_nul != INVALID_HANDLE_VALUE {
                CloseHandle(stdin_nul);
            }
            return Err(format!(
                "Falha ao configurar PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE: {}",
                std::io::Error::last_os_error()
            ));
        }

        // 4. STARTUPINFOEXW
        let mut si_ex: STARTUPINFOEXW = std::mem::zeroed();
        si_ex.StartupInfo.cb = if attr_ready {
            std::mem::size_of::<STARTUPINFOEXW>() as u32
        } else {
            std::mem::size_of::<STARTUPINFOW>() as u32
        };
        si_ex.StartupInfo.dwFlags = STARTF_USESHOWWINDOW | STARTF_USESTDHANDLES;
        si_ex.StartupInfo.wShowWindow = SW_HIDE as u16;
        si_ex.StartupInfo.hStdInput = if stdin_nul != INVALID_HANDLE_VALUE {
            stdin_nul
        } else {
            ptr::null_mut()
        };
        si_ex.StartupInfo.hStdOutput = stdout_write;
        si_ex.StartupInfo.hStdError = stderr_write;

        if let Some(ref mut desk) = desktop_guard {
            si_ex.StartupInfo.lpDesktop = desk.name_wide.as_mut_ptr();
        }
        if attr_ready {
            si_ex.lpAttributeList = attr_list;
        }

        // 5. Creation flags
        // Com ConPTY NÃO passamos CREATE_NO_WINDOW (o ConPTY já é o console headless do processo).
        let job = create_kill_on_close_job();
        let mut creation_flags = CREATE_SUSPENDED;
        if !strategy.uses_conpty() {
            creation_flags |= CREATE_NO_WINDOW;
        }
        if attr_ready {
            creation_flags |= EXTENDED_STARTUPINFO_PRESENT;
        }

        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let created = CreateProcessW(
            ptr::null(),
            cmd_line.as_mut_ptr(),
            ptr::null(),
            ptr::null(),
            1,
            creation_flags,
            ptr::null(),
            ptr::null(),
            &si_ex.StartupInfo,
            &mut pi,
        );

        if attr_ready {
            DeleteProcThreadAttributeList(attr_list);
        }
        CloseHandle(stdout_write);
        CloseHandle(stderr_write);
        if stdin_nul != INVALID_HANDLE_VALUE {
            CloseHandle(stdin_nul);
        }

        if created == 0 {
            let err = std::io::Error::last_os_error();
            if !job.is_null() {
                CloseHandle(job);
            }
            CloseHandle(stdout_read);
            CloseHandle(stderr_read);
            if let Some(ref mut pty) = conpty_guard {
                pty.shutdown();
            }
            drop(desktop_guard);
            return Err(format!(
                "Falha ao executar `{}` (modo {}): {}",
                program,
                strategy.display_name(),
                err
            ));
        }

        let assigned_to_job = !job.is_null() && AssignProcessToJobObject(job, pi.hProcess) != 0;
        ResumeThread(pi.hThread);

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
            if assigned_to_job {
                TerminateJobObject(job, 1);
            } else {
                TerminateProcess(pi.hProcess, 1);
            }
            let _ = WaitForSingleObject(pi.hProcess, 2_000);
            CloseHandle(pi.hThread);
            CloseHandle(pi.hProcess);
            if !job.is_null() {
                CloseHandle(job);
            }
            if let Some(ref mut pty) = conpty_guard {
                pty.shutdown();
            }
            drop(desktop_guard);
            let _ = out_thread.join();
            let _ = err_thread.join();
            return Err(format!(
                "Tempo limite ({}s) excedido ao aguardar `{}` (modo {}).",
                timeout_ms / 1000,
                program,
                strategy.display_name()
            ));
        }

        let mut exit_code: u32 = 1;
        GetExitCodeProcess(pi.hProcess, &mut exit_code);
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);

        // Encerra quaisquer subprocessos órfãos da mesma árvore antes de aguardar EOF dos pipes
        if !job.is_null() {
            CloseHandle(job);
        }
        // Fecha o ConPTY antes de encerrar/limpar desktop
        if let Some(ref mut pty) = conpty_guard {
            pty.shutdown();
        }
        drop(desktop_guard);

        let stdout = out_thread.join().unwrap_or_default();
        let stderr = err_thread.join().unwrap_or_default();

        Ok(HiddenOutput {
            exit_code,
            stdout,
            stderr,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_arguments_safely() {
        assert_eq!(quote_arg("usage"), "usage");
        assert_eq!(quote_arg(""), "\"\"");
        assert_eq!(
            quote_arg("C:\\Program Files\\agy.exe"),
            "\"C:\\Program Files\\agy.exe\""
        );
    }

    #[test]
    fn all_strategies_capture_stdout_cleanly() {
        let strategies = [
            ExecStrategy::CreateNoWindow,
            ExecStrategy::HiddenDesktop,
            ExecStrategy::ConPty,
            ExecStrategy::ConPtyHiddenDesktop,
        ];

        for strategy in strategies {
            let out = run_hidden_command_with_strategy(
                "cmd.exe",
                &["/c", "echo", "hello_headless"],
                10_000,
                strategy,
            )
            .unwrap_or_else(|e| panic!("Estratégia {:?} falhou: {}", strategy, e));
            assert_eq!(out.exit_code, 0, "exit_code inesperado em {:?}", strategy);
            assert!(
                out.stdout.contains("hello_headless"),
                "stdout inesperado em {:?}: {:?}",
                strategy,
                out.stdout
            );
        }
    }

    #[test]
    fn all_strategies_terminate_cleanly_on_timeout() {
        let strategies = [
            ExecStrategy::CreateNoWindow,
            ExecStrategy::HiddenDesktop,
            ExecStrategy::ConPty,
            ExecStrategy::ConPtyHiddenDesktop,
        ];

        for strategy in strategies {
            let res = run_hidden_command_with_strategy(
                "powershell.exe",
                &["-NoProfile", "-Command", "Start-Sleep -Seconds 5"],
                300,
                strategy,
            );
            assert!(
                res.is_err(),
                "Timeout deveria falhar em {:?}",
                strategy
            );
        }
    }
}
