use super::{format_reset_epoch, QuotaBucket, QuotaGroup};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;
use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::{env, fs};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProfileIndex {
    active_profile_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Account {
    id: String,
    email: Option<String>,
    workspace_label: Option<String>,
}

#[derive(Default, Deserialize)]
struct UsageCache {
    version: u32,
    series: HashMap<String, UsageSeries>,
}

#[derive(Deserialize)]
struct UsageSeries {
    // O Orca registra [timestamp, percentual usado, timestamp do reset], em segundos Unix.
    points: Vec<(i64, f64, Option<i64>)>,
}

pub(super) fn load_groups(include_default: bool) -> Result<Vec<QuotaGroup>, String> {
    let root = env::var_os("APPDATA")
        .map(PathBuf::from)
        .ok_or("Pasta AppData indisponível.")?
        .join("orca");
    load_groups_at(&root, include_default, Utc::now())
}

fn load_groups_at(
    root: &Path,
    include_default: bool,
    now: DateTime<Utc>,
) -> Result<Vec<QuotaGroup>, String> {
    let index = fs::read_to_string(root.join("orca-profile-index.json"))
        .map_err(|_| "Perfil do Orca indisponível. Abra o Orca e configure as contas do Codex.")?;
    let index: ProfileIndex = serde_json::from_str(index.trim_start_matches('\u{feff}'))
        .map_err(|_| "Formato do índice de perfis do Orca incompatível.")?;
    let id = index.active_profile_id;
    if id.is_empty()
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err("Identificador de perfil do Orca inválido.".into());
    }

    let path = root.join("profiles").join(id).join("profile-state.db");
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|_| "Não foi possível abrir o perfil ativo do Orca.")?;
    let accounts: String = db
        .query_row(
            "SELECT COALESCE(json_extract(payload, '$.codexManagedAccounts'), '[]')
             FROM profile_state_documents WHERE domain = 'settings'",
            [],
            |row| row.get(0),
        )
        .map_err(|_| "Não foi possível carregar as contas do Codex no Orca.")?;
    let accounts: Vec<Account> =
        serde_json::from_str(&accounts).map_err(|_| "Formato de contas do Orca incompatível.")?;

    let usage = match fs::read_to_string(root.join("orca-usage-readings.json")) {
        Ok(raw) => {
            let cache: UsageCache = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
                .map_err(|_| "Não foi possível interpretar as leituras de uso do Orca.")?;
            if cache.version != 1 {
                return Err("Formato das leituras de uso do Orca incompatível.".into());
            }
            cache
        }
        Err(err) if err.kind() == ErrorKind::NotFound => UsageCache::default(),
        Err(_) => return Err("Não foi possível ler as cotas do Codex no Orca.".into()),
    };

    let default_account = include_default.then(|| Account {
        id: "default".into(),
        email: Some("Padrão do sistema".into()),
        workspace_label: None,
    });
    let groups = default_account
        .into_iter()
        .chain(accounts)
        .map(|account| {
            let buckets = [
                ("session", "5h", "Limite de 5h"),
                ("weekly", "weekly", "Limite semanal"),
            ]
            .into_iter()
            .filter_map(|(series, window, label)| {
                let key = format!("local|codex|{}|{}", account.id, series);
                let usage = usage.series.get(&key)?;
                latest_bucket(usage, &account.id, window, label, now)
            })
            .collect();
            QuotaGroup {
                name: account
                    .email
                    .unwrap_or_else(|| format!("Conta {}", account.id)),
                description: account.workspace_label,
                account_id: Some(account.id),
                buckets,
            }
        })
        .collect();
    Ok(groups)
}

fn latest_bucket(
    usage: &UsageSeries,
    account_id: &str,
    window: &str,
    name: &str,
    now: DateTime<Utc>,
) -> Option<QuotaBucket> {
    let &(observed, used, reset) = usage.points.last()?;
    let observed = DateTime::from_timestamp(observed, 0)?;
    let reset = reset.filter(|&ts| ts > 0);
    if observed > now
        || reset.is_some_and(|ts| ts <= now.timestamp())
        || !(0.0..=100.0).contains(&used)
    {
        return None;
    }

    let (reset_time_iso, reset_human) = format_reset_epoch(reset);
    let used_percent = used.round() as u8;
    Some(QuotaBucket {
        id: format!("{account_id}:{window}"),
        name: name.into(),
        window: window.into(),
        remaining_fraction: 1.0 - used / 100.0,
        remaining_percent: 100 - used_percent,
        used_percent,
        reset_time_iso,
        reset_human,
        observed_at_iso: Some(observed.to_rfc3339()),
        description: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_latest_orca_reading_until_its_reset() {
        let series = UsageSeries {
            points: vec![(1_000, 10.0, Some(3_000)), (2_000, 62.0, Some(3_000))],
        };
        let now = DateTime::from_timestamp(2_500, 0).unwrap();
        let bucket = latest_bucket(&series, "account-1", "5h", "Limite de 5h", now).unwrap();
        assert_eq!(bucket.id, "account-1:5h");
        assert_eq!(bucket.used_percent, 62);
        assert_eq!(bucket.remaining_percent, 38);
        assert_eq!(
            bucket.observed_at_iso.as_deref(),
            Some("1970-01-01T00:33:20+00:00")
        );

        let reset = DateTime::from_timestamp(3_000, 0).unwrap();
        assert!(latest_bucket(&series, "account-1", "5h", "Limite de 5h", reset).is_none());
    }
}
