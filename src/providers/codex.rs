use super::{codex_orca, format_reset_epoch, ProviderConfig, QuotaBucket, QuotaGroup, QuotaProvider};
use crate::hidden_exec::ExecStrategy;
use crate::http_client;
use chrono::Utc;
use serde::Deserialize;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

const CODEX_USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";
const CODEX_USER_AGENT: &str = "codex-cli/0.1";

pub struct CodexProvider;

#[derive(Debug, Deserialize)]
struct CodexAuthFile {
    auth_mode: Option<String>,
    #[serde(rename = "OPENAI_API_KEY")]
    openai_api_key: Option<String>,
    tokens: Option<CodexTokens>,
}

#[derive(Debug, Deserialize)]
struct CodexTokens {
    access_token: Option<String>,
    id_token: Option<String>,
    account_id: Option<String>,
}

#[derive(Debug)]
struct ResolvedCodexAuth {
    access_token: String,
    account_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CodexUsageResponse {
    plan_type: Option<String>,
    rate_limit: Option<CodexRateLimit>,
    additional_rate_limits: Option<Vec<CodexAdditionalRateLimit>>,
    code_review_rate_limit: Option<CodexRateLimit>,
    credits: Option<CodexCredits>,
}

#[derive(Debug, Deserialize)]
struct CodexRateLimit {
    #[allow(dead_code)]
    allowed: Option<bool>,
    #[allow(dead_code)]
    limit_reached: Option<bool>,
    primary_window: Option<CodexRateLimitWindow>,
    secondary_window: Option<CodexRateLimitWindow>,
}

#[derive(Debug, Deserialize)]
struct CodexAdditionalRateLimit {
    limit_name: Option<String>,
    metered_feature: Option<String>,
    rate_limit: Option<CodexRateLimit>,
}

#[derive(Debug, Deserialize)]
struct CodexRateLimitWindow {
    used_percent: Option<f64>,
    limit_window_seconds: Option<u64>,
    reset_after_seconds: Option<i64>,
    reset_at: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct CodexCredits {
    has_credits: Option<bool>,
    unlimited: Option<bool>,
    balance: Option<serde_json::Value>,
}

fn decode_base64url(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity((input.len() * 3) / 4);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;

    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => (b - b'A') as u32,
            b'a'..=b'z' => (b - b'a' + 26) as u32,
            b'0'..=b'9' => (b - b'0' + 52) as u32,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            b'=' | b'\r' | b'\n' | b' ' => continue,
            _ => return None,
        };
        buf = (buf << 6) | val;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Some(out)
}

fn extract_account_id_from_jwt(jwt: &str) -> Option<String> {
    let payload_b64 = jwt.split('.').nth(1)?;
    let decoded = decode_base64url(payload_b64)?;
    let claims: serde_json::Value = serde_json::from_slice(&decoded).ok()?;

    claims
        .get("https://api.openai.com/auth")
        .and_then(|v| v.get("chatgpt_account_id"))
        .and_then(|v| v.as_str())
        .or_else(|| claims.get("chatgpt_account_id").and_then(|v| v.as_str()))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

fn sanitize_slug(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_dash = false;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

fn prettify_plan_type(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "free" => "Free".into(),
        "plus" => "Plus".into(),
        "pro" => "Pro".into(),
        "team" => "Team".into(),
        "business" => "Business".into(),
        "enterprise" => "Enterprise".into(),
        "edu" => "Edu".into(),
        other if !other.is_empty() => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => String::new(),
            }
        }
        _ => String::new(),
    }
}

fn format_credits_balance(val: &serde_json::Value) -> Option<String> {
    match val {
        serde_json::Value::Number(n) => n.as_f64().map(|f| format!("${:.2}", f)),
        serde_json::Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else if trimmed.starts_with('$') {
                Some(trimmed.to_string())
            } else if let Ok(f) = trimmed.parse::<f64>() {
                Some(format!("${:.2}", f))
            } else {
                Some(trimmed.to_string())
            }
        }
        _ => None,
    }
}

fn classify_window(seconds: Option<u64>, is_primary: bool) -> (String, String) {
    match seconds {
        Some(s) if (14_400..=21_600).contains(&s) => ("5h".into(), "Limite 5 horas".into()),
        Some(s) if (80_000..=92_000).contains(&s) => ("daily".into(), "Limite Diário".into()),
        Some(s) if (550_000..=650_000).contains(&s) => ("weekly".into(), "Limite Semanal".into()),
        Some(s) if s >= 86_400 => {
            let days = (s + 43_200) / 86_400;
            (format!("{}d", days), format!("Limite {} dias", days))
        }
        Some(s) if s >= 3_600 => {
            let hours = (s + 1_800) / 3_600;
            (format!("{}h", hours), format!("Limite {} horas", hours))
        }
        Some(s) if s >= 60 => {
            let mins = (s + 30) / 60;
            (format!("{}m", mins), format!("Limite {} min", mins))
        }
        _ => {
            if is_primary {
                ("5h".into(), "Limite 5 horas".into())
            } else {
                ("weekly".into(), "Limite Semanal".into())
            }
        }
    }
}

fn window_to_bucket(
    id_prefix: &str,
    win: &CodexRateLimitWindow,
    is_primary: bool,
    now_epoch: i64,
) -> QuotaBucket {
    let used_f = win.used_percent.unwrap_or(0.0).clamp(0.0, 100.0);
    let used_pct = used_f.round().clamp(0.0, 100.0) as u8;
    let rem_pct = 100u8.saturating_sub(used_pct);
    let rem_frac = ((100.0 - used_f) / 100.0).clamp(0.0, 1.0);

    let (window, name) = classify_window(win.limit_window_seconds, is_primary);
    let slot = if is_primary { "primary" } else { "secondary" };
    let id = if window == "5h" || window == "weekly" || window == "daily" {
        format!("{}-{}", id_prefix, window)
    } else {
        format!("{}-{}-{}", id_prefix, slot, window)
    };

    let reset_epoch = match win.reset_at {
        Some(ts) if ts > 0 => Some(ts),
        _ => match win.reset_after_seconds {
            Some(sec) if sec > 0 => Some(now_epoch + sec),
            _ => None,
        },
    };

    let (reset_iso, reset_human) = if reset_epoch.is_none() && used_pct == 0 {
        (None, "Sem uso nesta janela".into())
    } else {
        format_reset_epoch(reset_epoch)
    };

    QuotaBucket {
        id,
        name,
        window,
        remaining_fraction: rem_frac,
        remaining_percent: rem_pct,
        used_percent: used_pct,
        reset_time_iso: reset_iso,
        observed_at_iso: None,
        reset_human,
        description: None,
    }
}

fn collect_rate_limit_buckets(
    id_prefix: &str,
    rl: &CodexRateLimit,
    now_epoch: i64,
) -> Vec<QuotaBucket> {
    let mut buckets = Vec::new();
    if let Some(ref primary) = rl.primary_window {
        buckets.push(window_to_bucket(id_prefix, primary, true, now_epoch));
    }
    if let Some(ref secondary) = rl.secondary_window {
        buckets.push(window_to_bucket(id_prefix, secondary, false, now_epoch));
    }
    buckets
}

impl CodexProvider {
    pub fn resolve_auth_path(cfg: &ProviderConfig) -> Option<PathBuf> {
        let custom = cfg.cli_path.trim();
        if !custom.is_empty() {
            let p = PathBuf::from(custom);
            if p.is_dir() {
                return Some(p.join("auth.json"));
            }
            return Some(p);
        }

        if let Ok(codex_home) = env::var("CODEX_HOME") {
            let trimmed = codex_home.trim();
            if !trimmed.is_empty() {
                let candidate = PathBuf::from(trimmed).join("auth.json");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }

        for env_key in ["USERPROFILE", "HOME"] {
            if let Ok(home) = env::var(env_key) {
                let trimmed = home.trim();
                if !trimmed.is_empty() {
                    let candidate = PathBuf::from(trimmed).join(".codex").join("auth.json");
                    if candidate.is_file() {
                        return Some(candidate);
                    }
                }
            }
        }

        None
    }

    fn parse_auth_json(raw: &str, path_display: &str) -> Result<ResolvedCodexAuth, String> {
        let parsed: CodexAuthFile = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
            .map_err(|e| format!("Não foi possível ler o JSON em {}: {}", path_display, e))?;

        let tokens = parsed.tokens;
        let access_token = tokens
            .as_ref()
            .and_then(|t| t.access_token.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);

        let Some(access_token) = access_token else {
            let is_api_key_mode = parsed
                .auth_mode
                .as_deref()
                .map(|m| m.eq_ignore_ascii_case("apikey") || m.eq_ignore_ascii_case("api_key"))
                .unwrap_or(false)
                || parsed
                    .openai_api_key
                    .as_deref()
                    .map(|k| !k.trim().is_empty())
                    .unwrap_or(false);

            if is_api_key_mode {
                return Err(
                    "Codex está autenticado via API Key (pay-as-you-go). Quotas de assinatura (5h/Semanal) exigem login ChatGPT OAuth (`codex login`)."
                        .into(),
                );
            }

            return Err(format!(
                "Token OAuth não encontrado em {}. Faça login com `codex login` (ou via Orca).",
                path_display
            ));
        };

        let account_id = tokens
            .as_ref()
            .and_then(|t| t.account_id.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .or_else(|| {
                tokens
                    .as_ref()
                    .and_then(|t| t.id_token.as_deref())
                    .and_then(extract_account_id_from_jwt)
            })
            .or_else(|| extract_account_id_from_jwt(&access_token));

        Ok(ResolvedCodexAuth {
            access_token,
            account_id,
        })
    }

    fn load_auth(cfg: &ProviderConfig) -> Result<ResolvedCodexAuth, String> {
        let Some(path) = Self::resolve_auth_path(cfg) else {
            return Err(
                "Credenciais do Codex não encontradas em `~/.codex/auth.json`. Faça login com `codex login` (ou abra o Codex no Orca)."
                    .into(),
            );
        };

        if !Path::new(&path).is_file() {
            return Err(format!(
                "Arquivo de credenciais do Codex não encontrado: {}. Execute `codex login` ou ajuste o caminho nas Configurações.",
                path.display()
            ));
        }

        // Leitura estritamente read-only para não interferir na rotação de refresh_token do Codex/Orca.
        let raw = fs::read_to_string(&path).map_err(|e| {
            format!(
                "Falha ao ler credenciais do Codex ({}): {}",
                path.display(),
                e
            )
        })?;

        Self::parse_auth_json(&raw, &path.display().to_string())
    }

    pub fn parse_usage_json(body: &str) -> Result<Vec<QuotaGroup>, String> {
        Self::parse_usage_json_at(body, Utc::now().timestamp())
    }

    fn parse_usage_json_at(body: &str, now_epoch: i64) -> Result<Vec<QuotaGroup>, String> {
        let parsed: CodexUsageResponse =
            serde_json::from_str(body.trim_start_matches('\u{feff}')).map_err(|e| {
                format!(
                    "Não foi possível interpretar o retorno JSON do Codex (`/wham/usage`): {}",
                    e
                )
            })?;

        let mut groups = Vec::new();

        let mut desc_parts: Vec<String> = Vec::new();
        if let Some(ref pt) = parsed.plan_type {
            let pretty = prettify_plan_type(pt);
            if !pretty.is_empty() {
                desc_parts.push(format!("Plano {}", pretty));
            }
        }
        if let Some(ref credits) = parsed.credits {
            if credits.unlimited == Some(true) {
                desc_parts.push("Créditos ilimitados".into());
            } else if credits.has_credits == Some(true) {
                if let Some(bal) = credits.balance.as_ref().and_then(format_credits_balance) {
                    desc_parts.push(format!("Créditos: {}", bal));
                }
            }
        }
        let main_desc = if desc_parts.is_empty() {
            None
        } else {
            Some(desc_parts.join(" • "))
        };

        if let Some(ref rl) = parsed.rate_limit {
            let buckets = collect_rate_limit_buckets("codex", rl, now_epoch);
            if !buckets.is_empty() {
                groups.push(QuotaGroup {
                    account_id: None,
                    name: "Codex".into(),
                    description: main_desc,
                    buckets,
                });
            }
        }

        if let Some(ref extras) = parsed.additional_rate_limits {
            for (idx, extra) in extras.iter().enumerate() {
                let Some(ref rl) = extra.rate_limit else {
                    continue;
                };
                let label = extra
                    .limit_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .unwrap_or_else(|| format!("Codex Extra {}", idx + 1));

                let slug = extra
                    .metered_feature
                    .as_deref()
                    .map(sanitize_slug)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| {
                        let s = sanitize_slug(&label);
                        if s.is_empty() {
                            format!("extra-{}", idx + 1)
                        } else {
                            s
                        }
                    });

                let prefix = format!("codex-{}", slug);
                let buckets = collect_rate_limit_buckets(&prefix, rl, now_epoch);
                if !buckets.is_empty() {
                    groups.push(QuotaGroup {
                        account_id: None,
                        name: label,
                        description: extra.metered_feature.clone(),
                        buckets,
                    });
                }
            }
        }

        if let Some(ref cr) = parsed.code_review_rate_limit {
            let buckets = collect_rate_limit_buckets("codex-review", cr, now_epoch);
            if !buckets.is_empty() {
                groups.push(QuotaGroup {
                    account_id: None,
                    name: "Codex Code Review".into(),
                    description: None,
                    buckets,
                });
            }
        }

        if groups.is_empty() {
            return Err("Resposta do Codex (`/wham/usage`) sem janelas de quota ativas.".into());
        }

        Ok(groups)
    }
}

impl QuotaProvider for CodexProvider {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn display_name(&self) -> &'static str {
        "OpenAI Codex (ChatGPT)"
    }

    fn description(&self) -> &'static str {
        "Consulta a sessão local do Codex e mostra as últimas leituras das contas gerenciadas pelo Orca."
    }

    fn settings_url(&self) -> Option<&'static str> {
        Some("https://chatgpt.com/codex/settings/usage")
    }

    fn supports_cli_path(&self) -> bool {
        true
    }

    fn path_label(&self) -> Option<&'static str> {
        Some("Caminho customizado do auth.json do Codex (opcional — vazio usa ~/.codex/auth.json)")
    }

    fn path_placeholder(&self) -> Option<&'static str> {
        Some("Automático (%USERPROFILE%\\.codex\\auth.json)")
    }

    fn uses_cli_exec(&self) -> bool {
        false
    }

    fn fetch(&self, cfg: &ProviderConfig, _strategy: ExecStrategy) -> Result<Vec<QuotaGroup>, String> {
        let local = Self::fetch_local_session(cfg);
        let orca = codex_orca::load_groups(local.is_err()).unwrap_or_default();
        match local {
            Ok(mut groups) => {
                groups.extend(orca);
                Ok(groups)
            }
            Err(_) if orca.iter().any(|group| !group.buckets.is_empty()) || orca.len() > 1 => Ok(orca),
            Err(err) => Err(err),
        }
    }
}

impl CodexProvider {
    fn fetch_local_session(cfg: &ProviderConfig) -> Result<Vec<QuotaGroup>, String> {
        let auth = Self::load_auth(cfg)?;
        let auth_header = format!("Bearer {}", auth.access_token);

        let mut headers: Vec<(&str, &str)> = vec![
            ("Authorization", &auth_header),
            ("Accept", "application/json"),
        ];
        if let Some(ref acc_id) = auth.account_id {
            headers.push(("ChatGPT-Account-Id", acc_id.as_str()));
        }

        let resp = http_client::get_json(CODEX_USAGE_URL, CODEX_USER_AGENT, &headers, 20_000)?;
        match resp.status {
            200..=299 => Self::parse_usage_json(&resp.body),
            401 => Err(
                "Token do Codex expirado (HTTP 401). Abra o Codex/Orca ou execute `codex login` para renovar a sessão."
                    .into(),
            ),
            403 => Err(
                "Acesso recusado pelo ChatGPT (HTTP 403). Verifique sua assinatura Codex/ChatGPT ou renove o login com `codex login`."
                    .into(),
            ),
            429 => Err(
                "Limite de consultas da API do Codex atingido (HTTP 429). Tentaremos novamente no próximo ciclo."
                    .into(),
            ),
            code => {
                let snippet: String = resp.body.trim().chars().take(180).collect();
                Err(format!(
                    "API de uso do Codex retornou HTTP {}: {}",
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
    fn parses_codex_auth_with_explicit_account_id() {
        let raw = r#"{
            "auth_mode": "chatgpt",
            "OPENAI_API_KEY": null,
            "tokens": {
                "access_token": "tok_abc123",
                "account_id": "acct_team_99"
            }
        }"#;
        let auth = CodexProvider::parse_auth_json(raw, "auth.json").unwrap();
        assert_eq!(auth.access_token, "tok_abc123");
        assert_eq!(auth.account_id.as_deref(), Some("acct_team_99"));
    }

    #[test]
    fn extracts_account_id_from_id_token_jwt_fallback() {
        // Payload: {"https://api.openai.com/auth":{"chatgpt_account_id":"acct_from_jwt"}}
        let payload_b64 = "eyJodHRwczovL2FwaS5vcGVuYWkuY29tL2F1dGgiOnsiY2hhdGdwdF9hY2NvdW50X2lkIjoiYWNjdF9mcm9tX2p3dCJ9fQ";
        let jwt = format!("eyJhbGciOiJSUzI1NiJ9.{}.sig", payload_b64);
        let raw = format!(
            r#"{{"auth_mode":"chatgpt","tokens":{{"access_token":"tok_xyz","id_token":"{}"}}}}"#,
            jwt
        );
        let auth = CodexProvider::parse_auth_json(&raw, "auth.json").unwrap();
        assert_eq!(auth.access_token, "tok_xyz");
        assert_eq!(auth.account_id.as_deref(), Some("acct_from_jwt"));
    }

    #[test]
    fn rejects_api_key_only_auth_with_clear_message() {
        let raw = r#"{"auth_mode":"apikey","OPENAI_API_KEY":"sk-test","tokens":null}"#;
        let err = CodexProvider::parse_auth_json(raw, "auth.json").unwrap_err();
        assert!(err.contains("API Key"));
        assert!(err.contains("codex login"));
    }

    #[test]
    fn parses_wham_usage_with_additional_limits_and_credits() {
        let sample = r#"{
            "plan_type": "team",
            "rate_limit": {
                "allowed": true,
                "limit_reached": false,
                "primary_window": {
                    "used_percent": 63,
                    "limit_window_seconds": 18000,
                    "reset_after_seconds": 3960,
                    "reset_at": 1798000000
                },
                "secondary_window": {
                    "used_percent": 18,
                    "limit_window_seconds": 604800,
                    "reset_after_seconds": 315400,
                    "reset_at": 1798315400
                }
            },
            "additional_rate_limits": [
                {
                    "limit_name": "GPT-5.3-Codex-Spark",
                    "metered_feature": "codex_bengalfox",
                    "rate_limit": {
                        "allowed": true,
                        "limit_reached": false,
                        "primary_window": {
                            "used_percent": 12,
                            "limit_window_seconds": 18000,
                            "reset_at": 1798003600
                        },
                        "secondary_window": null
                    }
                }
            ],
            "code_review_rate_limit": {
                "primary_window": {
                    "used_percent": 0,
                    "limit_window_seconds": 604800,
                    "reset_at": 0
                }
            },
            "credits": {
                "has_credits": true,
                "unlimited": false,
                "balance": "14.50"
            }
        }"#;

        let groups = CodexProvider::parse_usage_json_at(sample, 1797996000).unwrap();
        assert_eq!(groups.len(), 3);

        assert_eq!(groups[0].name, "Codex");
        assert_eq!(
            groups[0].description.as_deref(),
            Some("Plano Team • Créditos: $14.50")
        );
        assert_eq!(groups[0].buckets.len(), 2);
        assert_eq!(groups[0].buckets[0].id, "codex-5h");
        assert_eq!(groups[0].buckets[0].window, "5h");
        assert_eq!(groups[0].buckets[0].used_percent, 63);
        assert_eq!(groups[0].buckets[0].remaining_percent, 37);
        assert_eq!(groups[0].buckets[1].id, "codex-weekly");
        assert_eq!(groups[0].buckets[1].window, "weekly");
        assert_eq!(groups[0].buckets[1].used_percent, 18);
        assert_eq!(groups[0].buckets[1].remaining_percent, 82);

        assert_eq!(groups[1].name, "GPT-5.3-Codex-Spark");
        assert_eq!(groups[1].buckets.len(), 1);
        assert_eq!(groups[1].buckets[0].id, "codex-codex-bengalfox-5h");
        assert_eq!(groups[1].buckets[0].remaining_percent, 88);

        assert_eq!(groups[2].name, "Codex Code Review");
        assert_eq!(groups[2].buckets[0].remaining_percent, 100);
        assert_eq!(groups[2].buckets[0].reset_time_iso, None);
    }
}
