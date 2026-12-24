#!/usr/bin/env node
/**
 * Importa o histórico de leituras de quota (eventos PROVIDER_FETCH_OK)
 * dos arquivos de log do AI Quota Tray (%APPDATA%\AIQuotaTray\logs\app*.log)
 * para o banco SQLite local (%APPDATA%\AIQuotaTray\quota_history.db).
 *
 * Idempotente: pode ser executado várias vezes sem duplicar registros já existentes
 * (preserva leituras gravadas nativamente pelo app com precisão decimal completa).
 *
 * Uso:
 *   node scripts/import-logs-to-db.mjs
 *   node scripts/import-logs-to-db.mjs --dry-run
 *   node scripts/import-logs-to-db.mjs --days=7
 *   node scripts/import-logs-to-db.mjs --logs-dir="C:\caminho\logs" --db="C:\caminho\quota_history.db"
 */

import fs from 'node:fs';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';

function parseArgs(argv) {
  const opts = {
    dryRun: false,
    days: null,
    logsDir: null,
    dbPath: null,
  };
  for (const arg of argv) {
    if (arg === '--dry-run') {
      opts.dryRun = true;
    } else if (arg.startsWith('--days=')) {
      const n = Number(arg.slice('--days='.length));
      if (Number.isFinite(n) && n > 0) opts.days = n;
    } else if (arg.startsWith('--logs-dir=')) {
      opts.logsDir = arg.slice('--logs-dir='.length);
    } else if (arg.startsWith('--db=')) {
      opts.dbPath = arg.slice('--db='.length);
    }
  }
  const appData =
    process.env.APPDATA ||
    path.join(process.env.USERPROFILE || '.', 'AppData', 'Roaming');
  const baseDir = path.join(appData, 'AIQuotaTray');
  opts.logsDir = opts.logsDir || path.join(baseDir, 'logs');
  opts.dbPath = opts.dbPath || path.join(baseDir, 'quota_history.db');
  return opts;
}

function parseLocalTimestamp(ts) {
  // Formato gerado por src/logger.rs: "YYYY-MM-DD HH:MM:SS.mmm" (horário local)
  const m = String(ts || '')
    .trim()
    .match(/^(\d{4})-(\d{2})-(\d{2})\s+(\d{2}):(\d{2}):(\d{2})(?:\.(\d{1,3}))?$/);
  if (!m) return null;
  const year = Number(m[1]);
  const month = Number(m[2]);
  const day = Number(m[3]);
  const hour = Number(m[4]);
  const minute = Number(m[5]);
  const second = Number(m[6]);
  const ms = m[7] ? Number(m[7].padEnd(3, '0')) : 0;

  const dt = new Date(year, month - 1, day, hour, minute, second, ms);
  return timestampFields(dt);
}

function timestampFields(dt) {
  if (Number.isNaN(dt.getTime())) return null;

  const pad2 = n => String(n).padStart(2, '0');
  return {
    utcIso: dt.toISOString(),
    epoch: Math.floor(dt.getTime() / 1000),
    localDate: `${dt.getFullYear()}-${pad2(dt.getMonth() + 1)}-${pad2(dt.getDate())}`,
    localHour: dt.getHours(),
    // 0 = Segunda .. 6 = Domingo (mesmo padrão de chrono::Weekday::num_days_from_monday)
    localWeekday: (dt.getDay() + 6) % 7,
  };
}

function resolveBucketMeta(providerId, groupName, windowName) {
  const gLower = groupName.trim().toLowerCase();
  const wLower = windowName.trim().toLowerCase();

  let bucketName = windowName;
  if (wLower === '5h') bucketName = 'Limite 5 horas';
  else if (wLower === 'weekly') bucketName = 'Limite Semanal';
  else if (wLower === 'daily') bucketName = 'Limite Diário';
  else if (wLower === 'monthly') bucketName = 'Limite Mensal';

  if (providerId === 'antigravity') {
    if (gLower.includes('gemini')) {
      return { bucketId: `gemini-${wLower}`, bucketName };
    }
    if (gLower.includes('claude') || gLower.includes('gpt') || gLower.includes('3p')) {
      return { bucketId: `3p-${wLower}`, bucketName };
    }
  }

  const slug = gLower.replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '') || 'group';
  return { bucketId: `${slug}-${wLower}`, bucketName };
}

function parseFetchOkLine(line) {
  if (!line || !line.includes('PROVIDER_FETCH_OK')) return [];

  let entry;
  try {
    entry = JSON.parse(line);
  } catch {
    return [];
  }

  if (entry.event !== 'PROVIDER_FETCH_OK' || !entry.message || !entry.timestamp) {
    return [];
  }

  const ts = parseLocalTimestamp(entry.timestamp);
  if (!ts) return [];

  const msg = String(entry.message);
  const provMatch = msg.match(/^"([^"]+)"/);
  const providerName = provMatch ? provMatch[1] : 'Google Antigravity';
  const providerId =
    (entry.meta && typeof entry.meta.provider === 'string' && entry.meta.provider) ||
    'antigravity';

  if (Array.isArray(entry.meta?.quotas)) {
    return entry.meta.quotas.flatMap(group => group.buckets.flatMap(bucket => {
      const iso = bucket.observedAtIso || entry.meta.fetchedAtIso;
      const time = iso ? timestampFields(new Date(iso)) : ts;
      if (!time) return [];
      return [{
        recorded_at_utc: time.utcIso,
        recorded_at_epoch: time.epoch,
        local_date: time.localDate,
        local_hour: time.localHour,
        local_weekday: time.localWeekday,
        provider_id: providerId,
        provider_name: entry.meta.providerName || providerName,
        group_name: group.groupName,
        bucket_id: bucket.id,
        bucket_name: bucket.name,
        window: bucket.window,
        remaining_fraction: bucket.remainingFraction,
        remaining_percent: bucket.remainingPercent,
        used_percent: bucket.usedPercent,
        reset_time_iso: bucket.resetTimeIso ?? null,
      }];
    }));
  }

  // Formatos suportados:
  // v1.0: "\"Google Antigravity\" respondeu em 2506 ms: Gemini Models (weekly): 90% | ..."
  // v1.1+: "\"Google Antigravity\" respondeu em 3117 ms [ConPTY (Pseudo Console)]: Gemini Models (weekly): 61% | ..."
  const sepIdx = msg.indexOf(': ');
  if (sepIdx === -1) return [];
  const summaryPart = msg.slice(sepIdx + 2).trim();
  if (!summaryPart) return [];

  const rows = [];
  for (const part of summaryPart.split('|')) {
    const m = part.trim().match(/^(.+?)\s+\(([^)]+)\):\s*(\d+(?:\.\d+)?)%$/);
    if (!m) continue;
    const groupName = m[1].trim();
    const windowName = m[2].trim();
    const remPct = Math.max(0, Math.min(100, Math.round(Number(m[3]))));
    const usedPct = 100 - remPct;
    const remFrac = Number((remPct / 100).toFixed(4));
    const { bucketId, bucketName } = resolveBucketMeta(providerId, groupName, windowName);

    rows.push({
      recorded_at_utc: ts.utcIso,
      recorded_at_epoch: ts.epoch,
      local_date: ts.localDate,
      local_hour: ts.localHour,
      local_weekday: ts.localWeekday,
      provider_id: providerId,
      provider_name: providerName,
      group_name: groupName,
      bucket_id: bucketId,
      bucket_name: bucketName,
      window: windowName,
      remaining_fraction: remFrac,
      remaining_percent: remPct,
      used_percent: usedPct,
      reset_time_iso: null,
    });
  }

  return rows;
}

function initSchema(db) {
  db.exec(`
    PRAGMA busy_timeout = 5000;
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
  `);
}

function main() {
  const opts = parseArgs(process.argv.slice(2));
  console.log(`Pasta de logs: ${opts.logsDir}`);
  console.log(`Banco SQLite:  ${opts.dbPath}`);
  if (opts.dryRun) console.log('Modo:          DRY-RUN (sem alterar o banco)');
  if (opts.days) console.log(`Filtro:        últimos ${opts.days} dia(s)`);

  if (!fs.existsSync(opts.logsDir)) {
    console.error(`Erro: pasta de logs não encontrada: ${opts.logsDir}`);
    process.exit(1);
  }

  const logFiles = fs
    .readdirSync(opts.logsDir)
    .filter(f => f.startsWith('app') && f.endsWith('.log'))
    .sort()
    .map(f => path.join(opts.logsDir, f));

  if (logFiles.length === 0) {
    console.log('Nenhum arquivo de log (app*.log) encontrado.');
    return;
  }

  const cutoffEpoch = opts.days
    ? Math.floor(Date.now() / 1000) - Math.round(opts.days * 86400)
    : null;

  const seenInBatch = new Set();
  const parsedRows = [];
  let pollEvents = 0;

  for (const file of logFiles) {
    const content = fs.readFileSync(file, 'utf8');
    const lines = content.split(/\r?\n/);
    let fileEvents = 0;
    for (const line of lines) {
      const rows = parseFetchOkLine(line);
      if (rows.length === 0) continue;
      const recentRows = rows.filter(row => cutoffEpoch === null || row.recorded_at_epoch >= cutoffEpoch);
      if (recentRows.length === 0) continue;
      fileEvents++;
      pollEvents++;
      for (const r of recentRows) {
        const dedupeKey = `${r.recorded_at_epoch}|${r.provider_id}|${r.group_name}|${r.bucket_id}`;
        if (seenInBatch.has(dedupeKey)) continue;
        seenInBatch.add(dedupeKey);
        parsedRows.push(r);
      }
    }
    console.log(`  • ${path.basename(file)}: ${fileEvents} consulta(s) encontrada(s)`);
  }

  parsedRows.sort((a, b) => a.recorded_at_epoch - b.recorded_at_epoch);

  if (parsedRows.length === 0) {
    console.log('Nenhuma leitura válida encontrada nos logs.');
    return;
  }

  const dbDir = path.dirname(opts.dbPath);
  if (!opts.dryRun) {
    fs.mkdirSync(dbDir, { recursive: true });
  }

  const db = new DatabaseSync(opts.dbPath);
  try {
    initSchema(db);

    const checkDupStmt = db.prepare(`
      SELECT 1 FROM quota_samples
      WHERE provider_id = ?
        AND group_name = ?
        AND bucket_id = ?
        AND (
          ABS(recorded_at_epoch - ?) <= 5
          OR (ABS(recorded_at_epoch - ?) <= 30 AND remaining_percent = ?)
        )
      LIMIT 1
    `);

    const insertStmt = db.prepare(`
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
      ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
    `);

    let toInsert = [];
    let skippedDup = 0;

    for (const r of parsedRows) {
      const exists = checkDupStmt.get(
        r.provider_id,
        r.group_name,
        r.bucket_id,
        r.recorded_at_epoch,
        r.recorded_at_epoch,
        r.remaining_percent
      );
      if (exists) {
        skippedDup++;
      } else {
        toInsert.push(r);
      }
    }

    if (!opts.dryRun && toInsert.length > 0) {
      db.exec('BEGIN IMMEDIATE');
      try {
        for (const r of toInsert) {
          insertStmt.run(
            r.recorded_at_utc,
            r.recorded_at_epoch,
            r.local_date,
            r.local_hour,
            r.local_weekday,
            r.provider_id,
            r.provider_name,
            r.group_name,
            r.bucket_id,
            r.bucket_name,
            r.window,
            r.remaining_fraction,
            r.remaining_percent,
            r.used_percent,
            r.reset_time_iso
          );
        }
        db.exec('COMMIT');
      } catch (err) {
        db.exec('ROLLBACK');
        throw err;
      }
    }

    const totalRow = db.prepare('SELECT COUNT(*) AS cnt FROM quota_samples').get();
    const firstDate = parsedRows[0].local_date;
    const lastDate = parsedRows[parsedRows.length - 1].local_date;

    console.log('');
    console.log('====================================================');
    console.log(`Arquivos lidos:          ${logFiles.length}`);
    console.log(`Consultas nos logs:      ${pollEvents} (${firstDate} até ${lastDate})`);
    console.log(`Registros nos logs:      ${parsedRows.length}`);
    console.log(`Já existentes (pulados): ${skippedDup}`);
    console.log(
      opts.dryRun
        ? `Seriam inseridos:        ${toInsert.length}`
        : `Inseridos agora:         ${toInsert.length}`
    );
    console.log(`Total no banco SQLite:   ${totalRow.cnt}`);
    console.log('====================================================');
  } finally {
    db.close();
  }
}

main();
