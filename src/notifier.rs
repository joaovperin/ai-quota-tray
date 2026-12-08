use crate::config::AppConfig;
use crate::logger::Logger;
use crate::providers::ProviderSnapshot;
use serde_json::json;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use winrt_notification::{Duration as ToastDuration, Sound, Toast};

pub fn send_toast(
    logger: &Logger,
    title: &str,
    body_line1: &str,
    body_line2: Option<&str>,
    sound_enabled: bool,
) -> Result<(), String> {
    let mut toast = Toast::new(Toast::POWERSHELL_APP_ID)
        .title(title)
        .text1(body_line1)
        .duration(ToastDuration::Short);

    if let Some(line2) = body_line2 {
        if !line2.trim().is_empty() {
            toast = toast.text2(line2);
        }
    }

    if sound_enabled {
        toast = toast.sound(Some(Sound::Default));
    } else {
        toast = toast.sound(None);
    }

    match toast.show() {
        Ok(_) => {
            logger.info(
                "TOAST_SENT",
                &format!("Notificação enviada: {} — {}", title, body_line1),
                body_line2.map(|l| json!({ "line2": l })),
            );
            Ok(())
        }
        Err(e) => {
            let msg = format!("Falha ao enviar Toast do Windows: {:?}", e);
            logger.error("TOAST_FAILED", &msg, Some(json!({ "title": title })));
            Err(msg)
        }
    }
}

/// Controla estado de notificações para evitar spam e detectar quedas/resets.
#[derive(Default)]
pub struct NotificationTracker {
    last_periodic_sent: Option<Instant>,
    last_periodic_signature: String,
    alerted_level: HashMap<String, u8>,
    last_percent: HashMap<String, u8>,
}

impl NotificationTracker {
    pub fn evaluate_and_notify(
        &mut self,
        logger: &Logger,
        cfg: &AppConfig,
        snapshots: &[ProviderSnapshot],
    ) {
        if !cfg.notifications_enabled {
            return;
        }

        let mut alert_messages: Vec<String> = Vec::new();
        let mut reset_messages: Vec<String> = Vec::new();
        let mut summary_lines: Vec<String> = Vec::new();
        let mut sig_parts: Vec<String> = Vec::new();

        for snap in snapshots {
            if !snap.enabled || !snap.ok {
                continue;
            }
            for group in &snap.groups {
                let mut bucket_parts = Vec::new();
                for bucket in &group.buckets {
                    let key = format!("{}:{}", snap.provider_id, bucket.id);
                    let pct = bucket.remaining_percent;
                    sig_parts.push(format!("{}={}", key, pct));

                    let short_win = match bucket.window.as_str() {
                        "5h" => "5h",
                        "weekly" => "Sem",
                        other => other,
                    };
                    bucket_parts.push(format!("{} {}%", short_win, pct));

                    if let Some(&prev) = self.last_percent.get(&key) {
                        if cfg.notify_on_reset && prev < 95 && pct >= 99 {
                            reset_messages.push(format!(
                                "{} — {} ({}) renovou para {}%!",
                                snap.provider_name, group.name, bucket.name, pct
                            ));
                        }
                    }
                    self.last_percent.insert(key.clone(), pct);

                    if cfg.low_quota_alerts_enabled {
                        let prev_level = *self.alerted_level.get(&key).unwrap_or(&0);
                        if pct <= cfg.critical_threshold_percent && prev_level < 2 {
                            alert_messages.push(format!(
                                "CRÍTICO: {} • {} ({}) em {}% (renova {})",
                                snap.provider_name, group.name, bucket.name, pct, bucket.reset_human
                            ));
                            self.alerted_level.insert(key, 2);
                        } else if pct <= cfg.warn_threshold_percent
                            && pct > cfg.critical_threshold_percent
                            && prev_level < 1
                        {
                            alert_messages.push(format!(
                                "Atenção: {} • {} ({}) em {}% (renova {})",
                                snap.provider_name, group.name, bucket.name, pct, bucket.reset_human
                            ));
                            self.alerted_level.insert(key, 1);
                        } else if pct > cfg.warn_threshold_percent.saturating_add(5) {
                            self.alerted_level.insert(key, 0);
                        }
                    }
                }
                if !bucket_parts.is_empty() {
                    summary_lines.push(format!("{}: {}", group.name, bucket_parts.join(" | ")));
                }
            }
        }

        if !alert_messages.is_empty() {
            let line1 = alert_messages[0].clone();
            let line2 = alert_messages.get(1).cloned();
            let _ = send_toast(
                logger,
                "⚠️ Alerta de Quota de IA",
                &line1,
                line2.as_deref(),
                cfg.notify_sound,
            );
        }

        if !reset_messages.is_empty() {
            let line1 = reset_messages[0].clone();
            let line2 = reset_messages.get(1).cloned();
            let _ = send_toast(
                logger,
                "🎉 Quota Renovada!",
                &line1,
                line2.as_deref(),
                cfg.notify_sound,
            );
        }

        if cfg.periodic_notify_enabled && !summary_lines.is_empty() {
            let interval = Duration::from_secs((cfg.periodic_notify_minutes.max(1) as u64) * 60);
            let now = Instant::now();
            let current_sig = sig_parts.join(";");

            let due = match self.last_periodic_sent {
                None => {
                    self.last_periodic_sent = Some(now);
                    self.last_periodic_signature = current_sig.clone();
                    false
                }
                Some(last) => now.duration_since(last) >= interval,
            };

            if due {
                let changed = current_sig != self.last_periodic_signature;
                if !cfg.periodic_only_if_changed || changed {
                    let line1 = summary_lines[0].clone();
                    let line2 = summary_lines.get(1).cloned();
                    let _ = send_toast(
                        logger,
                        "📊 Resumo de Quota de IA",
                        &line1,
                        line2.as_deref(),
                        cfg.notify_sound,
                    );
                    self.last_periodic_signature = current_sig.clone();
                } else {
                    logger.info(
                        "PERIODIC_SKIPPED",
                        "Resumo periódico ignorado porque o uso não mudou desde o último aviso.",
                        None,
                    );
                }
                self.last_periodic_sent = Some(now);
            }
        }
    }
}
