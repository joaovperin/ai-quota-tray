use crate::{config, http_client};
use chrono::Utc;
use semver::Version;
use serde::{Deserialize, Serialize};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::{env, fs};

const REPO: &str = "joaovperin/ai-quota-tray";
const AGENT: &str = concat!("AI-Quota-Tray/", env!("CARGO_PKG_VERSION"));
const DAY: i64 = 86_400;
const MAX_ASSET_BYTES: usize = 64 * 1024 * 1024;
const CERT_SHA256: &str = "14135E853DB467C89E11261A926CA06FC212EF4F6E4B7ACF94D7DCE94D8980A1";

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Updater {
    pub busy: bool,
    pub available: Option<Update>,
    pub error: Option<String>,
    pub checked_at: Option<i64>,
    #[serde(skip)]
    pub notified: Option<Version>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Update {
    pub version: Version,
    pub release_url: String,
    pub installable: bool,
    #[serde(skip)]
    asset: Option<Asset>,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize, Clone)]
struct Asset {
    name: String,
    state: String,
    size: usize,
    digest: Option<String>,
    browser_download_url: String,
}

#[derive(Deserialize, Serialize)]
struct Cache {
    checked_at: i64,
    response: String,
}

impl Updater {
    pub fn load() -> Self {
        let dir = config::data_dir();
        let cached = fs::read(dir.join("update-check.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Cache>(&bytes).ok())
            .filter(|cache| {
                (0..DAY).contains(&Utc::now().timestamp().saturating_sub(cache.checked_at))
            });
        let mut state = Self::default();
        if let Some(cache) = cached {
            if let Ok(available) = parse_release(&cache.response, &installed_version()) {
                state.checked_at = Some(cache.checked_at);
                state.available = available;
            }
        }
        let error_file = dir.join("update-error.txt");
        if let Ok(error) = fs::read_to_string(&error_file) {
            state.error = Some(format!(
                "Falha ao instalar a atualização. {}",
                error.trim_start_matches('\u{feff}').trim()
            ));
            let _ = fs::remove_file(error_file);
        }
        state
    }

    pub fn daily_check_due(&self) -> bool {
        self.checked_at
            .is_none_or(|last| Utc::now().timestamp().saturating_sub(last) >= DAY)
    }
}

fn installed_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo package version")
}

fn parse_release(response: &str, installed: &Version) -> Result<Option<Update>, String> {
    let release: Release =
        serde_json::from_str(response).map_err(|_| "Resposta de releases do GitHub inválida.")?;
    let tag = release.tag_name;
    let version = Version::parse(tag.strip_prefix('v').unwrap_or(&tag))
        .map_err(|_| "Versão da release do GitHub inválida.")?;
    if release.draft
        || release.prerelease
        || !version.pre.is_empty()
        || version.cmp_precedence(installed).is_le()
    {
        return Ok(None);
    }
    let prefix = format!("https://github.com/{REPO}/releases/download/{tag}/");
    let asset = release.assets.into_iter().find(|asset| {
        matches!(
            asset.name.as_str(),
            "AI.Quota.Tray.exe" | "AI Quota Tray.exe" | "ai-quota-tray.exe"
        ) && asset.state == "uploaded"
            && (1..=MAX_ASSET_BYTES).contains(&asset.size)
            && asset
                .digest
                .as_deref()
                .and_then(|digest| digest.strip_prefix("sha256:"))
                .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
            && asset.browser_download_url == format!("{prefix}{}", asset.name.replace(' ', "%20"))
    });
    Ok(Some(Update {
        version,
        release_url: format!("https://github.com/{REPO}/releases/tag/{tag}"),
        installable: asset.is_some(),
        asset,
    }))
}

pub fn check() -> Result<Option<Update>, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let result = http_client::get_json(
        &url,
        AGENT,
        &[("Accept", "application/vnd.github+json")],
        15_000,
    )?;
    if result.status != 200 {
        return Err(format!(
            "O GitHub retornou HTTP {} ao consultar releases.",
            result.status
        ));
    }
    let available = parse_release(&result.body, &installed_version())?;
    let cache = Cache {
        checked_at: Utc::now().timestamp(),
        response: result.body,
    };
    if let Ok(bytes) = serde_json::to_vec(&cache) {
        let _ = fs::write(config::data_dir().join("update-check.json"), bytes);
    }
    Ok(available)
}

pub fn install(update: &Update) -> Result<(), String> {
    let asset = update
        .asset
        .as_ref()
        .ok_or("Executável verificável indisponível nesta release.")?;
    let target = env::current_exe().map_err(|e| e.to_string())?;
    let directory = target.parent().ok_or("Pasta da instalação indisponível.")?;
    let root = env::var_os("SystemRoot").ok_or("Pasta do Windows indisponível.")?;
    let ps = std::path::PathBuf::from(root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let staging = directory.join(format!(
        ".ai-quota-update-{}",
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    fs::create_dir(&staging)
        .map_err(|e| format!("Falha ao preparar a atualização na pasta do aplicativo: {e}"))?;
    let candidate = staging.join("update.exe");

    let result = (|| {
        let (status, bytes) =
            http_client::get_bytes(&asset.browser_download_url, AGENT, &[], 30_000, asset.size)?;
        if status != 200 || bytes.len() != asset.size {
            return Err("O GitHub não entregou o executável completo.".into());
        }
        fs::write(&candidate, bytes).map_err(|e| format!("Falha ao salvar o download: {e}"))?;
        let mut helper = Command::new(ps);
        helper
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                include_str!("install-update.ps1"),
            ])
            .env("AIQT_TARGET", &target)
            .env("AIQT_STAGING", &staging)
            .env(
                "AIQT_HASH",
                asset
                    .digest
                    .as_deref()
                    .unwrap_or_default()
                    .trim_start_matches("sha256:"),
            )
            .env("AIQT_CERT", CERT_SHA256)
            .env("AIQT_VERSION", update.version.to_string())
            .env("AIQT_PID", std::process::id().to_string())
            .env("AIQT_FAILURE", config::data_dir().join("update-error.txt"))
            .creation_flags(0x08000000)
            .stdin(Stdio::null());

        let verified = helper
            .env("AIQT_VERIFY_ONLY", "1")
            .output()
            .map_err(|e| format!("Falha ao validar o executável: {e}"))?;
        if !verified.status.success() {
            return Err(format!(
                "Executável recusado. {}",
                String::from_utf8_lossy(&verified.stdout).trim()
            ));
        }
        helper
            .env_remove("AIQT_VERIFY_ONLY")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Falha ao iniciar o instalador: {e}"))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(candidate);
        let _ = fs::remove_dir(staging);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_only_newer_stable_releases_and_expected_windows_assets() {
        let mut fixture = serde_json::json!({
            "tag_name": "v1.10.0", "draft": false, "prerelease": false,
            "assets": [{
                "name": "AI.Quota.Tray.exe", "state": "uploaded", "size": 1024,
                "digest": format!("sha256:{}", "a".repeat(64)),
                "browser_download_url": format!("https://github.com/{REPO}/releases/download/v1.10.0/AI.Quota.Tray.exe")
            }]
        });
        let version = Version::new(1, 9, 0);
        assert!(
            parse_release(&fixture.to_string(), &version)
                .unwrap()
                .unwrap()
                .installable
        );
        assert!(parse_release(&fixture.to_string(), &Version::new(1, 10, 0))
            .unwrap()
            .is_none());
        fixture["assets"][0]["browser_download_url"] =
            "https://example.test/AI.Quota.Tray.exe".into();
        assert!(
            !parse_release(&fixture.to_string(), &version)
                .unwrap()
                .unwrap()
                .installable
        );
        fixture["prerelease"] = true.into();
        assert!(parse_release(&fixture.to_string(), &version)
            .unwrap()
            .is_none());
    }
}
