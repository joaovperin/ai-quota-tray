#![cfg_attr(all(not(debug_assertions), not(test)), windows_subsystem = "windows")]

mod autostart;
mod config;
mod db;
mod hidden_exec;
mod http_client;
mod logger;
mod notifier;
mod providers;
mod single_instance;
mod tray_icon_gen;
mod updater;

use chrono::{Local, Utc};
use config::{AppConfig, QuotaDisplayMode};
use db::{HistoryFilter, QuotaDb};
use hidden_exec::ExecStrategy;
use http::{Response, StatusCode};
use logger::Logger;
use notifier::{send_toast, NotificationTracker};
use providers::{quota_account, ProviderConfig, ProviderRegistry, ProviderSnapshot};
use serde_json::{json, Value};
use single_instance::SingleInstanceGuard;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tao::{
    dpi::LogicalSize,
    event::{Event, StartCause, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    window::{Icon as WinIcon, Theme, WindowBuilder},
};
use tray_icon::{
    menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    Icon as TrayIconImage, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
};
use wry::{WebContext, WebViewBuilder};

const INDEX_HTML: &str = include_str!("../ui/index.html");
const WINDOW_TITLE: &str = "AI Quota Tray";
const SINGLE_INSTANCE_MUTEX: &str = "Local\\AIQuotaTraySingleInstance_v1";

const ID_OPEN_PANEL: &str = "open_panel";
const ID_OPEN_CHARTS: &str = "open_charts";
const ID_REFRESH_NOW: &str = "refresh_now";
const ID_TOGGLE_NOTIF: &str = "toggle_notif";
const ID_TEST_TOAST: &str = "test_toast";
const ID_TOGGLE_AUTOSTART: &str = "toggle_autostart";
const ID_OPEN_WEB_PREFIX: &str = "open_web:";
const ID_OPEN_LOGS: &str = "open_logs";
const ID_QUIT: &str = "quit";

#[derive(Debug, Clone)]
enum UserEvent {
    QuotaUpdated,
    ShowPanel,
    HidePanel,
    MenuAction(String),
    ConfigChanged,
    UpdateChanged,
    RestartForUpdate,
}

struct SharedState {
    registry: ProviderRegistry,
    logger: Arc<Logger>,
    db: Option<Arc<QuotaDb>>,
    config: Mutex<AppConfig>,
    snapshots: Mutex<Vec<ProviderSnapshot>>,
    is_fetching: Mutex<bool>,
    tracker: Mutex<NotificationTracker>,
    updater: Mutex<updater::Updater>,
    wake_signal: (Mutex<u64>, Condvar),
    proxy: EventLoopProxy<UserEvent>,
}

impl SharedState {
    fn update_json(&self) -> Value {
        let state = self.updater.lock().unwrap_or_else(|e| e.into_inner());
        json!({ "ok": true, "currentVersion": env!("CARGO_PKG_VERSION"), "update": &*state })
    }

    fn check_updates(&self, manual: bool) {
        {
            let mut state = self.updater.lock().unwrap_or_else(|e| e.into_inner());
            if state.busy || (!manual && !state.daily_check_due()) {
                return;
            }
            state.busy = true;
            state.error = None;
        }
        let _ = self.proxy.send_event(UserEvent::UpdateChanged);
        let result = updater::check();
        let notice = {
            let mut state = self.updater.lock().unwrap_or_else(|e| e.into_inner());
            state.busy = false;
            state.checked_at = Some(Utc::now().timestamp());
            match result {
                Ok(available) => {
                    let notice = available.as_ref().map(|release| &release.version)
                        .filter(|version| state.notified.as_ref() != Some(*version)).cloned();
                    if let Some(ref version) = notice {
                        state.notified = Some(version.clone());
                        self.logger.info("UPDATE_AVAILABLE", &format!("Versão {version} disponível."), None);
                    }
                    state.available = available;
                    notice
                }
                Err(error) => {
                    self.logger.warn("UPDATE_CHECK_FAILED", &error, None);
                    state.error = Some(error);
                    None
                }
            }
        };
        let _ = self.proxy.send_event(UserEvent::UpdateChanged);
        if let Some(version) = notice {
            let cfg = self.config.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if cfg.notifications_enabled && !manual {
                let _ = send_toast(&self.logger, "Atualização do AI Quota Tray",
                    &format!("A versão {version} está disponível."),
                    Some("Abra Configurações para baixar e instalar."), cfg.notify_sound, None, cfg.quota_display_mode);
            }
        }
    }

    fn install_update(&self) {
        let release = {
            let mut state = self.updater.lock().unwrap_or_else(|e| e.into_inner());
            if state.busy {
                return;
            }
            let Some(release) = state.available.clone().filter(|release| release.installable) else {
                return;
            };
            state.busy = true;
            state.error = None;
            release
        };
        let _ = self.proxy.send_event(UserEvent::UpdateChanged);
        match updater::install(&release) {
            Ok(()) => {
                self.logger.info("UPDATE_INSTALLING", &format!("Instalando versão {}.", release.version), None);
                let _ = self.proxy.send_event(UserEvent::RestartForUpdate);
            }
            Err(error) => {
                self.logger.error("UPDATE_INSTALL_FAILED", &error, None);
                let mut state = self.updater.lock().unwrap_or_else(|e| e.into_inner());
                state.error = Some(error);
                state.busy = false;
            }
        }
        let _ = self.proxy.send_event(UserEvent::UpdateChanged);
    }

    fn trigger_poll_now(&self) {
        let (lock, cvar) = &self.wake_signal;
        let mut gen = lock.lock().unwrap_or_else(|e| e.into_inner());
        *gen = gen.wrapping_add(1);
        cvar.notify_all();
    }

    fn fetch_all(&self) -> Vec<ProviderSnapshot> {
        {
            let mut fetching = self.is_fetching.lock().unwrap_or_else(|e| e.into_inner());
            if *fetching {
                return self.snapshots.lock().unwrap_or_else(|e| e.into_inner()).clone();
            }
            *fetching = true;
        }

        let cfg = self.config.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let now_utc = Utc::now().to_rfc3339();
        let now_local = Local::now().format("%H:%M:%S").to_string();

        let strategy = cfg.cli_exec_strategy;
        let providers = self.registry.providers();
        let snaps: Vec<ProviderSnapshot> = std::thread::scope(|scope| {
            let handles: Vec<_> = providers
                .iter()
                .map(|provider| {
                    let pcfg = cfg
                        .providers
                        .get(provider.id())
                        .cloned()
                        .unwrap_or_else(|| ProviderConfig::with_enabled(provider.default_enabled()));
                    let now_utc = now_utc.clone();
                    let now_local = now_local.clone();
                    let logger = Arc::clone(&self.logger);

                    scope.spawn(move || {
                        if !pcfg.enabled {
                            return ProviderSnapshot {
                                provider_id: provider.id().to_string(),
                                provider_name: provider.display_name().to_string(),
                                provider_description: provider.description().to_string(),
                                settings_url: provider.settings_url().map(String::from),
                                enabled: false,
                                ok: true,
                                error: None,
                                fetched_at_iso: now_utc,
                                fetched_at_local: now_local,
                                groups: vec![],
                            };
                        }

                        let t0 = Instant::now();
                        let mode_label = if provider.uses_cli_exec() {
                            strategy.display_name()
                        } else {
                            "HTTPS API"
                        };
                        let mode_key = if provider.uses_cli_exec() {
                            strategy.as_str()
                        } else {
                            "https_api"
                        };

                        logger.info(
                            "PROVIDER_FETCH_START",
                            &format!(
                                "Consultando quota em \"{}\" [modo: {}]...",
                                provider.display_name(),
                                mode_label
                            ),
                            Some(json!({ "provider": provider.id(), "execStrategy": mode_key })),
                        );

                        match provider.fetch(&pcfg, strategy) {
                            Ok(groups) => {
                                let elapsed_ms = t0.elapsed().as_millis();
                                let quotas: Vec<_> = groups.iter().map(|group| {
                                    json!({
                                        "account": quota_account(provider.id(), &group.name, group.account_id.as_deref()),
                                        "groupName": group.name,
                                        "buckets": group.buckets,
                                    })
                                }).collect();
                                let summary: Vec<String> = groups
                                    .iter()
                                    .map(|group| {
                                        let account = quota_account(provider.id(), &group.name, group.account_id.as_deref());
                                        let quotas = group.buckets.iter()
                                            .map(|bucket| format!("{} {}%", bucket.window, bucket.remaining_percent))
                                            .collect::<Vec<_>>().join(" / ");
                                        let quotas = if quotas.is_empty() { "aguardando leitura" } else { &quotas };
                                        format!("{} • {} ({})", account.name, group.name, quotas)
                                    })
                                    .collect();
                                logger.info(
                                    "PROVIDER_FETCH_OK",
                                    &format!(
                                        "\"{}\" respondeu em {} ms [{}]: {}",
                                        provider.display_name(),
                                        elapsed_ms,
                                        mode_label,
                                        summary.join(" | ")
                                    ),
                                    Some(json!({
                                        "provider": provider.id(),
                                        "providerName": provider.display_name(),
                                        "durationMs": elapsed_ms,
                                        "execStrategy": mode_key,
                                        "fetchedAtIso": now_utc,
                                        "quotas": quotas,
                                    })),
                                );
                                ProviderSnapshot {
                                    provider_id: provider.id().to_string(),
                                    provider_name: provider.display_name().to_string(),
                                    provider_description: provider.description().to_string(),
                                    settings_url: provider.settings_url().map(String::from),
                                    enabled: true,
                                    ok: true,
                                    error: None,
                                    fetched_at_iso: now_utc,
                                    fetched_at_local: now_local,
                                    groups,
                                }
                            }
                            Err(err) => {
                                let elapsed_ms = t0.elapsed().as_millis();
                                logger.error(
                                    "PROVIDER_FETCH_FAILED",
                                    &format!(
                                        "Falha ao consultar \"{}\" [{}]: {}",
                                        provider.display_name(),
                                        mode_label,
                                        err
                                    ),
                                    Some(json!({
                                        "provider": provider.id(),
                                        "durationMs": elapsed_ms,
                                        "execStrategy": mode_key
                                    })),
                                );
                                ProviderSnapshot {
                                    provider_id: provider.id().to_string(),
                                    provider_name: provider.display_name().to_string(),
                                    provider_description: provider.description().to_string(),
                                    settings_url: provider.settings_url().map(String::from),
                                    enabled: true,
                                    ok: false,
                                    error: Some(err),
                                    fetched_at_iso: now_utc,
                                    fetched_at_local: now_local,
                                    groups: vec![],
                                }
                            }
                        }
                    })
                })
                .collect();

            handles
                .into_iter()
                .filter_map(|h| h.join().ok())
                .collect()
        });

        {
            let mut guard = self.snapshots.lock().unwrap_or_else(|e| e.into_inner());
            *guard = snaps.clone();
        }
        if let Some(ref db) = self.db {
            match db.record_snapshots(&snaps) {
                Ok(saved) if saved > 0 => {
                    self.logger.info(
                        "DB_SAMPLES_SAVED",
                        &format!("{} registro(s) de quota salvos no histórico SQLite.", saved),
                        Some(json!({ "savedRows": saved })),
                    );
                }
                Ok(_) => {}
                Err(e) => {
                    self.logger.error(
                        "DB_SAVE_FAILED",
                        &format!("Falha ao salvar histórico no SQLite: {}", e),
                        None,
                    );
                }
            }
        }
        {
            let mut fetching = self.is_fetching.lock().unwrap_or_else(|e| e.into_inner());
            *fetching = false;
        }
        {
            let headline = compute_headline_percent(&snaps);
            let mut tracker = self.tracker.lock().unwrap_or_else(|e| e.into_inner());
            tracker.evaluate_and_notify(&self.logger, &cfg, &snaps, headline);
        }

        let _ = self.proxy.send_event(UserEvent::QuotaUpdated);
        snaps
    }

    fn state_json(&self) -> Value {
        let cfg = self.config.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let snaps = self.snapshots.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let fetching = *self.is_fetching.lock().unwrap_or_else(|e| e.into_inner());
        json!({
            "ok": true,
            "isFetching": fetching,
            "config": cfg,
            "autostartEnabled": autostart::is_autostart_enabled(),
            "registeredProviders": self.registry.list_infos(),
            "execStrategies": ExecStrategy::all_infos(),
            "snapshots": snaps,
            "configDir": config::data_dir().to_string_lossy(),
            "dbPath": config::data_dir().join("quota_history.db").to_string_lossy(),
            "logFile": self.logger.log_file_path().to_string_lossy()
        })
    }
}

fn compute_headline_percent(snaps: &[ProviderSnapshot]) -> Option<u8> {
    let mut min_short: Option<u8> = None;
    let mut min_any: Option<u8> = None;
    for s in snaps {
        if !s.enabled || !s.ok {
            continue;
        }
        for g in &s.groups {
            for b in &g.buckets {
                min_any = Some(min_any.map_or(b.remaining_percent, |m| m.min(b.remaining_percent)));
                if b.window == "5h" || b.window == "daily" {
                    min_short =
                        Some(min_short.map_or(b.remaining_percent, |m| m.min(b.remaining_percent)));
                }
            }
        }
    }
    min_short.or(min_any)
}

fn build_tooltip(cfg: &AppConfig, snaps: &[ProviderSnapshot]) -> String {
    if snaps.is_empty() {
        return "AI Quota Tray - Consultando...".into();
    }
    let updated_at = snaps
        .iter()
        .find(|s| s.enabled)
        .map(|s| s.fetched_at_local.as_str())
        .unwrap_or("");
    let mode_tag = if cfg.quota_display_mode.is_used() {
        " - Em uso"
    } else {
        ""
    };
    let header = if updated_at.len() >= 5 {
        format!("AI Quota Tray{} ({})", mode_tag, &updated_at[..5])
    } else {
        format!("AI Quota Tray{}", mode_tag)
    };
    let mut lines = vec![header];
    for s in snaps {
        if !s.enabled {
            continue;
        }
        if !s.ok {
            let short_prov = match s.provider_id.as_str() {
                "antigravity" => "AGY",
                "codex" => "Codex",
                "claude_code" => "Claude",
                _ => &s.provider_name,
            };
            lines.push(format!("{}: Erro", short_prov));
            continue;
        }
        for g in &s.groups {
            let parts: Vec<String> = g
                .buckets
                .iter()
                .take(2)
                .map(|b| {
                    let w = match b.window.as_str() {
                        "5h" => "5h",
                        "weekly" => "Sem",
                        "daily" => "Dia",
                        "monthly" => "Mês",
                        o => o,
                    };
                    let pct = cfg
                        .quota_display_mode
                        .display_bucket_percent(b.remaining_percent, b.used_percent);
                    format!("{} {}%", w, pct)
                })
                .collect();
            if !parts.is_empty() {
                let short_group = g
                    .name
                    .replace(" Models", "")
                    .replace(" models", "")
                    .replace("Claude and GPT", "AGY 3P")
                    .replace("Claude Code", "Claude");
                lines.push(format!("{}: {}", short_group, parts.join(" | ")));
            }
        }
    }
    let full = lines.join("\n");
    full.chars().take(125).collect()
}

fn build_tray_menu(cfg: &AppConfig, snaps: &[ProviderSnapshot]) -> Menu {
    let menu = Menu::new();

    if snaps.is_empty() {
        let _ = menu.append(&MenuItem::new("Consultando quota...", false, None));
    } else {
        for s in snaps {
            if !s.enabled {
                continue;
            }
            let header = format!("── {} ──", s.provider_name);
            let _ = menu.append(&MenuItem::new(&header, false, None));
            if !s.ok {
                let err_msg = s.error.as_deref().unwrap_or("Erro ao consultar");
                let short_err: String = err_msg.chars().take(65).collect();
                let _ = menu.append(&MenuItem::new(&format!("⚠ {}", short_err), false, None));
            } else {
                for g in &s.groups {
                    if g.buckets.is_empty() {
                        let label = format!("{} • Aguardando leitura do Orca", g.name);
                        let _ = menu.append(&MenuItem::new(&label, false, None));
                    }
                    for b in &g.buckets {
                        let dot = if b.remaining_percent >= 60 {
                            "🟢"
                        } else if b.remaining_percent >= 25 {
                            "🟡"
                        } else {
                            "🔴"
                        };
                        let pct = cfg
                            .quota_display_mode
                            .display_bucket_percent(b.remaining_percent, b.used_percent);
                        let label = if cfg.quota_display_mode.is_used() {
                            format!(
                                "{} {} • {}: {}% em uso ({})",
                                dot, g.name, b.name, pct, b.reset_human
                            )
                        } else {
                            format!(
                                "{} {} • {}: {}% ({})",
                                dot, g.name, b.name, pct, b.reset_human
                            )
                        };
                        let _ = menu.append(&MenuItem::new(&label, false, None));
                    }
                }
            }
        }
    }

    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&MenuItem::with_id(
        ID_OPEN_PANEL,
        "📊 Abrir Painel e Configurações",
        true,
        None,
    ));
    let _ = menu.append(&MenuItem::with_id(
        ID_OPEN_CHARTS,
        "📈 Gráficos de Uso",
        true,
        None,
    ));
    let _ = menu.append(&MenuItem::with_id(ID_REFRESH_NOW, "↻ Atualizar Agora", true, None));
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&CheckMenuItem::with_id(
        ID_TOGGLE_NOTIF,
        "🔔 Notificações Ativas",
        true,
        cfg.notifications_enabled,
        None,
    ));
    let _ = menu.append(&MenuItem::with_id(
        ID_TEST_TOAST,
        "📩 Enviar Notificação de Teste",
        true,
        None,
    ));
    let _ = menu.append(&MenuItem::with_id(
        ID_TOGGLE_AUTOSTART,
        "🚀 Pasta Inicializar do Windows",
        true,
        None,
    ));
    for s in snaps {
        if s.enabled {
            if s.settings_url.is_some() {
                let id = format!("{}{}", ID_OPEN_WEB_PREFIX, s.provider_id);
                let label = format!("🌐 Abrir Web: {}", s.provider_name);
                let _ = menu.append(&MenuItem::with_id(id, &label, true, None));
            }
        }
    }
    let _ = menu.append(&MenuItem::with_id(
        ID_OPEN_LOGS,
        "📋 Abrir Pasta de Logs",
        true,
        None,
    ));
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&MenuItem::with_id(ID_QUIT, "✕ Sair", true, None));
    menu
}

fn open_external_url(url: &str) {
    let op: Vec<u16> = OsStr::new("open").encode_wide().chain(std::iter::once(0)).collect();
    let target: Vec<u16> = OsStr::new(url).encode_wide().chain(std::iter::once(0)).collect();
    unsafe {
        windows_sys::Win32::UI::Shell::ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        );
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex_str, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn query_param(query: &str, key: &str) -> Option<String> {
    let prefix = format!("{}=", key);
    query
        .split('&')
        .find_map(|kv| kv.strip_prefix(&prefix))
        .map(percent_decode)
}

fn json_resp(status: u16, val: Value) -> Response<Vec<u8>> {
    let body = serde_json::to_vec(&val).unwrap_or_else(|_| b"{\"ok\":false}".to_vec());
    Response::builder()
        .status(StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR))
        .header("Content-Type", "application/json; charset=utf-8")
        .header("Cache-Control", "no-store")
        .body(body)
        .unwrap()
}

fn update_tray_visuals(tray: &TrayIcon, shared: &SharedState) {
    let cfg = shared.config.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let snaps = shared.snapshots.lock().unwrap_or_else(|e| e.into_inner()).clone();

    let headline = compute_headline_percent(&snaps);
    let (rgba, w, h) = tray_icon_gen::render_tray_rgba(headline, cfg.quota_display_mode);
    if let Ok(icon) = TrayIconImage::from_rgba(rgba, w, h) {
        if let Err(e) = tray.set_icon(Some(icon)) {
            shared
                .logger
                .warn("TRAY_ICON_UPDATE_WARN", &format!("Falha ao atualizar ícone: {}", e), None);
        }
    }
    let _ = tray.set_tooltip(Some(build_tooltip(&cfg, &snaps)));
    let menu = build_tray_menu(&cfg, &snaps);
    tray.set_menu(Some(Box::new(menu)));
}

fn main() {
    let logger = Arc::new(Logger::new(config::data_dir().join("logs")));
    Logger::install_panic_hook(Arc::clone(&logger));

    let start_minimized = std::env::args().any(|a| a == "--minimized");

    // Garante instância única: se já houver uma rodando, foca a janela existente e sai limpo!
    let _single_instance = match SingleInstanceGuard::acquire(SINGLE_INSTANCE_MUTEX, WINDOW_TITLE) {
        Some(g) => g,
        None => {
            logger.info(
                "SECOND_INSTANCE_FOCUSED",
                "Outra instância já estava rodando; janela existente trazida para frente.",
                None,
            );
            return;
        }
    };

    logger.info(
        "APP_STARTED",
        "AI Quota Tray iniciado.",
        Some(json!({
            "pid": std::process::id(),
            "startMinimized": start_minimized,
            "dataDir": config::data_dir().to_string_lossy()
        })),
    );

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let mut initial_cfg = config::load_config();
    initial_cfg.start_with_windows = autostart::is_autostart_enabled();

    let db_path = config::data_dir().join("quota_history.db");
    let db = match QuotaDb::open(db_path.clone()) {
        Ok(instance) => {
            logger.info(
                "DB_READY",
                &format!("Banco SQLite inicializado em {}", db_path.display()),
                Some(json!({ "dbPath": db_path.to_string_lossy() })),
            );
            Some(Arc::new(instance))
        }
        Err(e) => {
            logger.error(
                "DB_INIT_FAILED",
                &format!("Não foi possível abrir o banco SQLite: {}", e),
                None,
            );
            None
        }
    };

    let shared = Arc::new(SharedState {
        registry: ProviderRegistry::new(),
        logger: Arc::clone(&logger),
        db,
        config: Mutex::new(initial_cfg.clone()),
        snapshots: Mutex::new(Vec::new()),
        is_fetching: Mutex::new(false),
        tracker: Mutex::new(NotificationTracker::default()),
        updater: Mutex::new(updater::Updater::load()),
        wake_signal: (Mutex::new(0), Condvar::new()),
        proxy: proxy.clone(),
    });

    // Cria a janela e o WebView2 UMA ÚNICA VEZ ANTES do event_loop.run()
    // (evita tela branca, evita conflito de WebView2 e permite ocultar instantaneamente no X!)
    let (init_rgba, iw, ih) = tray_icon_gen::render_tray_rgba(None, initial_cfg.quota_display_mode);
    let mut wb = WindowBuilder::new()
        .with_title(WINDOW_TITLE)
        .with_inner_size(LogicalSize::new(700.0, 760.0))
        .with_min_inner_size(LogicalSize::new(520.0, 560.0))
        .with_theme(Some(Theme::Dark))
        .with_visible(!start_minimized);

    if let Ok(win_icon) = WinIcon::from_rgba(init_rgba.clone(), iw, ih) {
        wb = wb.with_window_icon(Some(win_icon));
    }

    let window = wb.build(&event_loop).expect("Falha ao criar janela principal");

    // Isola os dados do WebView2 dentro de %APPDATA%\AIQuotaTray\webview2 (não suja a pasta do .exe)
    let webview_dir = config::data_dir().join("webview2");
    let _ = std::fs::create_dir_all(&webview_dir);
    let mut web_context = WebContext::new(Some(webview_dir.clone()));

    let shared_proto = Arc::clone(&shared);
    let webview = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_asynchronous_custom_protocol("aiquota".into(), move |_id, req, responder| {
            let method = req.method().as_str().to_uppercase();
            let path = req.uri().path().to_string();
            let query = req.uri().query().unwrap_or("").to_string();
            let body = req.body().clone();
            let update_action = req.headers().get("x-aiquota-action").is_some_and(|v| v == "update");

            if !path.starts_with("/api/") {
                let resp = Response::builder()
                    .status(StatusCode::OK)
                    .header("Content-Type", "text/html; charset=utf-8")
                    .header("Cache-Control", "no-store")
                    .body(INDEX_HTML.as_bytes().to_vec())
                    .unwrap();
                responder.respond(resp);
                return;
            }

            let st = Arc::clone(&shared_proto);
            std::thread::spawn(move || {
                let resp = match (method.as_str(), path.as_str()) {
                    ("GET", "/api/state") => json_resp(200, st.state_json()),
                    ("GET", "/api/update") => json_resp(200, st.update_json()),
                    ("POST", "/api/update/check") if update_action => {
                        st.check_updates(true);
                        json_resp(200, st.update_json())
                    }
                    ("POST", "/api/update/install") if update_action => {
                        st.install_update();
                        json_resp(200, st.update_json())
                    }
                    ("GET", "/api/history") => {
                        let range = query_param(&query, "range").unwrap_or_else(|| "7d".into());
                        let series = query_param(&query, "series");
                        let provider = query_param(&query, "provider");
                        let account = query_param(&query, "account");
                        let filter = HistoryFilter {
                            provider: provider.as_deref().filter(|id| !id.is_empty()),
                            account: account.as_deref().filter(|id| !id.is_empty()),
                            series: series.as_deref(),
                        };
                        match st.db {
                            Some(ref db) => match db.query_history(&range, filter) {
                                Ok(hist) => json_resp(
                                    200,
                                    serde_json::to_value(hist)
                                        .unwrap_or_else(|_| json!({ "ok": false, "error": "Erro de serialização" })),
                                ),
                                Err(e) => {
                                    st.logger.error("DB_QUERY_FAILED", &e, None);
                                    json_resp(500, json!({ "ok": false, "error": e }))
                                }
                            },
                            None => json_resp(
                                500,
                                json!({ "ok": false, "error": "Banco SQLite não está inicializado." }),
                            ),
                        }
                    }
                    ("POST", "/api/open-db-dir") => {
                        let db_file = st
                            .db
                            .as_ref()
                            .and_then(|d| d.db_path().map(PathBuf::from))
                            .unwrap_or_else(|| config::data_dir().join("quota_history.db"));
                        if db_file.exists() {
                            let _ = Command::new("explorer.exe")
                                .arg(format!("/select,{}", db_file.to_string_lossy()))
                                .spawn();
                        } else {
                            let _ = Command::new("explorer.exe").arg(config::data_dir()).spawn();
                        }
                        json_resp(200, json!({ "ok": true }))
                    }
                    ("GET", "/api/logs") => {
                        let limit = query
                            .split('&')
                            .find_map(|kv| kv.strip_prefix("limit="))
                            .and_then(|v| v.parse::<usize>().ok())
                            .unwrap_or(150);
                        json_resp(200, json!({ "ok": true, "logs": st.logger.read_recent(limit) }))
                    }
                    ("POST", "/api/logs/clear") => {
                        st.logger.clear();
                        json_resp(200, json!({ "ok": true, "logs": st.logger.read_recent(150) }))
                    }
                    ("POST", "/api/refresh") => {
                        st.fetch_all();
                        json_resp(200, st.state_json())
                    }
                    ("POST", "/api/hide") => {
                        let _ = st.proxy.send_event(UserEvent::HidePanel);
                        json_resp(200, json!({ "ok": true }))
                    }
                    ("POST", "/api/test-toast") => {
                        let cfg = st.config.lock().unwrap_or_else(|e| e.into_inner()).clone();
                        let snaps = st.snapshots.lock().unwrap_or_else(|e| e.into_inner()).clone();
                        let headline = compute_headline_percent(&snaps);
                        let tip = build_tooltip(&cfg, &snaps);
                        let lines: Vec<&str> = tip.lines().skip(1).collect();
                        let l1 = lines.first().copied().unwrap_or("Monitor de quota ativo na bandeja!");
                        let l2 = lines.get(1).copied();
                        match send_toast(
                            &st.logger,
                            "📊 AI Quota Tray (Teste)",
                            l1,
                            l2,
                            cfg.notify_sound,
                            headline,
                            cfg.quota_display_mode,
                        ) {
                            Ok(_) => json_resp(200, json!({ "ok": true })),
                            Err(e) => json_resp(500, json!({ "ok": false, "error": e })),
                        }
                    }
                    ("POST", "/api/open-startup-dir") => match autostart::open_startup_folder() {
                        Ok(_) => json_resp(200, json!({ "ok": true })),
                        Err(e) => json_resp(500, json!({ "ok": false, "error": e })),
                    },
                    ("POST", "/api/open-url") => {
                        if let Ok(v) = serde_json::from_slice::<Value>(&body) {
                            if let Some(u) = v.get("url").and_then(|x| x.as_str()) {
                                open_external_url(u);
                            }
                        }
                        json_resp(200, json!({ "ok": true }))
                    }
                    ("POST", "/api/open-config-dir") => {
                        let _ = Command::new("explorer.exe").arg(config::data_dir()).spawn();
                        json_resp(200, json!({ "ok": true }))
                    }
                    ("POST", "/api/open-logs-dir") => {
                        let _ = Command::new("explorer.exe").arg(st.logger.log_dir_path()).spawn();
                        json_resp(200, json!({ "ok": true }))
                    }
                    ("POST", "/api/exec-strategy") => {
                        match serde_json::from_slice::<Value>(&body) {
                            Ok(v) => {
                                let strat_res: Result<ExecStrategy, _> = serde_json::from_value(
                                    v.get("strategy").cloned().unwrap_or(Value::Null),
                                );
                                let test_now = v
                                    .get("testNow")
                                    .and_then(|x| x.as_bool())
                                    .unwrap_or(false);
                                match strat_res {
                                    Ok(strategy) => {
                                        let mut next_cfg =
                                            st.config.lock().unwrap_or_else(|e| e.into_inner()).clone();
                                        next_cfg.cli_exec_strategy = strategy;
                                        if let Err(e) = config::save_config(&next_cfg) {
                                            st.logger.error("CONFIG_SAVE_FAILED", &e, None);
                                            return responder.respond(json_resp(
                                                500,
                                                json!({ "ok": false, "error": e }),
                                            ));
                                        }
                                        {
                                            let mut guard =
                                                st.config.lock().unwrap_or_else(|e| e.into_inner());
                                            *guard = next_cfg;
                                        }
                                        st.logger.info(
                                            "EXEC_STRATEGY_CHANGED",
                                            &format!(
                                                "Modo de execução do CLI alterado em runtime para: {}",
                                                strategy.display_name()
                                            ),
                                            Some(json!({
                                                "execStrategy": strategy.as_str(),
                                                "testNow": test_now
                                            })),
                                        );
                                        let _ = st.proxy.send_event(UserEvent::ConfigChanged);
                                        let mut duration_ms: Option<u128> = None;
                                        if test_now {
                                            let t0 = Instant::now();
                                            st.fetch_all();
                                            duration_ms = Some(t0.elapsed().as_millis());
                                        }
                                        let mut state = st.state_json();
                                        if let Some(obj) = state.as_object_mut() {
                                            obj.insert(
                                                "testedStrategy".into(),
                                                json!(strategy.display_name()),
                                            );
                                            if let Some(ms) = duration_ms {
                                                obj.insert("testDurationMs".into(), json!(ms));
                                            }
                                        }
                                        json_resp(200, state)
                                    }
                                    Err(e) => json_resp(
                                        400,
                                        json!({ "ok": false, "error": format!("Estratégia inválida: {}", e) }),
                                    ),
                                }
                            }
                            Err(e) => json_resp(400, json!({ "ok": false, "error": e.to_string() })),
                        }
                    }
                    ("POST", "/api/provider/toggle") => match serde_json::from_slice::<Value>(&body) {
                        Ok(v) => {
                            let pid = v.get("providerId").and_then(|x| x.as_str()).unwrap_or("").trim();
                            let enabled = v.get("enabled").and_then(|x| x.as_bool()).unwrap_or(true);
                            let known = st.registry.providers().iter().any(|p| p.id() == pid);
                            if !known {
                                json_resp(404, json!({ "ok": false, "error": "Provedor não encontrado" }))
                            } else {
                                let mut next_cfg =
                                    st.config.lock().unwrap_or_else(|e| e.into_inner()).clone();
                                let entry = next_cfg
                                    .providers
                                    .entry(pid.to_string())
                                    .or_insert_with(|| ProviderConfig::with_enabled(enabled));
                                entry.enabled = enabled;
                                if let Err(e) = config::save_config(&next_cfg) {
                                    st.logger.error("CONFIG_SAVE_FAILED", &e, None);
                                    return responder.respond(json_resp(
                                        500,
                                        json!({ "ok": false, "error": e }),
                                    ));
                                }
                                {
                                    let mut guard =
                                        st.config.lock().unwrap_or_else(|e| e.into_inner());
                                    *guard = next_cfg;
                                }
                                st.logger.info(
                                    "PROVIDER_TOGGLED",
                                    &format!(
                                        "Conector \"{}\" {}.",
                                        pid,
                                        if enabled { "ativado" } else { "desativado" }
                                    ),
                                    Some(json!({ "provider": pid, "enabled": enabled })),
                                );
                                let _ = st.proxy.send_event(UserEvent::ConfigChanged);
                                st.fetch_all();
                                json_resp(200, st.state_json())
                            }
                        }
                        Err(e) => json_resp(400, json!({ "ok": false, "error": e.to_string() })),
                    },
                    ("POST", "/api/display-mode") => match serde_json::from_slice::<Value>(&body) {
                        Ok(v) => {
                            let mode_res: Result<QuotaDisplayMode, _> = serde_json::from_value(
                                v.get("mode").cloned().unwrap_or(Value::Null),
                            );
                            match mode_res {
                                Ok(mode) => {
                                    let mut next_cfg =
                                        st.config.lock().unwrap_or_else(|e| e.into_inner()).clone();
                                    next_cfg.quota_display_mode = mode;
                                    if let Err(e) = config::save_config(&next_cfg) {
                                        st.logger.error("CONFIG_SAVE_FAILED", &e, None);
                                        return responder.respond(json_resp(
                                            500,
                                            json!({ "ok": false, "error": e }),
                                        ));
                                    }
                                    {
                                        let mut guard =
                                            st.config.lock().unwrap_or_else(|e| e.into_inner());
                                        *guard = next_cfg;
                                    }
                                    st.logger.info(
                                        "DISPLAY_MODE_CHANGED",
                                        &format!(
                                            "Modo de exibição da quota alterado para: {}",
                                            mode.display_name()
                                        ),
                                        Some(json!({ "quotaDisplayMode": mode.as_str() })),
                                    );
                                    let _ = st.proxy.send_event(UserEvent::ConfigChanged);
                                    json_resp(200, st.state_json())
                                }
                                Err(e) => json_resp(
                                    400,
                                    json!({ "ok": false, "error": format!("Modo de exibição inválido: {}", e) }),
                                ),
                            }
                        }
                        Err(e) => json_resp(400, json!({ "ok": false, "error": e.to_string() })),
                    },
                    ("POST", "/api/config") => match serde_json::from_slice::<AppConfig>(&body) {
                        Ok(next_cfg) => {
                            if let Err(e) = config::save_config(&next_cfg) {
                                st.logger.error("CONFIG_SAVE_FAILED", &e, None);
                                return responder.respond(json_resp(500, json!({ "ok": false, "error": e })));
                            }
                            st.logger.info(
                                "CONFIG_SAVED",
                                "Configurações atualizadas pelo usuário.",
                                Some(json!({
                                    "pollIntervalMinutes": next_cfg.poll_interval_minutes,
                                    "quotaDisplayMode": next_cfg.quota_display_mode.as_str(),
                                    "notificationsEnabled": next_cfg.notifications_enabled,
                                    "periodicNotifyMinutes": next_cfg.periodic_notify_minutes,
                                    "cliExecStrategy": next_cfg.cli_exec_strategy.as_str()
                                })),
                            );
                            {
                                let mut guard = st.config.lock().unwrap_or_else(|e| e.into_inner());
                                *guard = next_cfg;
                            }
                            let _ = st.proxy.send_event(UserEvent::ConfigChanged);
                            st.trigger_poll_now();
                            json_resp(200, st.state_json())
                        }
                        Err(e) => {
                            st.logger.error("CONFIG_PARSE_FAILED", &e.to_string(), None);
                            json_resp(400, json!({ "ok": false, "error": e.to_string() }))
                        }
                    },
                    _ => json_resp(404, json!({ "ok": false, "error": "Rota não encontrada" })),
                };
                responder.respond(resp);
            });
        })
        .with_url("http://aiquota.localhost/")
        .with_background_color((12, 14, 24, 255))
        .with_devtools(cfg!(debug_assertions))
        .build(&window)
        .expect("Falha ao inicializar WebView2");

    logger.info(
        "WEBVIEW_READY",
        "Janela principal e WebView2 inicializados.",
        Some(json!({ "webviewDataDir": webview_dir.to_string_lossy() })),
    );

    // Encaminha eventos da Tray e do Menu diretamente pro EventLoop
    let proxy_menu = proxy.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |ev: MenuEvent| {
        let _ = proxy_menu.send_event(UserEvent::MenuAction(ev.id.0));
    })));

    let proxy_tray = proxy.clone();
    TrayIconEvent::set_event_handler(Some(move |ev: TrayIconEvent| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = ev
        {
            let _ = proxy_tray.send_event(UserEvent::ShowPanel);
        }
    }));

    // Thread leve de polling em background
    let bg_shared = Arc::clone(&shared);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        loop {
            bg_shared.fetch_all();
            let mins = bg_shared
                .config
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .poll_interval_minutes
                .max(1);
            let (lock, cvar) = &bg_shared.wake_signal;
            let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            let _ = cvar.wait_timeout(guard, Duration::from_secs(mins as u64 * 60));
        }
    });

    let update_shared = Arc::clone(&shared);
    std::thread::spawn(move || loop {
        update_shared.check_updates(false);
        std::thread::sleep(Duration::from_secs(60));
    });

    let mut tray: Option<TrayIcon> = None;

    event_loop.run(move |event, _target, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::NewEvents(StartCause::Init) => {
                if tray.is_none() {
                    let init_icon =
                        TrayIconImage::from_rgba(init_rgba.clone(), iw, ih).expect("Falha ao criar ícone");
                    let cfg_now = shared.config.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    let init_menu = build_tray_menu(&cfg_now, &[]);
                    match TrayIconBuilder::new()
                        .with_tooltip("AI Quota Tray - Consultando...")
                        .with_icon(init_icon)
                        .with_menu(Box::new(init_menu))
                        .build()
                    {
                        Ok(built) => {
                            shared.logger.info("TRAY_READY", "Ícone criado na bandeja do Windows.", None);
                            tray = Some(built);
                        }
                        Err(e) => {
                            shared.logger.error(
                                "TRAY_INIT_FAILED",
                                &format!("Falha ao registrar ícone na tray: {}", e),
                                None,
                            );
                        }
                    }
                }
            }
            Event::UserEvent(UserEvent::QuotaUpdated) => {
                if let Some(ref t) = tray {
                    update_tray_visuals(t, &shared);
                }
                let _ = webview.evaluate_script(
                    "if(window.__refreshFromNative) window.__refreshFromNative();",
                );
            }
            Event::UserEvent(UserEvent::UpdateChanged) => {
                let _ = webview.evaluate_script("window.refreshUpdater?.();");
            }
            Event::UserEvent(UserEvent::RestartForUpdate) => *control_flow = ControlFlow::Exit,
            Event::UserEvent(UserEvent::ConfigChanged) => {
                if let Some(ref t) = tray {
                    update_tray_visuals(t, &shared);
                }
            }
            Event::UserEvent(UserEvent::ShowPanel) => {
                window.set_minimized(false);
                window.set_visible(true);
                window.set_focus();
                let _ = webview.evaluate_script(
                    "if(window.__refreshFromNative) window.__refreshFromNative();",
                );
                shared.logger.info("WINDOW_SHOWN", "Painel exibido pelo usuário.", None);
            }
            Event::UserEvent(UserEvent::HidePanel) => {
                window.set_visible(false);
                shared.logger.info("WINDOW_HIDDEN", "Painel minimizado para a bandeja.", None);
            }
            Event::UserEvent(UserEvent::MenuAction(id)) => match id.as_str() {
                ID_OPEN_PANEL => {
                    window.set_minimized(false);
                    window.set_visible(true);
                    window.set_focus();
                    let _ = webview.evaluate_script(
                        "if(window.__refreshFromNative) window.__refreshFromNative();",
                    );
                }
                ID_OPEN_CHARTS => {
                    window.set_minimized(false);
                    window.set_visible(true);
                    window.set_focus();
                    let _ = webview.evaluate_script(
                        "if(window.__openTab) window.__openTab('charts'); else if(window.__refreshFromNative) window.__refreshFromNative();",
                    );
                }
                ID_REFRESH_NOW => {
                    shared.logger.info("MANUAL_REFRESH", "Atualização solicitada pelo menu da tray.", None);
                    shared.trigger_poll_now();
                }
                ID_TOGGLE_NOTIF => {
                    let mut cfg = shared.config.lock().unwrap_or_else(|e| e.into_inner());
                    cfg.notifications_enabled = !cfg.notifications_enabled;
                    let enabled = cfg.notifications_enabled;
                    let _ = config::save_config(&cfg);
                    drop(cfg);
                    shared.logger.info(
                        "TOGGLE_NOTIF",
                        &format!("Notificações {}.", if enabled { "ativadas" } else { "desativadas" }),
                        None,
                    );
                    if let Some(ref t) = tray {
                        update_tray_visuals(t, &shared);
                    }
                    let _ = webview.evaluate_script(
                        "if(window.__refreshFromNative) window.__refreshFromNative();",
                    );
                }
                ID_TEST_TOAST => {
                    let cfg = shared.config.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    let snaps = shared.snapshots.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    let headline = compute_headline_percent(&snaps);
                    let tip = build_tooltip(&cfg, &snaps);
                    let lines: Vec<&str> = tip.lines().skip(1).collect();
                    let l1 = lines.first().copied().unwrap_or("Monitor de quota ativo!");
                    let l2 = lines.get(1).copied();
                    let _ = send_toast(
                        &shared.logger,
                        "📊 AI Quota Tray",
                        l1,
                        l2,
                        cfg.notify_sound,
                        headline,
                        cfg.quota_display_mode,
                    );
                }
                ID_TOGGLE_AUTOSTART => {
                    if let Err(e) = autostart::open_startup_folder() {
                        shared.logger.error("OPEN_STARTUP_FAILED", &e, None);
                    }
                }
                ID_OPEN_LOGS => {
                    let _ = Command::new("explorer.exe")
                        .arg(shared.logger.log_dir_path())
                        .spawn();
                }
                ID_QUIT => {
                    shared.logger.info("APP_EXIT", "AI Quota Tray encerrado pelo usuário.", None);
                    tray = None;
                    *control_flow = ControlFlow::Exit;
                }
                other => {
                    if let Some(pid) = other.strip_prefix(ID_OPEN_WEB_PREFIX) {
                        if let Some(url) = shared
                            .registry
                            .providers()
                            .iter()
                            .find(|p| p.id() == pid)
                            .and_then(|p| p.settings_url())
                        {
                            open_external_url(url);
                        }
                    }
                }
            },
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                // Oculta a janela instantaneamente sem destruir o WebView2 (zero travamento!)
                window.set_visible(false);
                shared.logger.info("WINDOW_MINIMIZED_TO_TRAY", "Janela oculta para a bandeja (clique no X).", None);
            }
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::{QuotaBucket, QuotaGroup};

    fn sample_snapshots() -> Vec<ProviderSnapshot> {
        vec![ProviderSnapshot {
            provider_id: "codex".into(),
            provider_name: "OpenAI Codex (ChatGPT)".into(),
            provider_description: String::new(),
            settings_url: None,
            enabled: true,
            ok: true,
            error: None,
            fetched_at_iso: "2026-12-28T15:00:00Z".into(),
            fetched_at_local: "12:00:00".into(),
            groups: vec![QuotaGroup {
                name: "Codex".into(),
                description: None,
                account_id: None,
                buckets: vec![
                    QuotaBucket {
                        id: "codex-5h".into(),
                        name: "Limite 5 horas".into(),
                        window: "5h".into(),
                        remaining_fraction: 0.37,
                        remaining_percent: 37,
                        used_percent: 63,
                        reset_time_iso: None,
                        reset_human: "em 2h".into(),
                        observed_at_iso: None,
                        description: None,
                    },
                    QuotaBucket {
                        id: "codex-weekly".into(),
                        name: "Limite Semanal".into(),
                        window: "weekly".into(),
                        remaining_fraction: 0.82,
                        remaining_percent: 82,
                        used_percent: 18,
                        reset_time_iso: None,
                        reset_human: "em 3d".into(),
                        observed_at_iso: None,
                        description: None,
                    },
                ],
            }],
        }]
    }

    #[test]
    fn tooltip_respects_display_mode() {
        let snaps = sample_snapshots();

        let mut cfg = AppConfig::default();
        cfg.quota_display_mode = QuotaDisplayMode::Remaining;
        let tip_rem = build_tooltip(&cfg, &snaps);
        assert!(tip_rem.starts_with("AI Quota Tray (12:00)\n"));
        assert!(tip_rem.contains("Codex: 5h 37% | Sem 82%"));

        cfg.quota_display_mode = QuotaDisplayMode::Used;
        let tip_used = build_tooltip(&cfg, &snaps);
        assert!(tip_used.starts_with("AI Quota Tray - Em uso (12:00)\n"));
        assert!(tip_used.contains("Codex: 5h 63% | Sem 18%"));
    }
}
