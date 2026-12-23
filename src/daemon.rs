use crate::auth::AuthProvider;
use crate::cloud_filter::{is_cloud_filter_registered, register_cloud_filter, CloudFilterProvider};
use crate::config::AppConfig;
use crate::error::{LapiError, Result};
use crate::graph::GraphClient;
use crate::onedrive_detect::is_running_on_battery;
use crate::sync::{SyncEngine, SyncProgress};
use crate::watcher::FolderWatcher;
use chrono::Utc;
use reqwest::Client;
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc, watch};
use tracing::{error, info, warn};

#[derive(Debug, Clone)]
pub enum DaemonCommand {
    SyncNow,
    Pause,
    Resume,
    ReloadConfig,
    Shutdown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum DaemonStatus {
    Idle,
    Syncing,
    Paused,
    /// Cuenta que tiene que iniciar sesión.
    NeedsLogin(String),
    Error(String),
}

impl DaemonStatus {
    pub fn label(&self) -> String {
        match self {
            DaemonStatus::Idle => "Sincronizado".to_string(),
            DaemonStatus::Syncing => "Sincronizando...".to_string(),
            DaemonStatus::Paused => "En pausa".to_string(),
            DaemonStatus::NeedsLogin(_) => "Falta iniciar sesión".to_string(),
            DaemonStatus::Error(e) => format!("Error: {e}"),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ActivityEvent {
    pub timestamp: i64,
    pub level: String,
    pub account: String,
    pub message: String,
}

/// Bus compartido de eventos recientes y broadcast en vivo hacia la interfaz.
#[derive(Clone)]
pub struct ActivityHub {
    tx: broadcast::Sender<ActivityEvent>,
    recent: Arc<Mutex<VecDeque<ActivityEvent>>>,
}

impl ActivityHub {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(128);
        Self {
            tx,
            recent: Arc::new(Mutex::new(VecDeque::with_capacity(120))),
        }
    }

    pub fn push(&self, level: &str, account: &str, message: impl Into<String>) {
        let msg = message.into();
        let ev = ActivityEvent {
            timestamp: Utc::now().timestamp(),
            level: level.to_string(),
            account: account.to_string(),
            message: msg.clone(),
        };
        if let Ok(mut q) = self.recent.lock() {
            // Evitar spam de eventos consecutivos idénticos
            if let Some(last) = q.back() {
                if last.account == account && last.message == msg && last.level == level {
                    return;
                }
            }
            if q.len() >= 120 {
                q.pop_front();
            }
            q.push_back(ev.clone());
        }
        let _ = self.tx.send(ev);
    }

    pub fn snapshot(&self) -> Vec<ActivityEvent> {
        self.recent
            .lock()
            .map(|q| q.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ActivityEvent> {
        self.tx.subscribe()
    }
}

fn build_engines_and_watchers(
    config: &AppConfig,
    db_path: &PathBuf,
    http: &Client,
    fs_tx: &mpsc::Sender<String>,
    progress_tx: &watch::Sender<SyncProgress>,
    activity: &ActivityHub,
) -> (
    HashMap<String, SyncEngine>,
    Vec<FolderWatcher>,
    Vec<CloudFilterProvider>,
) {
    let mut engines = HashMap::new();
    let mut watchers = Vec::new();
    let mut cf_providers = Vec::new();
    let rt_handle = tokio::runtime::Handle::current();

    for acc in config.enabled_accounts() {
        let auth = Arc::new(AuthProvider::new(acc.clone(), http.clone()));
        let graph = GraphClient::new(http.clone(), auth);

        if config.sync.cloud_filter_enabled {
            if !is_cloud_filter_registered(&acc.name) {
                if let Err(e) = register_cloud_filter(&acc.name, &acc.local_dir) {
                    warn!("[{}] No se pudo registrar Cloud Filter: {e}", acc.name);
                    activity.push("warn", &acc.name, e.to_string());
                }
            }
            if is_cloud_filter_registered(&acc.name) {
                match CloudFilterProvider::connect(
                    acc.name.clone(),
                    &acc.local_dir,
                    graph.clone(),
                    rt_handle.clone(),
                    db_path.clone(),
                ) {
                    Ok(prov) => {
                        cf_providers.push(prov);
                        activity.push(
                            "ok",
                            &acc.name,
                            "Cloud Filter (íconos y Files On-Demand) conectado en Explorador de Windows",
                        );
                    }
                    Err(e) => {
                        warn!("[{}] Error conectando Cloud Filter: {e}", acc.name);
                        activity.push("warn", &acc.name, e.to_string());
                    }
                }
            }
        }

        let engine = SyncEngine::new(config.clone(), acc.clone(), graph, db_path.clone())
            .with_progress(progress_tx.clone());
        engines.insert(acc.name.clone(), engine);

        match FolderWatcher::start(
            acc.name.clone(),
            acc.local_dir.clone(),
            config.general.debounce_ms,
            fs_tx.clone(),
        ) {
            Ok(w) => {
                info!(
                    "[{}] Vigilando carpeta local: {}",
                    acc.name,
                    acc.local_dir.display()
                );
                activity.push(
                    "info",
                    &acc.name,
                    format!("Vigilando carpeta local {}", acc.local_dir.display()),
                );
                watchers.push(w);
            }
            Err(e) => {
                error!("[{}] No se pudo iniciar watcher: {e}", acc.name);
                activity.push("error", &acc.name, format!("Error iniciando watcher: {e}"));
            }
        }
    }

    (engines, watchers, cf_providers)
}

pub async fn run_daemon(
    mut config: AppConfig,
    config_path: PathBuf,
    db_path: PathBuf,
    mut cmd_rx: mpsc::Receiver<DaemonCommand>,
    status_tx: watch::Sender<DaemonStatus>,
    progress_tx: watch::Sender<SyncProgress>,
    activity: ActivityHub,
) -> Result<()> {
    let http = Client::builder()
        .user_agent("LapiDrive/0.1.0")
        .timeout(Duration::from_secs(120))
        .build()?;

    let (fs_tx, mut fs_rx) = mpsc::channel::<String>(64);
    let (mut engines, mut watchers, mut cf_providers) =
        build_engines_and_watchers(&config, &db_path, &http, &fs_tx, &progress_tx, &activity);

    if engines.is_empty() {
        warn!("No hay cuentas habilitadas en config.toml.");
        activity.push("warn", "sistema", "No hay cuentas habilitadas en config.toml");
    }

    let mut paused = false;
    let mut last_sync_finished: HashMap<String, Instant> = HashMap::new();
    let poll_interval = Duration::from_secs(config.general.poll_interval_secs.max(10));
    let mut poll_ticker = tokio::time::interval(poll_interval);
    poll_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        tokio::select! {
            _ = poll_ticker.tick() => {
                if paused {
                    continue;
                }
                if config.general.pause_on_battery && is_running_on_battery() {
                    let _ = status_tx.send(DaemonStatus::Paused);
                    continue;
                }
                sync_all(&engines, &status_tx, &progress_tx, &activity, &mut last_sync_finished).await;
            }

            Some(acc_name) = fs_rx.recv() => {
                if paused || (config.general.pause_on_battery && is_running_on_battery()) {
                    continue;
                }
                if let Some(last) = last_sync_finished.get(&acc_name) {
                    if last.elapsed() < Duration::from_secs(3) {
                        continue;
                    }
                }
                // Sin sesión no hay nada que sincronizar hasta que el usuario la inicie.
                if matches!(&*status_tx.borrow(), DaemonStatus::NeedsLogin(a) if *a == acc_name) {
                    continue;
                }
                if let Some(engine) = engines.get(&acc_name) {
                    let _ = status_tx.send(DaemonStatus::Syncing);
                    activity.push("info", &acc_name, "Cambio local detectado; sincronizando...");
                    match engine.sync_once(false).await {
                        Ok(sum) => {
                            last_sync_finished.insert(acc_name.clone(), Instant::now());
                            activity.push(
                                "ok",
                                &acc_name,
                                format!(
                                    "Sincronizado: ↑{} ↓{} ✕L:{} ✕R:{} ⚠{}",
                                    sum.uploaded, sum.downloaded, sum.deleted_local, sum.deleted_remote, sum.conflicts
                                ),
                            );
                            let _ = status_tx.send(DaemonStatus::Idle);
                        }
                        Err(LapiError::LoginRequired(account)) => {
                            let _ = progress_tx.send(SyncProgress::default());
                            let _ = status_tx.send(DaemonStatus::NeedsLogin(account));
                        }
                        Err(e) => {
                            error!("[{acc_name}] Error en sincronización por cambio local: {e}");
                            activity.push("error", &acc_name, e.to_string());
                            let _ = progress_tx.send(SyncProgress::default());
                            let _ = status_tx.send(DaemonStatus::Error(e.to_string()));
                        }
                    }
                }
            }

            Some(cmd) = cmd_rx.recv() => {
                match cmd {
                    DaemonCommand::SyncNow => {
                        info!("Sincronización manual solicitada.");
                        activity.push("info", "sistema", "Sincronización manual solicitada");
                        sync_all(&engines, &status_tx, &progress_tx, &activity, &mut last_sync_finished).await;
                    }
                    DaemonCommand::Pause => {
                        paused = true;
                        info!("Sincronización pausada.");
                        activity.push("warn", "sistema", "Sincronización en pausa");
                        let _ = status_tx.send(DaemonStatus::Paused);
                    }
                    DaemonCommand::Resume => {
                        paused = false;
                        info!("Sincronización reanudada.");
                        activity.push("info", "sistema", "Sincronización reanudada");
                        sync_all(&engines, &status_tx, &progress_tx, &activity, &mut last_sync_finished).await;
                    }
                    DaemonCommand::ReloadConfig => {
                        if let Ok(new_cfg) = AppConfig::load(&config_path) {
                            config = new_cfg;
                            drop(watchers);
                            drop(cf_providers);
                            let rebuilt = build_engines_and_watchers(
                                &config,
                                &db_path,
                                &http,
                                &fs_tx,
                                &progress_tx,
                                &activity,
                            );
                            engines = rebuilt.0;
                            watchers = rebuilt.1;
                            cf_providers = rebuilt.2;
                            poll_ticker = tokio::time::interval(Duration::from_secs(
                                config.general.poll_interval_secs.max(10),
                            ));
                            poll_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                            activity.push("info", "sistema", "Configuración recargada en caliente");
                            if !paused {
                                sync_all(&engines, &status_tx, &progress_tx, &activity, &mut last_sync_finished).await;
                            }
                        }
                    }
                    DaemonCommand::Shutdown => {
                        info!("Deteniendo daemon de LapiDrive...");
                        break;
                    }
                }
            }

            _ = tokio::signal::ctrl_c() => {
                info!("Señal Ctrl+C recibida; cerrando LapiDrive...");
                break;
            }
        }
    }

    drop(watchers);
    drop(cf_providers);
    Ok(())
}

async fn sync_all(
    engines: &HashMap<String, SyncEngine>,
    status_tx: &watch::Sender<DaemonStatus>,
    progress_tx: &watch::Sender<SyncProgress>,
    activity: &ActivityHub,
    last_sync_finished: &mut HashMap<String, Instant>,
) {
    let _ = status_tx.send(DaemonStatus::Syncing);
    let mut last_err: Option<String> = None;
    let mut needs_login: Option<String> = None;

    for (name, engine) in engines {
        match engine.sync_once(false).await {
            Ok(sum) => {
                last_sync_finished.insert(name.clone(), Instant::now());
                let changed = sum.uploaded
                    + sum.downloaded
                    + sum.deleted_local
                    + sum.deleted_remote
                    + sum.dirs_created
                    + sum.conflicts;
                if changed > 0 {
                    activity.push(
                        "ok",
                        name,
                        format!(
                            "Sincronizado: ↑{} ↓{} ✕L:{} ✕R:{} ⚠{}",
                            sum.uploaded,
                            sum.downloaded,
                            sum.deleted_local,
                            sum.deleted_remote,
                            sum.conflicts
                        ),
                    );
                }
                // Si no hubo cambios, no ensuciar el feed de actividad con mensajes repetitivos
            }
            Err(LapiError::LoginRequired(account)) => {
                info!("[{name}] Falta iniciar sesión.");
                activity.push("info", name, "Iniciá sesión para empezar a sincronizar");
                needs_login = Some(account);
            }
            Err(e) => {
                error!("[{name}] Error sincronizando: {e}");
                activity.push("error", name, e.to_string());
                last_err = Some(e.to_string());
            }
        }
    }

    let _ = progress_tx.send(SyncProgress {
        active: false,
        phase: if last_err.is_some() {
            "No se pudo sincronizar todo".into()
        } else if needs_login.is_some() {
            "Falta iniciar sesión".into()
        } else {
            "Todo al día".into()
        },
        ..Default::default()
    });

    let _ = status_tx.send(final_status(last_err, needs_login));
}

fn final_status(last_err: Option<String>, needs_login: Option<String>) -> DaemonStatus {
    match (last_err, needs_login) {
        (Some(err), _) => DaemonStatus::Error(err),
        (None, Some(account)) => DaemonStatus::NeedsLogin(account),
        (None, None) => DaemonStatus::Idle,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_session_is_not_an_error() {
        assert_eq!(final_status(None, Some("personal".into())), DaemonStatus::NeedsLogin("personal".into()));
        assert_eq!(final_status(Some("red".into()), Some("personal".into())), DaemonStatus::Error("red".into()));
        assert_eq!(final_status(None, None), DaemonStatus::Idle);
        assert_eq!(DaemonStatus::NeedsLogin("personal".into()).label(), "Falta iniciar sesión");
    }

    #[test]
    fn needs_login_reaches_the_ui_with_its_account() {
        let json = serde_json::to_value(DaemonStatus::NeedsLogin("personal".into())).unwrap();
        assert_eq!(json, serde_json::json!({ "kind": "needs_login", "detail": "personal" }));
    }
}
