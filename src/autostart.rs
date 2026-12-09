use std::env;
use std::path::PathBuf;
use std::process::Command;

pub fn startup_folder_path() -> Option<PathBuf> {
    let appdata = env::var("APPDATA").ok()?;
    Some(
        PathBuf::from(appdata)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("Startup"),
    )
}

pub fn is_autostart_enabled() -> bool {
    startup_folder_path()
        .map(|dir| {
            dir.join("AI Quota Tray.lnk").exists()
                || dir.join("AI Quota Tray.exe").exists()
        })
        .unwrap_or(false)
}

/// Abre a pasta "Inicializar" (Startup) do Windows no Explorer para o usuário
/// arrastar um atalho manualmente caso queira iniciar com o Windows
/// (evita scripts ocultos que disparam falso-positivo de persistência no Windows Defender).
pub fn open_startup_folder() -> Result<(), String> {
    let dir = startup_folder_path()
        .ok_or_else(|| "Não foi possível localizar a pasta Startup do Windows.".to_string())?;
    Command::new("explorer.exe")
        .arg(&dir)
        .spawn()
        .map_err(|e| format!("Falha ao abrir pasta Inicializar: {}", e))?;
    Ok(())
}
