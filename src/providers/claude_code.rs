use super::{format_reset_time, ProviderConfig, QuotaBucket, QuotaGroup, QuotaProvider};
use crate::hidden_exec::ExecStrategy;
use crate::http_client;
use serde::Deserialize;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

const CLAUDE_USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const CLAUDE_OAUTH_BETA: &str = "oauth-2025-04-20";
const CLAUDE_USER_AGENT: &str = "claude-code/2.1.0";

pub struct ClaudeCodeProvider;

#[derive(Debug, Deserialize)]
struct ClaudeCredentialsFile {
    #[serde(rename = "claudeAiOauth")]
    claude_ai_oauth: Option<ClaudeOAuthCreds>,
    #[serde(rename = "accessToken")]
    access_token_camel: Option<String>,
    access_token: Option<String>,
    #[serde(rename = "subscriptionType")]
    subscription_type: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ClaudeOAuthCreds {
    #[serde(rename = "accessToken")]
    access_token: Option<String>,
    #[serde(rename = "subscriptionType")]
    subscription_type: Option<String>,
    #[serde(rename = "rateLimitTier")]
    rate_limit_tier: Option<String>,
}

#[derive(Debug)]
struct ResolvedClaudeAuth {
    access_token: String,
    subscription_label: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ClaudeUsageResponse {
    five_hour: Option<ClaudeUsageWindow>,
    seven_day: Option<ClaudeUsageWindow>,
    seven_day_sonnet: Option<ClaudeUsageWindow>,
    seven_day_opus: Option<ClaudeUsageWindow>,
    seven_day_oauth_apps: Option<ClaudeUsageWindow>,
    seven_day_cowork: Option<ClaudeUsageWindow>,
    extra_usage: Option<ClaudeExtraUsage>,
}

#[derive(Debug, Deserialize)]
struct ClaudeUsageWindow {
    utilization: Option<f64>,
    resets_at: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ClaudeExtraUsage {
    is_enabled: Option<bool>,
    monthly_limit: Option<f64>,
    used_credits: Option<f64>,
    utilization: Option<f64>,
}

fn prettify_subscription(sub: Option<&str>, tier: Option<&str>) -> Option<String> {
    let base = sub
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| match s.to_ascii_lowercase().as_str() {
            "pro" => "Plano Pro".into(),
            "max" => "Plano Max".into(),
            "team" => "Plano Team".into(),
            "enterprise" => "Plano Enterprise".into(),
            "free" => "Plano Free".into(),
            other => {
                let mut c = other.chars();
                match c.next() {
                    Some(first) => format!("Plano {}{}", first.to_uppercase(), c.as_str()),
                    None => String::new(),
                }
            }
        })
        .filter(|s| !s.is_empty());

    let tier_clean = tier
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|t| {
            let lower = t.to_ascii_lowercase();
            if lower.contains("20x") {
                Some("Max 20x")
            } else if lower.contains("5x") {
                Some("Max 5x")
            } else {
                None
            }
        });

    match (base, tier_clean) {
        (Some(b), Some(t)) if !b.contains(t) => Some(format!("{} ({})", b, t)),
        (Some(b), _) => Some(b),
        (None, Some(t)) => Some(format!("Plano {}", t)),
        (None, None) => None,
    }
}

fn build_bucket(id: &str, name: &str, window: &str, w: &ClaudeUsageWindow) -> QuotaBucket {
    let used_f = w.utilization.unwrap_or(0.0).clamp(0.0, 100.0);
    let used_pct = used_f.round().clamp(0.0, 100.0) as u8;
    let rem_pct = 100u8.saturating_sub(used_pct);
    let rem_frac = ((100.0 - used_f) / 100.0).clamp(0.0, 1.0);
    let (reset_iso, reset_human) = format_reset_time(w.resets_at.as_deref());

    QuotaBucket {
        id: id.into(),
        name: name.into(),
        window: window.into(),
        remaining_fraction: rem_frac,
        remaining_percent: rem_pct,
        used_percent: used_pct,
        reset_time_iso: reset_iso,
        observed_at_iso: None,
        reset_human,
        description: None,
    }
}

impl ClaudeCodeProvider {
    fn find_in_dir(dir: &Path) -> Option<PathBuf> {
        for filename in [".credentials.json", "credentials.json"] {
            let candidate = dir.join(filename);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        None
    }

    pub fn resolve_credentials_path(cfg: &ProviderConfig) -> Option<PathBuf> {
        let custom = cfg.cli_path.trim();
        if !custom.is_empty() {
            let p = PathBuf::from(custom);
            if p.is_dir() {
                return Self::find_in_dir(&p).or_else(|| Some(p.join(".credentials.json")));
            }
            return Some(p);
        }

        if let Ok(config_dir) = env::var("CLAUDE_CONFIG_DIR") {
            let trimmed = config_dir.trim();
            if !trimmed.is_empty() {
                if let Some(found) = Self::find_in_dir(Path::new(trimmed)) {
                    return Some(found);
                }
            }
        }

        for env_key in ["USERPROFILE", "HOME"] {
            if let Ok(home) = env::var(env_key) {
                let trimmed = home.trim();
                if !trimmed.is_empty() {
                    let claude_dir = PathBuf::from(trimmed).join(".claude");
                    if let Some(found) = Self::find_in_dir(&claude_dir) {
                        return Some(found);
                    }
                }
            }
        }

        None
    }

    fn parse_credentials_json(raw: &str, path_display: &str) -> Result<ResolvedClaudeAuth, String> {
        let parsed: ClaudeCredentialsFile =
            serde_json::from_str(raw.trim_start_matches('\u{feff}')).map_err(|e| {
                format!(
                    "Não foi possível ler as credenciais do Claude Code ({}): {}",
                    path_display, e
                )
            })?;

        let access_token = parsed
            .claude_ai_oauth
            .as_ref()
            .and_then(|o| o.access_token.as_deref())
            .or(parsed.access_token_camel.as_deref())
            .or(parsed.access_token.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);

        let Some(access_token) = access_token else {
            return Err(format!(
                "Token OAuth (`claudeAiOauth.accessToken`) não encontrado em {}. Faça login no Claude Code com sua conta Pro/Max.",
                path_display
            ));
        };

        let subscription_label = prettify_subscription(
            parsed
                .claude_ai_oauth
                .as_ref()
                .and_then(|o| o.subscription_type.as_deref())
                .or(parsed.subscription_type.as_deref()),
            parsed
                .claude_ai_oauth
                .as_ref()
                .and_then(|o| o.rate_limit_tier.as_deref()),
        );

        Ok(ResolvedClaudeAuth {
            access_token,
            subscription_label,
        })
    }

    fn load_auth(cfg: &ProviderConfig) -> Result<ResolvedClaudeAuth, String> {
        // Permite override explícito via variável de ambiente padrão do Claude Code
        if cfg.cli_path.trim().is_empty() {
            if let Ok(env_tok) = env::var("CLAUDE_CODE_OAUTH_TOKEN") {
                let trimmed = env_tok.trim();
                if !trimmed.is_empty() {
                    return Ok(ResolvedClaudeAuth {
                        access_token: trimmed.to_string(),
                        subscription_label: None,
                    });
                }
            }
        }

        let Some(path) = Self::resolve_credentials_path(cfg) else {
            return Err(
                "Credenciais do Claude Code não encontradas em `~/.claude/.credentials.json`. Quando instalar e fizer login com `claude` (Pro/Max), os dados aparecerão automaticamente."
                    .into(),
            );
        };

        if !path.is_file() {
            return Err(format!(
                "Arquivo de credenciais do Claude Code não encontrado: {}. Faça login via `claude` ou ajuste o caminho nas Configurações.",
                path.display()
            ));
        }

        // Leitura estritamente read-only para não interferir na rotação de refreshToken do Claude Code.
        let raw = fs::read_to_string(&path).map_err(|e| {
            format!(
                "Falha ao ler credenciais do Claude Code ({}): {}",
                path.display(),
                e
            )
        })?;

        Self::parse_credentials_json(&raw, &path.display().to_string())
    }

    pub fn parse_usage_json(
        body: &str,
        subscription_label: Option<String>,
    ) -> Result<Vec<QuotaGroup>, String> {
        let parsed: ClaudeUsageResponse =
            serde_json::from_str(body.trim_start_matches('\u{feff}')).map_err(|e| {
                format!(
                    "Não foi possível interpretar o retorno JSON do Claude Code (`/api/oauth/usage`): {}",
                    e
                )
            })?;

        let mut main_buckets = Vec::new();
        if let Some(ref w) = parsed.five_hour {
            main_buckets.push(build_bucket("claude-5h", "Limite 5 horas", "5h", w));
        }
        if let Some(ref w) = parsed.seven_day {
            main_buckets.push(build_bucket("claude-weekly", "Limite Semanal", "weekly", w));
        }
        if let Some(ref w) = parsed.seven_day_sonnet {
            main_buckets.push(build_bucket(
                "claude-weekly-sonnet",
                "Semanal • Sonnet",
                "weekly",
                w,
            ));
        }
        if let Some(ref w) = parsed.seven_day_opus {
            main_buckets.push(build_bucket(
                "claude-weekly-opus",
                "Semanal • Opus",
                "weekly",
                w,
            ));
        }
        if let Some(ref w) = parsed.seven_day_oauth_apps {
            main_buckets.push(build_bucket(
                "claude-weekly-oauth",
                "Semanal • OAuth Apps",
                "weekly",
                w,
            ));
        }
        if let Some(ref w) = parsed.seven_day_cowork {
            main_buckets.push(build_bucket(
                "claude-weekly-cowork",
                "Semanal • Cowork",
                "weekly",
                w,
            ));
        }

        let mut groups = Vec::new();
        if !main_buckets.is_empty() {
            groups.push(QuotaGroup {
                account_id: None,
                name: "Claude Code".into(),
                description: subscription_label,
                buckets: main_buckets,
            });
        }

        if let Some(ref extra) = parsed.extra_usage {
            if extra.is_enabled == Some(true) {
                if let Some(util) = extra.utilization {
                    let used_f = util.clamp(0.0, 100.0);
                    let used_pct = used_f.round().clamp(0.0, 100.0) as u8;
                    let rem_pct = 100u8.saturating_sub(used_pct);
                    let rem_frac = ((100.0 - used_f) / 100.0).clamp(0.0, 1.0);
                    let extra_desc = match (extra.used_credits, extra.monthly_limit) {
                        (Some(used_c), Some(lim_c)) if lim_c > 0.0 => {
                            Some(format!("${:.2} / ${:.2} no mês", used_c / 100.0, lim_c / 100.0))
                        }
                        _ => None,
                    };
                    groups.push(QuotaGroup {
                        account_id: None,
                        name: "Claude Extra Usage".into(),
                        description: extra_desc.clone(),
                        buckets: vec![QuotaBucket {
                            id: "claude-extra-monthly".into(),
                            name: "Uso Extra Mensal".into(),
                            window: "monthly".into(),
                            remaining_fraction: rem_frac,
                            remaining_percent: rem_pct,
                            used_percent: used_pct,
                            reset_time_iso: None,
                            observed_at_iso: None,
                            reset_human: "Ciclo mensal".into(),
                            description: extra_desc,
                        }],
                    });
                }
            }
        }

        if groups.is_empty() {
            return Err(
                "Resposta do Claude Code (`/api/oauth/usage`) sem janelas de quota ativas.".into(),
            );
        }

        Ok(groups)
    }
}

impl QuotaProvider for ClaudeCodeProvider {
    fn id(&self) -> &'static str {
        "claude_code"
    }

    fn display_name(&self) -> &'static str {
        "Claude Code (Anthropic)"
    }

    fn description(&self) -> &'static str {
        "Consulta direta via OAuth local `~/.claude/.credentials.json` (assinatura Pro/Max, pronto para ativar)."
    }

    fn settings_url(&self) -> Option<&'static str> {
        Some("https://claude.ai/settings/usage")
    }

    fn default_enabled(&self) -> bool {
        false
    }

    fn supports_cli_path(&self) -> bool {
        true
    }

    fn path_label(&self) -> Option<&'static str> {
        Some("Caminho customizado do .credentials.json do Claude Code (opcional — vazio usa ~/.claude/.credentials.json)")
    }

    fn path_placeholder(&self) -> Option<&'static str> {
        Some("Automático (%USERPROFILE%\\.claude\\.credentials.json)")
    }

    fn uses_cli_exec(&self) -> bool {
        false
    }

    fn fetch(&self, cfg: &ProviderConfig, _strategy: ExecStrategy) -> Result<Vec<QuotaGroup>, String> {
        let auth = Self::load_auth(cfg)?;
        let auth_header = format!("Bearer {}", auth.access_token);
        let headers = [
            ("Authorization", auth_header.as_str()),
            ("anthropic-beta", CLAUDE_OAUTH_BETA),
            ("Accept", "application/json"),
            ("Content-Type", "application/json"),
        ];

        let resp = http_client::get_json(CLAUDE_USAGE_URL, CLAUDE_USER_AGENT, &headers, 20_000)?;
        match resp.status {
            200..=299 => Self::parse_usage_json(&resp.body, auth.subscription_label),
            401 => Err(
                "Sessão OAuth do Claude Code expirada (HTTP 401). Execute `claude` para renovar o login automaticamente."
                    .into(),
            ),
            403 => Err(
                "Acesso recusado pela API de uso do Claude (HTTP 403). Confirme que a autenticação usa conta Claude Pro/Max."
                    .into(),
            ),
            429 => Err(
                "Limite de consultas da API do Claude atingido (HTTP 429). Tentaremos novamente no próximo ciclo."
                    .into(),
            ),
            code => {
                let snippet: String = resp.body.trim().chars().take(180).collect();
                Err(format!(
                    "API de uso do Claude Code retornou HTTP {}: {}",
                    code,
                    if snippet.is_empty() {
                        "sem detalhes adicionais".into()
                    } else {
                        snippet
                    }
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_claude_credentials_json() {
        let raw = r#"{
            "claudeAiOauth": {
                "accessToken": "sk-ant-oat01-example",
                "refreshToken": "sk-ant-ort01-example",
                "expiresAt": 1798000000000,
                "subscriptionType": "max",
                "rateLimitTier": "default_claude_max_5x"
            }
        }"#;
        let auth = ClaudeCodeProvider::parse_credentials_json(raw, ".credentials.json").unwrap();
        assert_eq!(auth.access_token, "sk-ant-oat01-example");
        assert_eq!(auth.subscription_label.as_deref(), Some("Plano Max (Max 5x)"));
    }

    #[test]
    fn parses_claude_oauth_usage_json() {
        let sample = r#"{
            "five_hour": {
                "utilization": 37.0,
                "resets_at": "2026-12-23T08:00:00.000000+00:00"
            },
            "seven_day": {
                "utilization": 26.4,
                "resets_at": "2026-12-29T14:59:59.771647+00:00"
            },
            "seven_day_opus": null,
            "seven_day_sonnet": {
                "utilization": 1.0,
                "resets_at": "2026-12-29T20:59:59.771655+00:00"
            },
            "extra_usage": {
                "is_enabled": true,
                "monthly_limit": 5000,
                "used_credits": 1250,
                "utilization": 25.0
            }
        }"#;

        let groups =
            ClaudeCodeProvider::parse_usage_json(sample, Some("Plano Pro".into())).unwrap();
        assert_eq!(groups.len(), 2);

        assert_eq!(groups[0].name, "Claude Code");
        assert_eq!(groups[0].description.as_deref(), Some("Plano Pro"));
        assert_eq!(groups[0].buckets.len(), 3);
        assert_eq!(groups[0].buckets[0].id, "claude-5h");
        assert_eq!(groups[0].buckets[0].used_percent, 37);
        assert_eq!(groups[0].buckets[0].remaining_percent, 63);
        assert_eq!(groups[0].buckets[1].id, "claude-weekly");
        assert_eq!(groups[0].buckets[1].used_percent, 26);
        assert_eq!(groups[0].buckets[1].remaining_percent, 74);
        assert_eq!(groups[0].buckets[2].id, "claude-weekly-sonnet");
        assert_eq!(groups[0].buckets[2].used_percent, 1);
        assert_eq!(groups[0].buckets[2].remaining_percent, 99);

        assert_eq!(groups[1].name, "Claude Extra Usage");
        assert_eq!(groups[1].description.as_deref(), Some("$12.50 / $50.00 no mês"));
        assert_eq!(groups[1].buckets[0].used_percent, 25);
        assert_eq!(groups[1].buckets[0].remaining_percent, 75);
    }
}
