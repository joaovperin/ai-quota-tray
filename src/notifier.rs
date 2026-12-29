use crate::config::{self, AppConfig, QuotaDisplayMode};
use crate::logger::Logger;
use crate::providers::ProviderSnapshot;
use crate::tray_icon_gen::render_tray_rgba;
use serde_json::json;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use winrt_notification::{Duration as ToastDuration, IconCrop, Sound, Toast};

pub const APP_AUMID: &str = "AIQuotaTray.App";

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Gera um PNG uncompressed válido (sem dependências extras) a partir de RGBA para o ícone do Toast.
fn encode_uncompressed_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut c = 0xffff_ffffu32;
        for &b in data {
            c ^= b as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    (c >> 1) ^ 0xedb8_8320
                } else {
                    c >> 1
                };
            }
        }
        !c
    }

    fn adler32(data: &[u8]) -> u32 {
        let mut s1: u32 = 1;
        let mut s2: u32 = 0;
        for &b in data {
            s1 = (s1 + b as u32) % 65521;
            s2 = (s2 + s1) % 65521;
        }
        (s2 << 16) | s1
    }

    fn push_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let mut crc_input = Vec::with_capacity(4 + data.len());
        crc_input.extend_from_slice(kind);
        crc_input.extend_from_slice(data);
        out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
    }

    let stride = (width * 4) as usize;
    let mut raw = Vec::with_capacity((stride + 1) * height as usize);
    for y in 0..height as usize {
        raw.push(0); // filter type None
        raw.extend_from_slice(&rgba[y * stride..(y + 1) * stride]);
    }

    // Zlib stream com blocos stored (uncompressed, <= 65535 bytes por bloco)
    let mut zlib = Vec::with_capacity(raw.len() + 32);
    zlib.push(0x78);
    zlib.push(0x01);
    let mut pos = 0;
    while pos < raw.len() {
        let end = (pos + 65535).min(raw.len());
        let chunk = &raw[pos..end];
        let is_final = if end == raw.len() { 1u8 } else { 0u8 };
        zlib.push(is_final);
        let len = chunk.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(chunk);
        pos = end;
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = Vec::new();
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    push_chunk(&mut png, b"IHDR", &ihdr);
    push_chunk(&mut png, b"IDAT", &zlib);
    push_chunk(&mut png, b"IEND", &[]);
    png
}

/// Garante um arquivo PNG de ícone no AppData para anexar nas notificações Toast.
fn ensure_toast_icon(percent: Option<u8>, mode: QuotaDisplayMode) -> Option<PathBuf> {
    let dir = config::data_dir();
    let _ = fs::create_dir_all(&dir);
    let icon_path = dir.join("toast-icon.png");
    let (rgba, w, h) = render_tray_rgba(percent.or(Some(85)), mode);
    let png = encode_uncompressed_png(w, h, &rgba);
    fs::write(&icon_path, png).ok()?;
    Some(icon_path)
}

fn show_toast_with_id(
    app_id: &str,
    title: &str,
    body_line1: &str,
    body_line2: Option<&str>,
    sound_enabled: bool,
    icon_path: Option<&PathBuf>,
) -> Result<(), String> {
    let t = escape_xml(title);
    let l1 = escape_xml(body_line1);
    let mut toast = Toast::new(app_id)
        .title(&t)
        .text1(&l1)
        .duration(ToastDuration::Short);

    if let Some(p) = icon_path {
        toast = toast.icon(p, IconCrop::Circular, "AI Quota Tray");
    }

    if let Some(line2) = body_line2 {
        if !line2.trim().is_empty() {
            let l2 = escape_xml(line2);
            toast = toast.text2(&l2);
        }
    }

    if sound_enabled {
        toast = toast.sound(Some(Sound::Default));
    } else {
        toast = toast.sound(None);
    }

    toast.show().map_err(|e| format!("{:?}", e))
}

pub fn send_toast(
    logger: &Logger,
    title: &str,
    body_line1: &str,
    body_line2: Option<&str>,
    sound_enabled: bool,
    headline_percent: Option<u8>,
    display_mode: QuotaDisplayMode,
) -> Result<(), String> {
    let icon_path = ensure_toast_icon(headline_percent, display_mode);

    // Usa o AUMID próprio se já existir no Windows, com fallback automático para POWERSHELL_APP_ID
    // (sem gravar nada no Registro do Windows em runtime -> zero falso-positivo no Defender!).
    match show_toast_with_id(
        APP_AUMID,
        title,
        body_line1,
        body_line2,
        sound_enabled,
        icon_path.as_ref(),
    ) {
        Ok(_) => {
            logger.info(
                "TOAST_SENT",
                &format!("Notificação enviada: {} — {}", title, body_line1),
                body_line2.map(|l| json!({ "line2": l })),
            );
            Ok(())
        }
        Err(_) => match show_toast_with_id(
            Toast::POWERSHELL_APP_ID,
            title,
            body_line1,
            body_line2,
            sound_enabled,
            icon_path.as_ref(),
        ) {
            Ok(_) => {
                logger.info(
                    "TOAST_SENT",
                    &format!("Notificação enviada: {} — {}", title, body_line1),
                    body_line2.map(|l| json!({ "line2": l })),
                );
                Ok(())
            }
            Err(e) => {
                let msg = format!("Falha ao enviar Toast do Windows: {}", e);
                logger.error("TOAST_FAILED", &msg, Some(json!({ "title": title })));
                Err(msg)
            }
        },
    }
}

fn format_bucket_summary_part(
    short_win: &str,
    remaining_percent: u8,
    used_percent: u8,
    mode: QuotaDisplayMode,
) -> String {
    let shown = mode.display_bucket_percent(remaining_percent, used_percent);
    match mode {
        QuotaDisplayMode::Remaining => format!("{} {}%", short_win, shown),
        QuotaDisplayMode::Used => format!("{} {}% uso", short_win, shown),
    }
}

fn format_reset_message(
    provider_name: &str,
    group_name: &str,
    bucket_name: &str,
    remaining_percent: u8,
    used_percent: u8,
    mode: QuotaDisplayMode,
) -> String {
    let shown = mode.display_bucket_percent(remaining_percent, used_percent);
    match mode {
        QuotaDisplayMode::Remaining => format!(
            "{} — {} ({}) renovou para {}%!",
            provider_name, group_name, bucket_name, shown
        ),
        QuotaDisplayMode::Used => format!(
            "{} — {} ({}) renovou para {}% em uso!",
            provider_name, group_name, bucket_name, shown
        ),
    }
}

fn format_alert_message(
    critical: bool,
    provider_name: &str,
    group_name: &str,
    bucket_name: &str,
    remaining_percent: u8,
    used_percent: u8,
    reset_human: &str,
    mode: QuotaDisplayMode,
) -> String {
    let prefix = if critical { "CRÍTICO" } else { "Atenção" };
    let shown = mode.display_bucket_percent(remaining_percent, used_percent);
    let suffix = match mode {
        QuotaDisplayMode::Remaining => "restante",
        QuotaDisplayMode::Used => "em uso",
    };
    format!(
        "{}: {} • {} ({}) em {}% {} (renova {})",
        prefix, provider_name, group_name, bucket_name, shown, suffix, reset_human
    )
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
        headline_percent: Option<u8>,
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
                    bucket_parts.push(format_bucket_summary_part(
                        short_win,
                        bucket.remaining_percent,
                        bucket.used_percent,
                        cfg.quota_display_mode,
                    ));

                    if let Some(&prev) = self.last_percent.get(&key) {
                        if cfg.notify_on_reset && prev < 95 && pct >= 99 {
                            reset_messages.push(format_reset_message(
                                &snap.provider_name,
                                &group.name,
                                &bucket.name,
                                bucket.remaining_percent,
                                bucket.used_percent,
                                cfg.quota_display_mode,
                            ));
                        }
                    }
                    self.last_percent.insert(key.clone(), pct);

                    if cfg.low_quota_alerts_enabled {
                        let prev_level = *self.alerted_level.get(&key).unwrap_or(&0);
                        if pct <= cfg.critical_threshold_percent && prev_level < 2 {
                            alert_messages.push(format_alert_message(
                                true,
                                &snap.provider_name,
                                &group.name,
                                &bucket.name,
                                bucket.remaining_percent,
                                bucket.used_percent,
                                &bucket.reset_human,
                                cfg.quota_display_mode,
                            ));
                            self.alerted_level.insert(key, 2);
                        } else if pct <= cfg.warn_threshold_percent
                            && pct > cfg.critical_threshold_percent
                            && prev_level < 1
                        {
                            alert_messages.push(format_alert_message(
                                false,
                                &snap.provider_name,
                                &group.name,
                                &bucket.name,
                                bucket.remaining_percent,
                                bucket.used_percent,
                                &bucket.reset_human,
                                cfg.quota_display_mode,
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
                headline_percent,
                cfg.quota_display_mode,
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
                Some(100),
                cfg.quota_display_mode,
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
                        headline_percent,
                        cfg.quota_display_mode,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_messages_for_remaining_and_used_modes() {
        assert_eq!(
            format_bucket_summary_part("5h", 35, 65, QuotaDisplayMode::Remaining),
            "5h 35%"
        );
        assert_eq!(
            format_bucket_summary_part("5h", 35, 65, QuotaDisplayMode::Used),
            "5h 65% uso"
        );

        let alert_rem = format_alert_message(
            true,
            "Codex",
            "Codex",
            "Limite 5 horas",
            15,
            85,
            "em 2h",
            QuotaDisplayMode::Remaining,
        );
        assert!(alert_rem.contains("em 15% restante"));

        let alert_used = format_alert_message(
            true,
            "Codex",
            "Codex",
            "Limite 5 horas",
            15,
            85,
            "em 2h",
            QuotaDisplayMode::Used,
        );
        assert!(alert_used.contains("em 85% em uso"));

        let reset_rem = format_reset_message("Agy", "Gemini", "5h", 100, 0, QuotaDisplayMode::Remaining);
        assert!(reset_rem.contains("renovou para 100%!"));
        let reset_used = format_reset_message("Agy", "Gemini", "5h", 100, 0, QuotaDisplayMode::Used);
        assert!(reset_used.contains("renovou para 0% em uso!"));
    }
}
