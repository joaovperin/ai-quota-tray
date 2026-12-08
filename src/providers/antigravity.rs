use super::{format_reset_time, ProviderConfig, QuotaBucket, QuotaGroup, QuotaProvider};
use serde::Deserialize;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x08000000;

pub struct AntigravityProvider;

#[derive(Debug, Deserialize)]
struct AgyOutput {
    status: Option<String>,
    command: Option<AgyCommand>,
}

#[derive(Debug, Deserialize)]
struct AgyCommand {
    data: Option<AgyUsageData>,
}

#[derive(Debug, Deserialize)]
struct AgyUsageData {
    #[serde(default)]
    groups: Vec<AgyGroup>,
}

#[derive(Debug, Deserialize)]
struct AgyGroup {
    name: String,
    description: Option<String>,
    #[serde(default)]
    buckets: Vec<AgyBucket>,
}

#[derive(Debug, Deserialize)]
struct AgyBucket {
    id: String,
    name: String,
    description: Option<String>,
    window: Option<String>,
    remaining_fraction: Option<f64>,
    reset_time: Option<String>,
}

impl AntigravityProvider {
    fn resolve_agy_binary(cfg: &ProviderConfig) -> String {
        if !cfg.cli_path.trim().is_empty() {
            return cfg.cli_path.trim().to_string();
        }
        // Tenta caminho padrão da instalação do Antigravity CLI no Windows
        if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
            let candidate = PathBuf::from(local_app)
                .join("agy")
                .join("bin")
                .join("agy.exe");
            if candidate.is_file() {
                return candidate.to_string_lossy().to_string();
            }
        }
        "agy.exe".into()
    }

    pub fn parse_agy_json(stdout: &str) -> Result<Vec<QuotaGroup>, String> {
        // Pega a linha JSON válida (caso haja alguma linha de log antes/depois)
        let json_slice = stdout
            .lines()
            .rev()
            .find(|l| l.trim_start().starts_with('{'))
            .unwrap_or(stdout.trim());

        let parsed: AgyOutput = serde_json::from_str(json_slice).map_err(|e| {
            format!(
                "Não foi possível interpretar o retorno JSON do `agy usage --json`: {}",
                e
            )
        })?;

        if let Some(ref st) = parsed.status {
            if st.to_uppercase() != "SUCCESS" {
                return Err(format!("O comando `agy usage` retornou status: {}", st));
            }
        }

        let groups_raw = parsed
            .command
            .and_then(|c| c.data)
            .map(|d| d.groups)
            .ok_or_else(|| "Resposta do `agy usage --json` sem dados de quota.".to_string())?;

        let mut groups = Vec::new();
        for g in groups_raw {
            let mut buckets = Vec::new();
            for b in g.buckets {
                let frac = b.remaining_fraction.unwrap_or(0.0).clamp(0.0, 1.0);
                let rem_pct = (frac * 100.0).round().clamp(0.0, 100.0) as u8;
                let used_pct = 100u8.saturating_sub(rem_pct);
                let (reset_iso, reset_human) = format_reset_time(b.reset_time.as_deref());
                let window = b.window.unwrap_or_else(|| "unknown".into());
                let friendly_name = match window.as_str() {
                    "5h" => "Limite 5 horas".into(),
                    "weekly" => "Limite Semanal".into(),
                    _ => b.name,
                };
                buckets.push(QuotaBucket {
                    id: b.id,
                    name: friendly_name,
                    window,
                    remaining_fraction: frac,
                    remaining_percent: rem_pct,
                    used_percent: used_pct,
                    reset_time_iso: reset_iso,
                    reset_human,
                    description: b.description,
                });
            }
            groups.push(QuotaGroup {
                name: g.name,
                description: g.description,
                buckets,
            });
        }

        Ok(groups)
    }
}

impl QuotaProvider for AntigravityProvider {
    fn id(&self) -> &'static str {
        "antigravity"
    }

    fn display_name(&self) -> &'static str {
        "Google Antigravity"
    }

    fn description(&self) -> &'static str {
        "Consulta oficial via CLI `agy usage --json` (Gemini, Claude e GPT)."
    }

    fn settings_url(&self) -> Option<&'static str> {
        Some("https://antigravity.google.com/remote?settingsOpen=true&settingsScreen=General")
    }

    fn supports_cli_path(&self) -> bool {
        true
    }

    fn fetch(&self, cfg: &ProviderConfig) -> Result<Vec<QuotaGroup>, String> {
        let bin = Self::resolve_agy_binary(cfg);
        let output = Command::new(&bin)
            .args(["usage", "--json"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| {
                format!(
                    "Falha ao executar `{}`: {}. Verifique se o Antigravity CLI (`agy`) está instalado.",
                    bin, e
                )
            })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let detail = if !stderr.is_empty() { stderr } else { stdout };
            return Err(format!(
                "`agy usage --json` falhou (código {:?}): {}",
                output.status.code(),
                if detail.is_empty() {
                    "verifique sua conexão ou login no agy".into()
                } else {
                    detail.chars().take(240).collect::<String>()
                }
            ));
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        Self::parse_agy_json(&stdout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_agy_usage_json() {
        let sample = r#"{"conversation_id":"","status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","description":"Models...","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.9439,"reset_time":"2026-12-15T18:20:49Z"},{"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.7959,"reset_time":"2026-12-08T23:20:49Z"}]},{"name":"Claude and GPT models","buckets":[{"id":"3p-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"}]}]}}}"#;
        let groups = AntigravityProvider::parse_agy_json(sample).unwrap();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].buckets[0].remaining_percent, 94);
        assert_eq!(groups[0].buckets[0].used_percent, 6);
        assert_eq!(groups[0].buckets[1].remaining_percent, 80);
        assert_eq!(groups[1].buckets[0].reset_time_iso, None);
    }
}
