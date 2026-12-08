use std::env;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x08000000;

fn startup_shortcut_path() -> Option<PathBuf> {
    let appdata = env::var("APPDATA").ok()?;
    Some(
        PathBuf::from(appdata)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("Startup")
            .join("AI Quota Tray.lnk"),
    )
}

pub fn is_autostart_enabled() -> bool {
    startup_shortcut_path()
        .map(|p| p.exists())
        .unwrap_or(false)
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    let lnk = startup_shortcut_path()
        .ok_or_else(|| "Não foi possível localizar a pasta Startup do Windows.".to_string())?;

    if !enabled {
        if lnk.exists() {
            fs::remove_file(&lnk)
                .map_err(|e| format!("Falha ao remover atalho da inicialização: {}", e))?;
        }
        return Ok(());
    }

    let exe = env::current_exe()
        .map_err(|e| format!("Falha ao obter caminho do executável: {}", e))?;
    let exe_str = exe.to_string_lossy().replace('\'', "''");
    let work_dir = exe
        .parent()
        .map(|p| p.to_string_lossy().replace('\'', "''"))
        .unwrap_or_default();
    let lnk_str = lnk.to_string_lossy().replace('\'', "''");

    let ps = format!(
        "$ws = New-Object -ComObject WScript.Shell; \
         $sc = $ws.CreateShortcut('{lnk}'); \
         $sc.TargetPath = '{exe}'; \
         $sc.Arguments = '--minimized'; \
         $sc.WorkingDirectory = '{wd}'; \
         $sc.IconLocation = '{exe},0'; \
         $sc.Description = 'AI Quota Tray - Monitor de Quota de IA'; \
         $sc.Save()",
        lnk = lnk_str,
        exe = exe_str,
        wd = work_dir
    );

    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Falha ao criar atalho de inicialização: {}", e))?;

    if !out.status.success() {
        return Err(format!(
            "Erro ao configurar inicialização automática: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(())
}
