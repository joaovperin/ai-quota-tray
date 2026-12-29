use crate::hidden_exec::ExecStrategy;
use crate::providers::ProviderConfig;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaDisplayMode {
    #[default]
    Remaining,
    Used,
}

impl QuotaDisplayMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Remaining => "remaining",
            Self::Used => "used",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Remaining => "0 – 100% Restante",
            Self::Used => "0 – 100% Em uso",
        }
    }

    pub fn is_used(self) -> bool {
        matches!(self, Self::Used)
    }

    pub fn display_percent(self, remaining_percent: u8) -> u8 {
        let clamped = remaining_percent.min(100);
        match self {
            Self::Remaining => clamped,
            Self::Used => 100u8.saturating_sub(clamped),
        }
    }

    pub fn display_bucket_percent(self, remaining_percent: u8, used_percent: u8) -> u8 {
        match self {
            Self::Remaining => remaining_percent.min(100),
            Self::Used => used_percent.min(100),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    #[serde(default = "default_poll_minutes")]
    pub poll_interval_minutes: u32,
    #[serde(default)]
    pub quota_display_mode: QuotaDisplayMode,
    #[serde(default = "default_true")]
    pub notifications_enabled: bool,
    #[serde(default = "default_true")]
    pub periodic_notify_enabled: bool,
    #[serde(default = "default_periodic_minutes")]
    pub periodic_notify_minutes: u32,
    #[serde(default)]
    pub periodic_only_if_changed: bool,
    #[serde(default = "default_true")]
    pub low_quota_alerts_enabled: bool,
    #[serde(default = "default_warn_threshold")]
    pub warn_threshold_percent: u8,
    #[serde(default = "default_crit_threshold")]
    pub critical_threshold_percent: u8,
    #[serde(default = "default_true")]
    pub notify_on_reset: bool,
    #[serde(default = "default_true")]
    pub notify_sound: bool,
    #[serde(default)]
    pub start_with_windows: bool,
    #[serde(default)]
    pub cli_exec_strategy: ExecStrategy,
    #[serde(default = "default_providers")]
    pub providers: HashMap<String, ProviderConfig>,
}

fn default_poll_minutes() -> u32 {
    10
}
fn default_periodic_minutes() -> u32 {
    60
}
fn default_warn_threshold() -> u8 {
    50
}
fn default_crit_threshold() -> u8 {
    20
}
fn default_true() -> bool {
    true
}
fn default_providers() -> HashMap<String, ProviderConfig> {
    let mut map = HashMap::new();
    map.insert("antigravity".to_string(), ProviderConfig::with_enabled(true));
    map.insert("codex".to_string(), ProviderConfig::with_enabled(true));
    map.insert("claude_code".to_string(), ProviderConfig::with_enabled(false));
    map
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            poll_interval_minutes: default_poll_minutes(),
            quota_display_mode: QuotaDisplayMode::default(),
            notifications_enabled: true,
            periodic_notify_enabled: true,
            periodic_notify_minutes: default_periodic_minutes(),
            periodic_only_if_changed: false,
            low_quota_alerts_enabled: true,
            warn_threshold_percent: default_warn_threshold(),
            critical_threshold_percent: default_crit_threshold(),
            notify_on_reset: true,
            notify_sound: true,
            start_with_windows: false,
            cli_exec_strategy: ExecStrategy::default(),
            providers: default_providers(),
        }
    }
}

pub fn data_dir() -> PathBuf {
    let appdata = env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(env::var("USERPROFILE").unwrap_or_else(|_| ".".into()))
                .join("AppData")
                .join("Roaming")
        });
    appdata.join("AIQuotaTray")
}

pub fn config_path() -> PathBuf {
    data_dir().join("config.json")
}

pub fn load_config() -> AppConfig {
    let dir = data_dir();
    let _ = fs::create_dir_all(&dir);
    let path = config_path();
    let mut cfg = fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<AppConfig>(s.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default();

    // Garante que todos os provedores registrados existam no mapa de provedores
    cfg.providers
        .entry("antigravity".to_string())
        .or_insert_with(|| ProviderConfig::with_enabled(true));
    cfg.providers
        .entry("codex".to_string())
        .or_insert_with(|| ProviderConfig::with_enabled(true));
    cfg.providers
        .entry("claude_code".to_string())
        .or_insert_with(|| ProviderConfig::with_enabled(false));

    if !path.exists() {
        let _ = save_config(&cfg);
    }
    cfg
}

pub fn save_config(cfg: &AppConfig) -> Result<(), String> {
    let dir = data_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Falha ao criar pasta no AppData: {}", e))?;
    let path = config_path();
    let tmp = path.with_extension("json.tmp");
    let content = serde_json::to_string_pretty(cfg)
        .map_err(|e| format!("Erro ao serializar config: {}", e))?;
    fs::write(&tmp, content).map_err(|e| format!("Erro ao gravar config: {}", e))?;
    if path.exists() {
        let _ = fs::remove_file(&path);
    }
    fs::rename(&tmp, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Erro ao salvar config: {}", e)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_config_without_display_mode_defaults_to_remaining() {
        let legacy_json = r#"{
            "pollIntervalMinutes": 15,
            "notificationsEnabled": true
        }"#;
        let cfg: AppConfig = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(cfg.quota_display_mode, QuotaDisplayMode::Remaining);
        assert_eq!(cfg.poll_interval_minutes, 15);
    }

    #[test]
    fn display_mode_serializes_and_inverts_percent() {
        let mut cfg = AppConfig::default();
        cfg.quota_display_mode = QuotaDisplayMode::Used;
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(json.contains("\"quotaDisplayMode\":\"used\""));

        let parsed: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.quota_display_mode, QuotaDisplayMode::Used);
        assert!(parsed.quota_display_mode.is_used());

        assert_eq!(QuotaDisplayMode::Remaining.display_percent(80), 80);
        assert_eq!(QuotaDisplayMode::Used.display_percent(80), 20);
        assert_eq!(QuotaDisplayMode::Used.display_percent(100), 0);
        assert_eq!(QuotaDisplayMode::Used.display_percent(0), 100);
        assert_eq!(QuotaDisplayMode::Remaining.display_bucket_percent(37, 63), 37);
        assert_eq!(QuotaDisplayMode::Used.display_bucket_percent(37, 63), 63);
    }
}
