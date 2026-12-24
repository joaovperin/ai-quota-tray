use crate::providers::{quota_account, ProviderSnapshot, QuotaAccount};
use chrono::{DateTime, Datelike, Local, Timelike, Utc};
use rusqlite::{params, Connection};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const MAX_TIMELINE_POINTS_PER_SERIES: usize = 260;
const WEEKDAY_LABELS: [&str; 7] = ["Seg", "Ter", "Qua", "Qui", "Sex", "Sáb", "Dom"];

pub struct QuotaDb {
    path: Option<PathBuf>,
    conn: Mutex<Connection>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesInfo {
    pub key: String,
    pub provider_id: String,
    pub provider_name: String,
    pub account_id: String,
    pub account_name: String,
    pub group_name: String,
    pub bucket_id: String,
    pub bucket_name: String,
    pub window: String,
    pub short_label: String,
    pub sample_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelinePoint {
    pub epoch: i64,
    pub iso: String,
    pub local_label: String,
    pub time_label: String,
    pub date_label: String,
    pub local_hour: u8,
    pub remaining_percent: f64,
    pub used_percent: f64,
    pub delta_used_percent: f64,
    pub was_reset: bool,
    pub reset_time_iso: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesTimeline {
    pub key: String,
    pub short_label: String,
    pub provider_name: String,
    pub group_name: String,
    pub bucket_name: String,
    pub window: String,
    pub points: Vec<TimelinePoint>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HourlySeriesEntry {
    pub key: String,
    pub short_label: String,
    pub delta_used: f64,
    pub avg_used_percent: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HourlyBucket {
    pub hour: u8,
    pub label: String,
    pub range_label: String,
    pub total_delta_used: f64,
    pub avg_delta_per_day: f64,
    pub avg_used_percent: f64,
    pub sample_count: usize,
    pub active_days: usize,
    pub series_breakdown: Vec<HourlySeriesEntry>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeatmapCell {
    pub weekday: u8,
    pub weekday_label: String,
    pub hour: u8,
    pub total_delta_used: f64,
    pub avg_used_percent: f64,
    pub sample_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryMeta {
    pub range: String,
    pub series_filter: String,
    pub total_samples_in_range: usize,
    pub total_samples_all_time: usize,
    pub distinct_polls_in_range: usize,
    pub db_path: String,
    pub db_size_bytes: u64,
    pub first_recorded_local: Option<String>,
    pub last_recorded_local: Option<String>,
    pub busiest_hour: Option<u8>,
    pub quietest_hour: Option<u8>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryResponse {
    pub ok: bool,
    pub meta: HistoryMeta,
    pub available_series: Vec<SeriesInfo>,
    pub timelines: Vec<SeriesTimeline>,
    pub hourly: Vec<HourlyBucket>,
    pub heatmap: Vec<HeatmapCell>,
}

#[derive(Default)]
pub struct HistoryFilter<'a> {
    pub provider: Option<&'a str>,
    pub account: Option<&'a str>,
    pub series: Option<&'a str>,
}

fn account_for_series<'a>(provider: &str, group: &'a str, bucket: &'a str) -> QuotaAccount<'a> {
    // Desde a 1.4.0 o conector Orca grava os buckets como <id da conta>:<janela>.
    let account_id = if provider == "codex" {
        bucket.split_once(':').map(|(id, _)| id)
    } else {
        None
    };
    quota_account(provider, group, account_id)
}

#[derive(Debug, Clone)]
struct RawSample {
    recorded_at_utc: String,
    recorded_at_epoch: i64,
    local_date: String,
    local_hour: u8,
    local_weekday: u8,
    provider_id: String,
    provider_name: String,
    group_name: String,
    bucket_id: String,
    bucket_name: String,
    window: String,
    remaining_fraction: f64,
    reset_time_iso: Option<String>,
}

#[derive(Debug, Clone)]
struct PrevSample {
    remaining_fraction: f64,
    reset_time_iso: Option<String>,
}

fn make_series_key(provider_id: &str, group_name: &str, bucket_id: &str) -> String {
    format!("{}::{}::{}", provider_id, group_name, bucket_id)
}

fn make_short_label(group_name: &str, window: &str, bucket_name: &str) -> String {
    let short_group = group_name
        .replace(" Models", "")
        .replace(" models", "")
        .replace("Claude and GPT", "Claude/GPT");
    let short_win = if bucket_name.contains('•') {
        bucket_name
    } else {
        match window {
            "5h" => "5h",
            "weekly" => "Semanal",
            "daily" => "Diário",
            "monthly" => "Mensal",
            _ => bucket_name,
        }
    };
    format!("{} • {}", short_group.trim(), short_win)
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// Calcula o consumo real (Δ% usado) entre duas leituras consecutivas da mesma série,
/// tratando renovações de janela (reset) sem gerar consumo negativo.
fn compute_delta(
    prev: &PrevSample,
    curr_rem_frac: f64,
    curr_reset_iso: Option<&str>,
) -> (f64, bool) {
    let reset_time_changed = match (prev.reset_time_iso.as_deref(), curr_reset_iso) {
        (Some(a), Some(b)) => a != b,
        _ => false,
    };
    let jumped_up = curr_rem_frac > prev.remaining_fraction + 0.005;

    if jumped_up || reset_time_changed {
        let new_window_used = if reset_time_changed && curr_rem_frac < 0.999 {
            (1.0 - curr_rem_frac).clamp(0.0, 1.0) * 100.0
        } else {
            0.0
        };
        (new_window_used, true)
    } else {
        let drop = (prev.remaining_fraction - curr_rem_frac).max(0.0);
        (drop * 100.0, false)
    }
}

fn downsample_points(points: Vec<TimelinePoint>, max_points: usize) -> Vec<TimelinePoint> {
    if points.len() <= max_points || max_points < 4 {
        return points;
    }

    let first = points.first().cloned().unwrap();
    let last = points.last().cloned().unwrap();
    let inner = &points[1..points.len() - 1];
    let target_inner = max_points - 2;
    let bucket_size = inner.len() as f64 / target_inner as f64;

    let mut out = Vec::with_capacity(max_points);
    out.push(first);

    for i in 0..target_inner {
        let start = (i as f64 * bucket_size).floor() as usize;
        let end = (((i + 1) as f64 * bucket_size).floor() as usize)
            .max(start + 1)
            .min(inner.len());
        if start >= inner.len() {
            break;
        }
        let slice = &inner[start..end];
        // Prioriza ponto com reset ou menor remaining_percent (pico de uso) para preservar quedas
        let picked = slice
            .iter()
            .find(|p| p.was_reset)
            .or_else(|| {
                slice.iter().min_by(|a, b| {
                    a.remaining_percent
                        .partial_cmp(&b.remaining_percent)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
            })
            .unwrap_or(&slice[0])
            .clone();
        out.push(picked);
    }

    out.push(last);
    out
}

impl QuotaDb {
    pub fn open(path: PathBuf) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Falha ao criar pasta do banco SQLite: {}", e))?;
        }
        let conn = Connection::open(&path)
            .map_err(|e| format!("Falha ao abrir banco SQLite ({}): {}", path.display(), e))?;
        Self::init_connection(&conn)?;
        Ok(Self {
            path: Some(path),
            conn: Mutex::new(conn),
        })
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory()
            .map_err(|e| format!("Falha ao abrir SQLite em memória: {}", e))?;
        Self::init_connection(&conn)?;
        Ok(Self {
            path: None,
            conn: Mutex::new(conn),
        })
    }

    fn init_connection(conn: &Connection) -> Result<(), String> {
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| format!("Falha ao configurar timeout SQLite: {}", e))?;
        conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;

            CREATE TABLE IF NOT EXISTS quota_samples (
                id                 INTEGER PRIMARY KEY AUTOINCREMENT,
                recorded_at_utc    TEXT    NOT NULL,
                recorded_at_epoch  INTEGER NOT NULL,
                local_date         TEXT    NOT NULL,
                local_hour         INTEGER NOT NULL,
                local_weekday      INTEGER NOT NULL,
                provider_id        TEXT    NOT NULL,
                provider_name      TEXT    NOT NULL,
                group_name         TEXT    NOT NULL,
                bucket_id          TEXT    NOT NULL,
                bucket_name        TEXT    NOT NULL,
                window             TEXT    NOT NULL,
                remaining_fraction REAL    NOT NULL,
                remaining_percent  INTEGER NOT NULL,
                used_percent       INTEGER NOT NULL,
                reset_time_iso     TEXT
            );

            CREATE INDEX IF NOT EXISTS idx_quota_samples_epoch
                ON quota_samples (recorded_at_epoch);

            CREATE INDEX IF NOT EXISTS idx_quota_samples_series
                ON quota_samples (provider_id, group_name, bucket_id, recorded_at_epoch);

            CREATE INDEX IF NOT EXISTS idx_quota_samples_hour
                ON quota_samples (local_hour, recorded_at_epoch);
            "#,
        )
        .map_err(|e| format!("Falha ao inicializar tabelas SQLite: {}", e))?;
        Ok(())
    }

    pub fn db_path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Salva todas as quotas válidas de uma atualização em uma única transação SQLite.
    pub fn record_snapshots(&self, snapshots: &[ProviderSnapshot]) -> Result<usize, String> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn
            .transaction()
            .map_err(|e| format!("Falha ao iniciar transação SQLite: {}", e))?;

        let mut inserted = 0usize;
        {
            let mut stmt = tx
                .prepare_cached(
                    r#"
                    INSERT INTO quota_samples (
                        recorded_at_utc,
                        recorded_at_epoch,
                        local_date,
                        local_hour,
                        local_weekday,
                        provider_id,
                        provider_name,
                        group_name,
                        bucket_id,
                        bucket_name,
                        window,
                        remaining_fraction,
                        remaining_percent,
                        used_percent,
                        reset_time_iso
                    )
                    SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15
                    WHERE NOT ?16 OR NOT EXISTS (
                        SELECT 1 FROM quota_samples
                        WHERE provider_id = ?6 AND group_name = ?8
                          AND bucket_id = ?9 AND recorded_at_epoch = ?2
                    )
                    "#,
                )
                .map_err(|e| format!("Falha ao preparar INSERT SQLite: {}", e))?;

            for snap in snapshots {
                if !snap.enabled || !snap.ok {
                    continue;
                }

                for group in &snap.groups {
                    for bucket in &group.buckets {
                        let observed = bucket.observed_at_iso.as_deref();
                        let dt_utc = DateTime::parse_from_rfc3339(observed.unwrap_or(&snap.fetched_at_iso))
                            .map(|dt| dt.with_timezone(&Utc))
                            .unwrap_or_else(|_| Utc::now());
                        let dt_local = dt_utc.with_timezone(&Local);
                        let utc_iso = dt_utc.to_rfc3339();
                        inserted += stmt.execute(params![
                            &utc_iso,
                            dt_utc.timestamp(),
                            dt_local.format("%Y-%m-%d").to_string(),
                            dt_local.hour() as i64,
                            dt_local.weekday().num_days_from_monday() as i64,
                            &snap.provider_id,
                            &snap.provider_name,
                            &group.name,
                            &bucket.id,
                            &bucket.name,
                            &bucket.window,
                            bucket.remaining_fraction.clamp(0.0, 1.0),
                            bucket.remaining_percent as i64,
                            bucket.used_percent as i64,
                            bucket.reset_time_iso.as_deref(),
                            observed.is_some(),
                        ])
                        .map_err(|e| format!("Falha ao inserir amostra no SQLite: {}", e))?;
                    }
                }
            }
        }

        tx.commit()
            .map_err(|e| format!("Falha ao confirmar transação SQLite: {}", e))?;
        Ok(inserted)
    }

    pub fn query_history(
        &self,
        range: &str,
        filter: HistoryFilter<'_>,
    ) -> Result<HistoryResponse, String> {
        let now_epoch = Utc::now().timestamp();
        self.query_history_at(range, filter, now_epoch)
    }

    fn query_history_at(
        &self,
        range: &str,
        filter: HistoryFilter<'_>,
        now_epoch: i64,
    ) -> Result<HistoryResponse, String> {
        let normalized_range = match range {
            "24h" | "7d" | "30d" | "all" => range,
            _ => "7d",
        };

        let since_epoch: Option<i64> = match normalized_range {
            "24h" => Some(now_epoch - 24 * 3600),
            "7d" => Some(now_epoch - 7 * 86400),
            "30d" => Some(now_epoch - 30 * 86400),
            _ => None,
        };

        let filter_clean = filter.series
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "all" && *s != "short_windows");
        let only_short_windows = matches!(filter.series.map(str::trim), Some("short_windows"));
        let filter_mode = if only_short_windows {
            "short_windows".to_string()
        } else {
            filter_clean.unwrap_or("all").to_string()
        };

        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());

        // Metadados globais do banco
        let total_samples_all_time: usize = conn
            .query_row("SELECT COUNT(*) FROM quota_samples", [], |r| r.get::<_, i64>(0))
            .map(|v| v.max(0) as usize)
            .unwrap_or(0);

        let first_epoch_opt: Option<i64> = conn
            .query_row("SELECT MIN(recorded_at_epoch) FROM quota_samples", [], |r| r.get(0))
            .ok()
            .flatten();
        let last_epoch_opt: Option<i64> = conn
            .query_row("SELECT MAX(recorded_at_epoch) FROM quota_samples", [], |r| r.get(0))
            .ok()
            .flatten();

        // Todas as séries disponíveis no banco
        let mut available_series = Vec::new();
        {
            let mut stmt = conn
                .prepare(
                    r#"
                    SELECT
                        provider_id,
                        provider_name,
                        group_name,
                        bucket_id,
                        bucket_name,
                        window,
                        COUNT(*) as cnt
                    FROM quota_samples
                    GROUP BY provider_id, group_name, bucket_id
                    ORDER BY provider_name ASC, group_name ASC,
                        CASE window
                            WHEN '5h' THEN 1
                            WHEN 'daily' THEN 2
                            WHEN 'weekly' THEN 3
                            WHEN 'monthly' THEN 4
                            ELSE 5
                        END ASC,
                        bucket_name ASC
                    "#,
                )
                .map_err(|e| format!("Falha ao listar séries SQLite: {}", e))?;

            let rows = stmt
                .query_map([], |row| {
                    let provider_id: String = row.get(0)?;
                    let provider_name: String = row.get(1)?;
                    let group_name: String = row.get(2)?;
                    let bucket_id: String = row.get(3)?;
                    let bucket_name: String = row.get(4)?;
                    let window: String = row.get(5)?;
                    let cnt: i64 = row.get(6)?;
                    let account = account_for_series(&provider_id, &group_name, &bucket_id);
                    Ok(SeriesInfo {
                        key: make_series_key(&provider_id, &group_name, &bucket_id),
                        short_label: make_short_label(&group_name, &window, &bucket_name),
                        account_id: account.id.to_string(),
                        account_name: account.name.to_string(),
                        provider_id,
                        provider_name,
                        group_name,
                        bucket_id,
                        bucket_name,
                        window,
                        sample_count: cnt.max(0) as usize,
                    })
                })
                .map_err(|e| format!("Falha ao ler séries SQLite: {}", e))?;

            for item in rows.flatten() {
                available_series.push(item);
            }
        }

        // Busca última amostra imediatamente anterior à janela (para que o 1º delta dentro do período seja preciso)
        let mut prev_by_series: HashMap<String, PrevSample> = HashMap::new();
        if let Some(since) = since_epoch {
            let mut stmt = conn
                .prepare(
                    r#"
                    SELECT q.provider_id, q.group_name, q.bucket_id, q.remaining_fraction, q.reset_time_iso
                    FROM quota_samples q
                    INNER JOIN (
                        SELECT provider_id, group_name, bucket_id, MAX(id) AS max_id
                        FROM quota_samples
                        WHERE recorded_at_epoch < ?1
                        GROUP BY provider_id, group_name, bucket_id
                    ) latest ON q.id = latest.max_id
                    "#,
                )
                .map_err(|e| format!("Falha ao consultar baseline anterior no SQLite: {}", e))?;

            let rows = stmt
                .query_map(params![since], |row| {
                    let pid: String = row.get(0)?;
                    let gname: String = row.get(1)?;
                    let bid: String = row.get(2)?;
                    let rem: f64 = row.get(3)?;
                    let reset: Option<String> = row.get(4)?;
                    Ok((
                        make_series_key(&pid, &gname, &bid),
                        PrevSample {
                            remaining_fraction: rem,
                            reset_time_iso: reset,
                        },
                    ))
                })
                .map_err(|e| format!("Falha ao mapear baseline SQLite: {}", e))?;

            for (k, v) in rows.flatten() {
                prev_by_series.insert(k, v);
            }
        }

        // Carrega amostras dentro da janela solicitada
        let mut samples = Vec::new();
        {
            let sql = if since_epoch.is_some() {
                r#"
                SELECT
                    recorded_at_utc,
                    recorded_at_epoch,
                    local_date,
                    local_hour,
                    local_weekday,
                    provider_id,
                    provider_name,
                    group_name,
                    bucket_id,
                    bucket_name,
                    window,
                    remaining_fraction,
                    reset_time_iso
                FROM quota_samples
                WHERE recorded_at_epoch >= ?1
                ORDER BY recorded_at_epoch ASC, id ASC
                "#
            } else {
                r#"
                SELECT
                    recorded_at_utc,
                    recorded_at_epoch,
                    local_date,
                    local_hour,
                    local_weekday,
                    provider_id,
                    provider_name,
                    group_name,
                    bucket_id,
                    bucket_name,
                    window,
                    remaining_fraction,
                    reset_time_iso
                FROM quota_samples
                ORDER BY recorded_at_epoch ASC, id ASC
                "#
            };

            let mut stmt = conn
                .prepare(sql)
                .map_err(|e| format!("Falha ao preparar consulta de histórico: {}", e))?;

            let map_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<RawSample> {
                Ok(RawSample {
                    recorded_at_utc: row.get(0)?,
                    recorded_at_epoch: row.get(1)?,
                    local_date: row.get(2)?,
                    local_hour: (row.get::<_, i64>(3)?).clamp(0, 23) as u8,
                    local_weekday: (row.get::<_, i64>(4)?).clamp(0, 6) as u8,
                    provider_id: row.get(5)?,
                    provider_name: row.get(6)?,
                    group_name: row.get(7)?,
                    bucket_id: row.get(8)?,
                    bucket_name: row.get(9)?,
                    window: row.get(10)?,
                    remaining_fraction: row.get(11)?,
                    reset_time_iso: row.get(12)?,
                })
            };

            if let Some(since) = since_epoch {
                let rows = stmt
                    .query_map(params![since], map_row)
                    .map_err(|e| format!("Falha ao executar consulta de histórico: {}", e))?;
                for r in rows.flatten() {
                    samples.push(r);
                }
            } else {
                let rows = stmt
                    .query_map([], map_row)
                    .map_err(|e| format!("Falha ao executar consulta completa: {}", e))?;
                for r in rows.flatten() {
                    samples.push(r);
                }
            }
        }
        drop(conn);

        // Estruturas de agregação
        let mut timelines_map: BTreeMap<String, SeriesTimeline> = BTreeMap::new();
        let mut distinct_polls: HashSet<i64> = HashSet::new();
        let mut total_samples_in_range = 0usize;

        #[derive(Default)]
        struct HourAcc {
            total_delta: f64,
            used_sum: f64,
            sample_count: usize,
            active_days: HashSet<String>,
            by_series: BTreeMap<String, (String, f64, f64, usize)>,
        }
        let mut hourly_acc: Vec<HourAcc> = (0..24).map(|_| HourAcc::default()).collect();

        #[derive(Default, Clone)]
        struct HeatAcc {
            total_delta: f64,
            used_sum: f64,
            sample_count: usize,
        }
        let mut heat_acc = vec![vec![HeatAcc::default(); 24]; 7];

        for s in samples {
            if filter.provider.is_some_and(|provider| provider != s.provider_id)
                || filter.account.is_some_and(|account| {
                    account != account_for_series(&s.provider_id, &s.group_name, &s.bucket_id).id
                })
            {
                continue;
            }
            let key = make_series_key(&s.provider_id, &s.group_name, &s.bucket_id);
            let short_label = make_short_label(&s.group_name, &s.window, &s.bucket_name);

            if let Some(wanted) = filter_clean {
                if key != wanted {
                    continue;
                }
            } else if only_short_windows && s.window != "5h" && s.window != "daily" {
                continue;
            }

            let rem_frac = s.remaining_fraction.clamp(0.0, 1.0);
            let rem_pct = round1(rem_frac * 100.0);
            let used_pct = round1((1.0 - rem_frac) * 100.0);

            let (delta_used, was_reset) = match prev_by_series.get(&key) {
                Some(prev) => compute_delta(prev, rem_frac, s.reset_time_iso.as_deref()),
                None => (0.0, false),
            };

            prev_by_series.insert(
                key.clone(),
                PrevSample {
                    remaining_fraction: rem_frac,
                    reset_time_iso: s.reset_time_iso.clone(),
                },
            );

            total_samples_in_range += 1;
            distinct_polls.insert(s.recorded_at_epoch);

            // Formata hora local para o gráfico de linha
            let dt_local = DateTime::parse_from_rfc3339(&s.recorded_at_utc)
                .map(|d| d.with_timezone(&Local))
                .unwrap_or_else(|_| {
                    DateTime::from_timestamp(s.recorded_at_epoch, 0)
                        .unwrap_or_else(Utc::now)
                        .with_timezone(&Local)
                });

            let point = TimelinePoint {
                epoch: s.recorded_at_epoch,
                iso: s.recorded_at_utc.clone(),
                local_label: dt_local.format("%d/%m %H:%M").to_string(),
                time_label: dt_local.format("%H:%M").to_string(),
                date_label: dt_local.format("%d/%m").to_string(),
                local_hour: s.local_hour,
                remaining_percent: rem_pct,
                used_percent: used_pct,
                delta_used_percent: round2(delta_used),
                was_reset,
                reset_time_iso: s.reset_time_iso.clone(),
            };

            timelines_map
                .entry(key.clone())
                .or_insert_with(|| SeriesTimeline {
                    key: key.clone(),
                    short_label: short_label.clone(),
                    provider_name: s.provider_name.clone(),
                    group_name: s.group_name.clone(),
                    bucket_name: s.bucket_name.clone(),
                    window: s.window.clone(),
                    points: Vec::new(),
                })
                .points
                .push(point);

            // Acumulador por hora (00..23)
            let h_idx = s.local_hour as usize;
            let h_acc = &mut hourly_acc[h_idx];
            h_acc.total_delta += delta_used;
            h_acc.used_sum += used_pct;
            h_acc.sample_count += 1;
            h_acc.active_days.insert(s.local_date.clone());
            let entry = h_acc
                .by_series
                .entry(key.clone())
                .or_insert_with(|| (short_label.clone(), 0.0, 0.0, 0));
            entry.1 += delta_used;
            entry.2 += used_pct;
            entry.3 += 1;

            // Acumulador heatmap (dia da semana x hora)
            let w_idx = s.local_weekday as usize;
            let cell = &mut heat_acc[w_idx][h_idx];
            cell.total_delta += delta_used;
            cell.used_sum += used_pct;
            cell.sample_count += 1;
        }

        // Ordena timelines na mesma ordem de available_series e aplica downsample apenas na visualização
        let order_map: HashMap<&str, usize> = available_series
            .iter()
            .enumerate()
            .map(|(i, s)| (s.key.as_str(), i))
            .collect();
        let mut timelines: Vec<SeriesTimeline> = timelines_map
            .into_values()
            .map(|mut tl| {
                tl.points = downsample_points(tl.points, MAX_TIMELINE_POINTS_PER_SERIES);
                tl
            })
            .collect();
        timelines.sort_by_key(|t| order_map.get(t.key.as_str()).copied().unwrap_or(usize::MAX));

        // Monta vetor horário 00h..23h
        let mut hourly = Vec::with_capacity(24);
        for (h, acc) in hourly_acc.into_iter().enumerate() {
            let active_days = acc.active_days.len();
            let avg_delta = if active_days > 0 {
                acc.total_delta / active_days as f64
            } else {
                0.0
            };
            let avg_used = if acc.sample_count > 0 {
                acc.used_sum / acc.sample_count as f64
            } else {
                0.0
            };
            let breakdown: Vec<HourlySeriesEntry> = acc
                .by_series
                .into_iter()
                .map(|(k, (lbl, delta, used_sum, cnt))| HourlySeriesEntry {
                    key: k,
                    short_label: lbl,
                    delta_used: round2(delta),
                    avg_used_percent: if cnt > 0 { round1(used_sum / cnt as f64) } else { 0.0 },
                })
                .collect();

            hourly.push(HourlyBucket {
                hour: h as u8,
                label: format!("{:02}h", h),
                range_label: format!("{:02}:00 – {:02}:59", h, h),
                total_delta_used: round2(acc.total_delta),
                avg_delta_per_day: round2(avg_delta),
                avg_used_percent: round1(avg_used),
                sample_count: acc.sample_count,
                active_days,
                series_breakdown: breakdown,
            });
        }

        // Identifica hora com mais consumo e hora mais tranquila (entre horas com dados)
        let busiest_hour = hourly
            .iter()
            .filter(|h| h.total_delta_used > 0.0)
            .max_by(|a, b| {
                a.total_delta_used
                    .partial_cmp(&b.total_delta_used)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|h| h.hour);

        let quietest_hour = hourly
            .iter()
            .filter(|h| h.sample_count > 0)
            .min_by(|a, b| {
                a.total_delta_used
                    .partial_cmp(&b.total_delta_used)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| {
                        a.avg_used_percent
                            .partial_cmp(&b.avg_used_percent)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
            })
            .map(|h| h.hour);

        // Monta matriz heatmap 7 x 24
        let mut heatmap = Vec::with_capacity(7 * 24);
        for w in 0..7 {
            for h in 0..24 {
                let c = &heat_acc[w][h];
                heatmap.push(HeatmapCell {
                    weekday: w as u8,
                    weekday_label: WEEKDAY_LABELS[w].to_string(),
                    hour: h as u8,
                    total_delta_used: round2(c.total_delta),
                    avg_used_percent: if c.sample_count > 0 {
                        round1(c.used_sum / c.sample_count as f64)
                    } else {
                        0.0
                    },
                    sample_count: c.sample_count,
                });
            }
        }

        let db_size_bytes = self
            .path
            .as_deref()
            .and_then(|p| std::fs::metadata(p).ok())
            .map(|m| m.len())
            .unwrap_or(0);

        let format_epoch_local = |ep: i64| -> Option<String> {
            DateTime::from_timestamp(ep, 0)
                .map(|d| d.with_timezone(&Local).format("%d/%m/%Y %H:%M").to_string())
        };

        Ok(HistoryResponse {
            ok: true,
            meta: HistoryMeta {
                range: normalized_range.to_string(),
                series_filter: filter_mode,
                total_samples_in_range,
                total_samples_all_time,
                distinct_polls_in_range: distinct_polls.len(),
                db_path: self
                    .path
                    .as_deref()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|| ":memory:".into()),
                db_size_bytes,
                first_recorded_local: first_epoch_opt.and_then(format_epoch_local),
                last_recorded_local: last_epoch_opt.and_then(format_epoch_local),
                busiest_hour,
                quietest_hour,
            },
            available_series,
            timelines,
            hourly,
            heatmap,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::{QuotaBucket, QuotaGroup};

    fn make_snap(iso: &str, rem_5h: f64, reset_5h: Option<&str>, rem_weekly: f64) -> ProviderSnapshot {
        let p5 = (rem_5h * 100.0).round() as u8;
        let pw = (rem_weekly * 100.0).round() as u8;
        ProviderSnapshot {
            provider_id: "antigravity".into(),
            provider_name: "Google Antigravity".into(),
            provider_description: "CLI".into(),
            settings_url: None,
            enabled: true,
            ok: true,
            error: None,
            fetched_at_iso: iso.into(),
            fetched_at_local: "12:00:00".into(),
            groups: vec![QuotaGroup {
                account_id: None,
                name: "Gemini Models".into(),
                description: None,
                buckets: vec![
                    QuotaBucket {
                        id: "gemini-5h".into(),
                        name: "Limite 5 horas".into(),
                        window: "5h".into(),
                        remaining_fraction: rem_5h,
                        remaining_percent: p5,
                        used_percent: 100u8.saturating_sub(p5),
                        reset_time_iso: reset_5h.map(String::from),
                        observed_at_iso: None,
                        reset_human: "em 4h".into(),
                        description: None,
                    },
                    QuotaBucket {
                        id: "gemini-weekly".into(),
                        name: "Limite Semanal".into(),
                        window: "weekly".into(),
                        remaining_fraction: rem_weekly,
                        remaining_percent: pw,
                        used_percent: 100u8.saturating_sub(pw),
                        reset_time_iso: Some("2026-12-24T00:00:00Z".into()),
                        observed_at_iso: None,
                        reset_human: "em 6d".into(),
                        description: None,
                    },
                ],
            }],
        }
    }

    #[test]
    fn records_snapshots_and_computes_hourly_deltas_with_reset_handling() {
        let db = QuotaDb::open_in_memory().unwrap();

        // 4 leituras consecutivas com uso e depois reset + uso na nova janela
        let t0 = DateTime::parse_from_rfc3339("2026-12-17T13:00:00Z").unwrap();
        let t1 = DateTime::parse_from_rfc3339("2026-12-17T13:20:00Z").unwrap();
        let t2 = DateTime::parse_from_rfc3339("2026-12-17T14:15:00Z").unwrap();
        let t3 = DateTime::parse_from_rfc3339("2026-12-17T18:30:00Z").unwrap();

        let snaps = vec![
            make_snap(&t0.to_rfc3339(), 1.00, None, 1.00),
            make_snap(&t1.to_rfc3339(), 0.85, Some("2026-12-17T18:00:00Z"), 0.98),
            make_snap(&t2.to_rfc3339(), 0.55, Some("2026-12-17T18:00:00Z"), 0.92),
            // Reset aconteceu em 18:00 e usuário já consumiu 10% na nova janela!
            make_snap(&t3.to_rfc3339(), 0.90, Some("2026-12-17T23:00:00Z"), 0.90),
        ];

        for s in &snaps {
            let n = db.record_snapshots(std::slice::from_ref(s)).unwrap();
            assert_eq!(n, 2);
        }

        let res = db
            .query_history_at("24h", HistoryFilter { series: Some("antigravity::Gemini Models::gemini-5h"), ..Default::default() }, t3.timestamp() + 60)
            .unwrap();

        assert!(res.ok);
        assert_eq!(res.meta.total_samples_all_time, 8);
        assert_eq!(res.meta.total_samples_in_range, 4);
        assert_eq!(res.available_series.len(), 2);
        assert_eq!(res.timelines.len(), 1);

        let pts = &res.timelines[0].points;
        assert_eq!(pts.len(), 4);
        assert_eq!(pts[0].delta_used_percent, 0.0);
        assert!(!pts[0].was_reset);
        assert!((pts[1].delta_used_percent - 15.0).abs() < 0.01);
        assert!(!pts[1].was_reset);
        assert!((pts[2].delta_used_percent - 30.0).abs() < 0.01);
        assert!(!pts[2].was_reset);
        // Após reset com novo reset_time_iso e remaining=0.90 -> 10% consumidos na nova janela
        assert!((pts[3].delta_used_percent - 10.0).abs() < 0.01);
        assert!(pts[3].was_reset);

        // Pico horário deve ser o horário local correspondente a t2 (consumiu 30%)
        let expected_peak_hour = t2.with_timezone(&Local).hour() as u8;
        assert_eq!(res.meta.busiest_hour, Some(expected_peak_hour));
        assert_eq!(res.hourly.len(), 24);
        assert_eq!(res.heatmap.len(), 7 * 24);
    }

    #[test]
    fn filters_existing_history_by_provider_and_account() {
        let db = QuotaDb::open_in_memory().unwrap();
        let mut agy = make_snap("2026-12-24T12:00:00Z", 0.5, None, 0.8);
        agy.groups[0].buckets.truncate(1);
        let mut codex = agy.clone();
        codex.provider_id = "codex".into();
        codex.groups[0].name = "conta@example.test".into();
        codex.groups[0].buckets[0].id = "orca-1:5h".into();
        let mut second = codex.groups[0].clone();
        second.buckets[0].id = "orca-2:5h".into();
        codex.groups.push(second);
        db.record_snapshots(&[agy, codex]).unwrap();

        let scope = |provider, account| HistoryFilter { provider, account, series: None };
        let general = db.query_history("all", scope(None, None)).unwrap();
        assert_eq!(general.meta.total_samples_in_range, 3);
        let provider = db.query_history("all", scope(Some("codex"), None)).unwrap();
        assert_eq!(provider.meta.total_samples_in_range, 2);
        let account = db.query_history("all", scope(Some("codex"), Some("orca-2"))).unwrap();
        assert_eq!(account.meta.total_samples_in_range, 1);
        assert_eq!(account.timelines[0].key, "codex::conta@example.test::orca-2:5h");
        assert_eq!(account.hourly.iter().map(|hour| hour.sample_count).sum::<usize>(), 1);
        assert_eq!(account.heatmap.iter().map(|cell| cell.sample_count).sum::<usize>(), 1);
        assert_eq!(account.available_series.len(), 3);
        assert!(account.available_series.iter().any(|s| s.account_id == "orca-2" && s.account_name == "conta@example.test"));
    }

    #[test]
    fn records_cached_readings_once_at_the_original_time() {
        let db = QuotaDb::open_in_memory().unwrap();
        let observed = "2026-12-24T10:00:00Z";
        let mut snap = make_snap("2026-12-24T12:00:00Z", 0.5, None, 0.8);
        snap.groups[0].buckets.truncate(1);
        snap.groups[0].buckets[0].observed_at_iso = Some(observed.into());
        assert_eq!(db.record_snapshots(std::slice::from_ref(&snap)).unwrap(), 1);

        snap.fetched_at_iso = "2026-12-24T12:10:00Z".into();
        assert_eq!(db.record_snapshots(&[snap]).unwrap(), 0);
        let epoch: i64 = db.conn.lock().unwrap().query_row(
            "SELECT recorded_at_epoch FROM quota_samples",
            [],
            |row| row.get(0),
        ).unwrap();
        assert_eq!(epoch, DateTime::parse_from_rfc3339(observed).unwrap().timestamp());
    }

    #[test]
    fn skips_failed_or_disabled_snapshots() {
        let db = QuotaDb::open_in_memory().unwrap();
        let mut failed = make_snap("2026-12-17T13:00:00Z", 0.5, None, 0.5);
        failed.ok = false;
        let mut disabled = make_snap("2026-12-17T13:05:00Z", 0.5, None, 0.5);
        disabled.enabled = false;

        let n = db.record_snapshots(&[failed, disabled]).unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn computes_first_delta_in_window_from_prior_baseline() {
        let db = QuotaDb::open_in_memory().unwrap();
        let old = DateTime::parse_from_rfc3339("2026-12-15T12:00:00Z").unwrap();
        let recent = DateTime::parse_from_rfc3339("2026-12-17T12:00:00Z").unwrap();

        db.record_snapshots(&[make_snap(&old.to_rfc3339(), 0.90, Some("2026-12-24T00:00:00Z"), 0.90)])
            .unwrap();
        db.record_snapshots(&[make_snap(&recent.to_rfc3339(), 0.70, Some("2026-12-24T00:00:00Z"), 0.80)])
            .unwrap();

        // Consulta apenas últimas 24h a partir de `recent`
        let res = db
            .query_history_at("24h", HistoryFilter { series: Some("antigravity::Gemini Models::gemini-5h"), ..Default::default() }, recent.timestamp() + 10)
            .unwrap();

        assert_eq!(res.timelines[0].points.len(), 1);
        assert!((res.timelines[0].points[0].delta_used_percent - 20.0).abs() < 0.01);
    }
}
