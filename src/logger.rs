use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const MAX_LOG_SIZE_BYTES: u64 = 2 * 1024 * 1024; // 2 MB por arquivo
const MAX_LOG_FILES: usize = 14; // Retenção dos últimos 14 arquivos de log

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEntry {
    pub timestamp: String,
    pub level: String,
    pub event: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
}

pub struct Logger {
    log_dir: PathBuf,
    max_file_bytes: u64,
    max_files: usize,
    lock: Mutex<()>,
}

impl Logger {
    pub fn new(log_dir: PathBuf) -> Self {
        Self::with_limits(log_dir, MAX_LOG_SIZE_BYTES, MAX_LOG_FILES)
    }

    pub fn with_limits(log_dir: PathBuf, max_file_bytes: u64, max_files: usize) -> Self {
        let _ = fs::create_dir_all(&log_dir);
        Self {
            log_dir,
            max_file_bytes,
            max_files: max_files.max(1),
            lock: Mutex::new(()),
        }
    }

    pub fn log_dir_path(&self) -> &PathBuf {
        &self.log_dir
    }

    /// Retorna o arquivo de log ativo do dia atual: `app-YYYY-MM-DD.log`
    pub fn current_log_file(&self) -> PathBuf {
        let today = Local::now().format("%Y-%m-%d");
        self.log_dir.join(format!("app-{}.log", today))
    }

    pub fn log_file_path(&self) -> PathBuf {
        self.current_log_file()
    }

    /// Lista todos os arquivos `app-*.log` ordenados do mais recente para o mais antigo (por mtime + nome).
    fn list_log_files_desc(&self) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(&self.log_dir) else {
            return vec![];
        };
        let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                let name = p.file_name()?.to_str()?;
                if p.is_file() && name.starts_with("app-") && name.ends_with(".log") {
                    let mtime = e
                        .metadata()
                        .and_then(|m| m.modified())
                        .unwrap_or(std::time::UNIX_EPOCH);
                    Some((mtime, p))
                } else {
                    None
                }
            })
            .collect();

        files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.file_name().cmp(&a.1.file_name())));
        files.into_iter().map(|(_, p)| p).collect()
    }

    /// Se o arquivo do dia atingir o tamanho limite, rotaciona incluindo hora/minuto/segundo
    /// (`app-YYYY-MM-DD_HH-MM-SS.log`).
    fn rotate_if_oversized(&self, active_file: &PathBuf) {
        if let Ok(meta) = fs::metadata(active_file) {
            if meta.len() >= self.max_file_bytes {
                let stamp = Local::now().format("%Y-%m-%d_%H-%M-%S");
                let mut archived = self.log_dir.join(format!("app-{}.log", stamp));
                if archived.exists() {
                    let millis = Local::now().format("%3f");
                    archived = self.log_dir.join(format!("app-{}_{}.log", stamp, millis));
                }
                let _ = fs::rename(active_file, archived);
            }
        }
    }

    /// Garante retenção mantendo no máximo `max_files` arquivos (nunca apaga o arquivo ativo).
    fn prune_old_files(&self, active_file: &PathBuf) {
        let files = self.list_log_files_desc();
        if files.len() > self.max_files {
            for old in &files[self.max_files..] {
                if old != active_file {
                    let _ = fs::remove_file(old);
                }
            }
        }
    }

    pub fn write(&self, level: &str, event: &str, message: &str, meta: Option<Value>) {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let entry = LogEntry {
            timestamp: Local::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string(),
            level: level.to_string(),
            event: event.to_string(),
            message: message.to_string(),
            meta,
        };
        let _ = fs::create_dir_all(&self.log_dir);
        let active_file = self.current_log_file();
        self.rotate_if_oversized(&active_file);

        if let Ok(line) = serde_json::to_string(&entry) {
            if let Ok(mut f) = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&active_file)
            {
                let _ = writeln!(f, "{}", line);
            }
        }
        self.prune_old_files(&active_file);
    }

    pub fn info(&self, event: &str, message: &str, meta: Option<Value>) {
        self.write("INFO", event, message, meta);
    }

    pub fn warn(&self, event: &str, message: &str, meta: Option<Value>) {
        self.write("WARN", event, message, meta);
    }

    pub fn error(&self, event: &str, message: &str, meta: Option<Value>) {
        self.write("ERROR", event, message, meta);
    }

    /// Lê as últimas `limit` entradas mais recentes (atravessando arquivos rotacionados se preciso).
    pub fn read_recent(&self, limit: usize) -> Vec<LogEntry> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut results = Vec::new();

        for file in self.list_log_files_desc() {
            if results.len() >= limit {
                break;
            }
            let Ok(content) = fs::read_to_string(&file) else {
                continue;
            };
            for line in content.lines().rev() {
                if line.trim().is_empty() {
                    continue;
                }
                let entry = serde_json::from_str::<LogEntry>(line).unwrap_or(LogEntry {
                    timestamp: String::new(),
                    level: "INFO".into(),
                    event: "RAW".into(),
                    message: line.to_string(),
                    meta: None,
                });
                results.push(entry);
                if results.len() >= limit {
                    break;
                }
            }
        }
        results
    }

    pub fn clear(&self) {
        {
            let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
            for file in self.list_log_files_desc() {
                let _ = fs::remove_file(file);
            }
        }
        self.info("LOG_CLEARED", "Histórico de logs limpo pelo usuário.", None);
    }

    /// Registra panic hook global para capturar crashes inesperados no log do dia.
    pub fn install_panic_hook(logger: Arc<Logger>) {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let loc = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "unknown".into());
            let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "panic sem mensagem".into()
            };
            logger.error(
                "PANIC",
                &format!("Crash capturado em {}: {}", loc, payload),
                None,
            );
            prev(info);
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daily_and_size_rotation_with_retention() {
        let tmp = std::env::temp_dir().join(format!("aiquota_log_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);

        let logger = Logger::with_limits(tmp.clone(), 180, 3);
        for i in 0..8 {
            logger.info("TEST", &format!("Mensagem de teste número {} com texto extra", i), None);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }

        let files = logger.list_log_files_desc();
        assert!(!files.is_empty());
        assert!(files.len() <= 3, "Retenção deveria manter no máximo 3 arquivos, encontrou {}", files.len());

        let fname = logger.current_log_file().file_name().unwrap().to_string_lossy().to_string();
        assert!(fname.starts_with("app-20") && fname.ends_with(".log"));

        let recent = logger.read_recent(20);
        assert!(!recent.is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }
}
