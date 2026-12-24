pub mod antigravity;
pub mod claude_code;
pub mod codex;
mod codex_orca;

use crate::hidden_exec::ExecStrategy;
use chrono::{DateTime, Local, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Configuração genérica por provedor/conector (permite adicionar chaves de API,
/// caminhos de CLI, endpoints etc. para futuros conectores sem quebrar o formato).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Caminho opcional de binário CLI (ex: caminho customizado do `agy.exe`)
    #[serde(default)]
    pub cli_path: String,
    /// Mapa livre para opções futuras de outros conectores (ex: apiKeyEnv, orgId, baseUrl)
    #[serde(default)]
    pub extra: HashMap<String, String>,
}

fn default_true() -> bool {
    true
}

impl ProviderConfig {
    pub fn with_enabled(enabled: bool) -> Self {
        Self {
            enabled,
            cli_path: String::new(),
            extra: HashMap::new(),
        }
    }
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            cli_path: String::new(),
            extra: HashMap::new(),
        }
    }
}

/// Uma janela individual de quota (ex: "Limite de 5h" ou "Limite Semanal").
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaBucket {
    pub id: String,
    pub name: String,
    pub window: String, // "5h" | "weekly" | "daily" | "monthly" | ...
    /// Fração restante de 0.0 a 1.0
    pub remaining_fraction: f64,
    /// Percentual restante arredondado (0..100)
    pub remaining_percent: u8,
    /// Percentual consumido (0..100)
    pub used_percent: u8,
    /// ISO-8601 do próximo reset (None se ainda não iniciado / epoch 1970)
    pub reset_time_iso: Option<String>,
    /// Texto amigável do reset (ex: "em 3h 25m (hoje às 20:20)")
    pub reset_human: String,
    /// Timestamp da leitura original quando o conector importa uma amostra em cache.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at_iso: Option<String>,
    pub description: Option<String>,
}

/// Um grupo de modelos dentro de um provedor (ex: "Gemini Models", "Claude and GPT models").
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaGroup {
    pub name: String,
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    pub buckets: Vec<QuotaBucket>,
}

#[derive(Serialize)]
pub struct QuotaAccount<'a> {
    pub id: &'a str,
    pub name: &'a str,
}

pub fn quota_account<'a>(
    provider_id: &str,
    group_name: &'a str,
    account_id: Option<&'a str>,
) -> QuotaAccount<'a> {
    match account_id {
        Some(id) if id != "default" => QuotaAccount { id, name: group_name },
        _ => QuotaAccount {
            id: "local",
            name: if provider_id == "codex" { "Padrão do sistema" } else { "Sessão local" },
        },
    }
}

/// Resultado de uma consulta de quota de um provedor.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSnapshot {
    pub provider_id: String,
    pub provider_name: String,
    pub provider_description: String,
    pub settings_url: Option<String>,
    pub enabled: bool,
    pub ok: bool,
    pub error: Option<String>,
    pub fetched_at_iso: String,
    pub fetched_at_local: String,
    pub groups: Vec<QuotaGroup>,
}

/// Metadados estáticos de um conector registrado.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInfo {
    pub id: String,
    pub display_name: String,
    pub description: String,
    pub settings_url: Option<String>,
    pub default_enabled: bool,
    pub supports_cli_path: bool,
    pub path_label: Option<String>,
    pub path_placeholder: Option<String>,
    pub uses_cli_exec: bool,
}

/// Contrato genérico para conectores de provedores de IA.
///
/// Para adicionar um novo provedor no futuro (ex: GitHub Copilot, Cursor),
/// basta implementar esta trait em `src/providers/<nome>.rs`
/// e registrá-lo em `ProviderRegistry::new()`.
pub trait QuotaProvider: Send + Sync {
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
    fn description(&self) -> &'static str;
    fn settings_url(&self) -> Option<&'static str>;
    fn default_enabled(&self) -> bool {
        true
    }
    fn supports_cli_path(&self) -> bool {
        false
    }
    fn path_label(&self) -> Option<&'static str> {
        None
    }
    fn path_placeholder(&self) -> Option<&'static str> {
        None
    }
    fn uses_cli_exec(&self) -> bool {
        false
    }
    fn fetch(&self, cfg: &ProviderConfig, strategy: ExecStrategy) -> Result<Vec<QuotaGroup>, String>;
}

pub struct ProviderRegistry {
    providers: Vec<Box<dyn QuotaProvider>>,
}

impl ProviderRegistry {
    pub fn new() -> Self {
        Self {
            providers: vec![
                Box::new(antigravity::AntigravityProvider),
                Box::new(codex::CodexProvider),
                Box::new(claude_code::ClaudeCodeProvider),
            ],
        }
    }

    pub fn list_infos(&self) -> Vec<ProviderInfo> {
        self.providers
            .iter()
            .map(|p| ProviderInfo {
                id: p.id().to_string(),
                display_name: p.display_name().to_string(),
                description: p.description().to_string(),
                settings_url: p.settings_url().map(String::from),
                default_enabled: p.default_enabled(),
                supports_cli_path: p.supports_cli_path(),
                path_label: p.path_label().map(String::from),
                path_placeholder: p.path_placeholder().map(String::from),
                uses_cli_exec: p.uses_cli_exec(),
            })
            .collect()
    }

    pub fn providers(&self) -> &[Box<dyn QuotaProvider>] {
        &self.providers
    }
}

/// Formata um timestamp Unix (segundos UTC) em texto amigável no fuso local (PT-BR).
pub fn format_reset_epoch(epoch_secs: Option<i64>) -> (Option<String>, String) {
    let Some(secs) = epoch_secs else {
        return (None, "Sem uso recente".into());
    };
    if secs <= 0 {
        return (None, "Sem uso nesta janela".into());
    }
    let Some(dt_utc) = DateTime::<Utc>::from_timestamp(secs, 0) else {
        return (None, "Sem uso recente".into());
    };
    let iso = dt_utc.to_rfc3339();
    format_reset_time(Some(&iso))
}

/// Formata um timestamp ISO-8601 de reset em texto amigável no fuso local (PT-BR).
pub fn format_reset_time(raw_iso: Option<&str>) -> (Option<String>, String) {
    let Some(s) = raw_iso else {
        return (None, "Sem uso recente".into());
    };
    let trimmed = s.trim();
    if trimmed.is_empty() || trimmed.starts_with("1970-01-01") {
        return (None, "Sem uso nesta janela".into());
    }
    let Ok(dt_utc) = DateTime::parse_from_rfc3339(trimmed) else {
        return (Some(trimmed.to_string()), trimmed.to_string());
    };
    let now = Utc::now();
    let local_dt = dt_utc.with_timezone(&Local);
    let secs = (dt_utc.with_timezone(&Utc) - now).num_seconds();

    if secs <= 0 {
        return (Some(trimmed.to_string()), "Renovando agora".into());
    }

    let days = secs / 86400;
    let hours = (secs % 86400) / 3600;
    let mins = (secs % 3600) / 60;

    let countdown = if days > 0 {
        format!("{}d {}h", days, hours)
    } else if hours > 0 {
        format!("{}h {}m", hours, mins)
    } else {
        format!("{}m", mins.max(1))
    };

    let local_now = Local::now();
    let when = if local_dt.date_naive() == local_now.date_naive() {
        format!("hoje às {}", local_dt.format("%H:%M"))
    } else {
        local_dt.format("%d/%m às %H:%M").to_string()
    };

    (Some(trimmed.to_string()), format!("em {} ({})", countdown, when))
}
