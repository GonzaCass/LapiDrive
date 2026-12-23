use crate::auth::token_store::TokenStore;
use crate::auth::AuthProvider;
use crate::cloud_filter::{
    is_cloud_filter_registered, register_cloud_filter, unregister_cloud_filter,
};
use crate::config::AppConfig;
use crate::daemon::{ActivityEvent, ActivityHub, DaemonCommand, DaemonStatus};
use crate::error::{LapiError, Result};
use crate::filter::{normalize_rel_path, FilterEngine};
use crate::graph::GraphClient;
use crate::icon::retro_svg;
use crate::onedrive_detect::{
    detect_official_onedrive, disable_official_onedrive, enable_official_onedrive,
    is_explorer_context_menu_enabled, is_lapidrive_autostart_enabled, is_running_on_battery,
    set_explorer_context_menu, set_lapidrive_autostart, to_lapidrive_account,
    OfficialOneDriveInfo,
};
use crate::state::{ConflictRecord, StateDb, SyncItem};
use crate::sync::scanner::is_windows_cloud_placeholder;
use crate::sync::SyncProgress;
use crate::updater::{check_for_updates, download_and_apply_update, UpdateInfo};
use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Json};
use axum::routing::{get, post};
use axum::Router;
use futures_util::stream::Stream;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot, watch};
use tokio_stream::wrappers::{BroadcastStream, WatchStream};
use tokio_stream::StreamExt;
use tracing::{error, info};

pub const DEFAULT_UI_PORT: u16 = 53683;

// Interfaz React + Tailwind ya compilada. El código fuente está en web/ (npm run build).
const INDEX_HTML: &str = include_str!("dist/index.html");
const STYLES_CSS: &str = include_str!("dist/app.css");
const APP_JS: &str = include_str!("dist/app.js");

#[derive(Clone)]
pub struct UiState {
    pub config_path: PathBuf,
    pub db_path: PathBuf,
    pub cmd_tx: mpsc::Sender<DaemonCommand>,
    pub status_rx: watch::Receiver<DaemonStatus>,
    pub progress_rx: watch::Receiver<SyncProgress>,
    pub activity: ActivityHub,
    pub on_show_window: Option<Arc<dyn Fn() + Send + Sync>>,
    pub od_cache: Arc<RwLock<Option<(Instant, OfficialOneDriveInfo)>>>,
    pub update_cache: Arc<RwLock<UpdateInfo>>,
}

impl UiState {
    pub fn new(
        config_path: PathBuf,
        db_path: PathBuf,
        cmd_tx: mpsc::Sender<DaemonCommand>,
        status_rx: watch::Receiver<DaemonStatus>,
        progress_rx: watch::Receiver<SyncProgress>,
        activity: ActivityHub,
        on_show_window: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Self {
        Self {
            config_path,
            db_path,
            cmd_tx,
            status_rx,
            progress_rx,
            activity,
            on_show_window,
            od_cache: Arc::new(RwLock::new(None)),
            update_cache: Arc::new(RwLock::new(UpdateInfo::unchecked())),
        }
    }

    fn invalidate_od_cache(&self) {
        if let Ok(mut guard) = self.od_cache.write() {
            *guard = None;
        }
    }

    async fn get_official_onedrive_cached(&self) -> OfficialOneDriveInfo {
        if let Ok(guard) = self.od_cache.read() {
            if let Some((ts, ref info)) = *guard {
                if ts.elapsed() < Duration::from_secs(20) {
                    return info.clone();
                }
            }
        }
        let fresh = tokio::task::spawn_blocking(detect_official_onedrive)
            .await
            .unwrap_or_else(|_| OfficialOneDriveInfo {
                installed: false,
                exe_path: None,
                running: false,
                autostart_enabled: false,
                accounts: Vec::new(),
            });
        if let Ok(mut guard) = self.od_cache.write() {
            *guard = Some((Instant::now(), fresh.clone()));
        }
        fresh
    }
}

#[derive(Serialize)]
struct AccountRuntimeInfo {
    name: String,
    enabled: bool,
    tenant: String,
    client_id_configured: bool,
    local_dir: String,
    local_dir_exists: bool,
    authenticated: bool,
    indexed_items: usize,
    on_prem_items: usize,
    on_cloud_items: usize,
    last_sync_at: Option<i64>,
    selective_folders: Vec<String>,
}

#[derive(Serialize)]
struct StatePayload {
    status: DaemonStatus,
    status_label: String,
    progress: SyncProgress,
    config_path: String,
    db_path: String,
    config: AppConfig,
    accounts_runtime: Vec<AccountRuntimeInfo>,
    official_onedrive: OfficialOneDriveInfo,
    lapidrive_autostart: bool,
    context_menu_enabled: bool,
    cloud_filter_active: bool,
    on_battery: bool,
    conflicts: Vec<ConflictRecord>,
    recent_activity: Vec<ActivityEvent>,
}

#[derive(Deserialize)]
struct OpenFolderReq {
    account: Option<String>,
}

#[derive(Deserialize)]
struct RawTomlReq {
    toml: String,
}

#[derive(Deserialize)]
struct FilterTestReq {
    account: Option<String>,
    path: String,
    is_dir: bool,
    size_mb: Option<f64>,
}

#[derive(Serialize)]
struct FilterTestRes {
    allowed: bool,
    reason: String,
}

#[derive(Deserialize)]
struct AuthLoginReq {
    account: String,
    client_id: Option<String>,
}

#[derive(Deserialize)]
struct AuthLogoutReq {
    account: String,
}

#[derive(Deserialize)]
struct AccountQuery {
    account: Option<String>,
    path: Option<String>,
}

#[derive(Serialize)]
struct QuotaRes {
    drive_type: String,
    used: u64,
    total: u64,
    remaining: u64,
}

#[derive(Serialize)]
struct RemoteEntryDto {
    name: String,
    path: String,
    is_dir: bool,
    size: u64,
}

#[derive(Deserialize)]
struct ResolveConflictReq {
    id: i64,
    action: String,
}

#[derive(Deserialize)]
struct OpenConflictReq {
    id: i64,
}

#[derive(Deserialize)]
struct AutostartReq {
    enabled: bool,
}

#[derive(Deserialize)]
struct ExplorerQuery {
    account: Option<String>,
    source: Option<String>,
    path: Option<String>,
}

#[derive(Serialize)]
struct ExplorerEntryDto {
    name: String,
    path: String,
    is_dir: bool,
    size: u64,
    excluded: bool,
    explicitly_excluded: bool,
    local_exists: bool,
    /// `"on_prem"` | `"on_cloud"` | `"local_only"`
    location: String,
    remote_id: Option<String>,
}

#[derive(Deserialize)]
struct ExplorerItemReq {
    account: Option<String>,
    path: String,
}

#[derive(Deserialize)]
struct SearchQuery {
    account: Option<String>,
    q: String,
}

#[derive(Deserialize)]
struct ShareReq {
    account: Option<String>,
    path: String,
    edit: Option<bool>,
}

#[derive(Deserialize)]
struct RestoreVersionReq {
    account: Option<String>,
    path: String,
    version_id: String,
}

#[derive(Deserialize)]
struct ToggleExcludeReq {
    account: Option<String>,
    path: String,
    is_dir: bool,
    exclude: bool,
}

#[derive(Deserialize)]
struct ExplorerOpenReq {
    account: Option<String>,
    path: String,
}

#[derive(Serialize)]
struct ApiMsg {
    ok: bool,
    message: String,
}

pub async fn serve_ui(
    state: UiState,
    port: u16,
    ready_tx: Option<oneshot::Sender<()>>,
) -> Result<()> {
    let shared = Arc::new(state);
    // Precalentar la detección de OneDrive oficial en segundo plano sin bloquear el arranque
    let warmup = shared.clone();
    tokio::spawn(async move {
        let _ = warmup.get_official_onedrive_cached().await;
    });

    // Verificación automática periódica de actualizaciones (GitHub Releases)
    let upd_state = shared.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(6)).await;
        loop {
            let auto_enabled = AppConfig::load(&upd_state.config_path)
                .map(|c| c.general.auto_check_updates)
                .unwrap_or(true);
            if auto_enabled {
                let info = check_for_updates().await;
                if info.update_available {
                    if let Some(ref ver) = info.latest_version {
                        upd_state.activity.push(
                            "info",
                            "sistema",
                            format!("Nueva versión disponible de LapiDrive: v{ver}"),
                        );
                    }
                }
                if let Ok(mut guard) = upd_state.update_cache.write() {
                    *guard = info;
                }
            }
            tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
        }
    });

    let app = Router::new()
        .route("/", get(get_index))
        .route("/app.css", get(get_styles))
        .route("/app.js", get(get_app_js))
        .route("/favicon.svg", get(get_favicon))
        .route("/api/state", get(get_state))
        .route("/api/events", get(sse_events))
        .route("/api/action/sync", post(post_sync))
        .route("/api/action/pause", post(post_pause))
        .route("/api/action/resume", post(post_resume))
        .route("/api/action/reload", post(post_reload))
        .route("/api/action/open-folder", post(post_open_folder))
        .route("/api/window/show", post(post_window_show))
        .route("/api/auth/login", post(post_auth_login))
        .route("/api/auth/logout", post(post_auth_logout))
        .route("/api/onedrive/import", post(post_onedrive_import))
        .route("/api/onedrive/disable", post(post_onedrive_disable))
        .route("/api/onedrive/enable", post(post_onedrive_enable))
        .route("/api/onedrive/quota", get(get_onedrive_quota))
        .route("/api/onedrive/remote-folders", get(get_remote_folders))
        .route("/api/explorer/list", get(get_explorer_list))
        .route("/api/explorer/toggle-exclude", post(post_explorer_toggle_exclude))
        .route("/api/explorer/open", post(post_explorer_open))
        .route("/api/explorer/download", post(post_explorer_download))
        .route("/api/explorer/free-space", post(post_explorer_free_space))
        .route("/api/explorer/download-folder", post(post_explorer_download_folder))
        .route("/api/explorer/free-folder", post(post_explorer_free_folder))
        .route("/api/explorer/share", post(post_explorer_share))
        .route("/api/explorer/versions", get(get_explorer_versions))
        .route("/api/explorer/restore-version", post(post_explorer_restore_version))
        .route("/api/search", get(get_global_search))
        .route("/api/system/autostart", post(post_system_autostart))
        .route("/api/system/context-menu", post(post_system_context_menu))
        .route("/api/system/cloud-filter", post(post_system_cloud_filter))
        .route("/api/update/status", get(get_update_status))
        .route("/api/update/check", post(post_update_check))
        .route("/api/update/install", post(post_update_install))
        .route("/api/sync/recent-files", get(get_recent_files))
        .route("/api/conflicts/resolve", post(post_resolve_conflict))
        .route("/api/conflicts/open", post(post_open_conflict))
        .route("/api/config", post(post_config))
        .route("/api/config/raw", get(get_config_raw).post(post_config_raw))
        .route("/api/filter/test", post(post_filter_test))
        .with_state(shared);

    let addr = format!("127.0.0.1:{port}");
    let listener = TcpListener::bind(&addr)
        .await
        .map_err(|e| LapiError::Sync(format!("No se pudo abrir la interfaz en {addr}: {e}")))?;

    if let Some(tx) = ready_tx {
        let _ = tx.send(());
    }

    info!("Interfaz local de LapiDrive disponible en http://{addr}");
    axum::serve(listener, app)
        .await
        .map_err(|e| LapiError::Sync(format!("Error en servidor UI: {e}")))?;
    Ok(())
}

pub fn open_ui_window(port: u16) {
    let url = format!("http://127.0.0.1:{port}");
    let _ = open::that(url);
}

async fn get_index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

async fn get_styles() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], STYLES_CSS)
}

async fn get_app_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "application/javascript; charset=utf-8")],
        APP_JS,
    )
}

async fn get_favicon(State(st): State<Arc<UiState>>) -> impl IntoResponse {
    let status = st.status_rx.borrow().clone();
    (
        [(header::CONTENT_TYPE, "image/svg+xml; charset=utf-8")],
        retro_svg(&status),
    )
}

async fn get_state(State(st): State<Arc<UiState>>) -> impl IntoResponse {
    let cfg = AppConfig::load(&st.config_path).unwrap_or_default();
    let status = st.status_rx.borrow().clone();
    let progress = st.progress_rx.borrow().clone();
    let db = StateDb::open(&st.db_path).ok();
    let official_onedrive = st.get_official_onedrive_cached().await;

    let mut accounts_runtime = Vec::new();
    for acc in &cfg.accounts {
        let authenticated = TokenStore::load(&acc.name).ok().flatten().is_some();
        let indexed_items = db
            .as_ref()
            .and_then(|d| d.count_items(&acc.name).ok())
            .unwrap_or(0);
        let (on_prem_items, on_cloud_items) = db
            .as_ref()
            .and_then(|d| d.count_by_location(&acc.name).ok())
            .unwrap_or((0, 0));
        let last_sync_at = db
            .as_ref()
            .and_then(|d| d.get_last_sync_at(&acc.name).ok())
            .flatten();
        let client_id_configured =
            !acc.client_id.trim().is_empty() && acc.client_id != "TU_CLIENT_ID_AQUI";

        accounts_runtime.push(AccountRuntimeInfo {
            name: acc.name.clone(),
            enabled: acc.enabled,
            tenant: acc.tenant.clone(),
            client_id_configured,
            local_dir: acc.local_dir.to_string_lossy().to_string(),
            local_dir_exists: acc.local_dir.exists(),
            authenticated,
            indexed_items,
            on_prem_items,
            on_cloud_items,
            last_sync_at,
            selective_folders: acc.selective_folders.clone(),
        });
    }

    let conflicts = db
        .as_ref()
        .and_then(|d| d.list_conflicts(true).ok())
        .unwrap_or_default();

    let cloud_filter_active = cfg.sync.cloud_filter_enabled
        && cfg
            .enabled_accounts()
            .iter()
            .any(|a| is_cloud_filter_registered(&a.name));

    Json(StatePayload {
        status_label: status.label(),
        status,
        progress,
        config_path: st.config_path.to_string_lossy().to_string(),
        db_path: st.db_path.to_string_lossy().to_string(),
        config: cfg,
        accounts_runtime,
        official_onedrive,
        lapidrive_autostart: is_lapidrive_autostart_enabled(),
        context_menu_enabled: is_explorer_context_menu_enabled(),
        cloud_filter_active,
        on_battery: is_running_on_battery(),
        conflicts,
        recent_activity: st.activity.snapshot(),
    })
}

async fn sse_events(
    State(st): State<Arc<UiState>>,
) -> Sse<impl Stream<Item = std::result::Result<Event, Infallible>>> {
    let activity_stream = BroadcastStream::new(st.activity.subscribe()).filter_map(|msg| match msg {
        Ok(ev) => {
            let data = serde_json::to_string(&ev).unwrap_or_default();
            Some(Ok(Event::default().event("activity").data(data)))
        }
        Err(_) => None,
    });

    let progress_stream = WatchStream::new(st.progress_rx.clone()).map(|p| {
        let data = serde_json::to_string(&p).unwrap_or_default();
        Ok(Event::default().event("progress").data(data))
    });

    let merged = activity_stream.merge(progress_stream);
    Sse::new(merged).keep_alive(KeepAlive::default())
}

async fn post_sync(State(st): State<Arc<UiState>>) -> Json<ApiMsg> {
    let _ = st.cmd_tx.send(DaemonCommand::SyncNow).await;
    Json(ApiMsg {
        ok: true,
        message: "Sincronización iniciada".into(),
    })
}

async fn post_pause(State(st): State<Arc<UiState>>) -> Json<ApiMsg> {
    let _ = st.cmd_tx.send(DaemonCommand::Pause).await;
    Json(ApiMsg {
        ok: true,
        message: "Sincronización en pausa".into(),
    })
}

async fn post_resume(State(st): State<Arc<UiState>>) -> Json<ApiMsg> {
    let _ = st.cmd_tx.send(DaemonCommand::Resume).await;
    Json(ApiMsg {
        ok: true,
        message: "Sincronización reanudada".into(),
    })
}

async fn post_reload(State(st): State<Arc<UiState>>) -> Json<ApiMsg> {
    let _ = st.cmd_tx.send(DaemonCommand::ReloadConfig).await;
    Json(ApiMsg {
        ok: true,
        message: "Configuración recargada".into(),
    })
}

async fn post_window_show(State(st): State<Arc<UiState>>) -> Json<ApiMsg> {
    if let Some(ref cb) = st.on_show_window {
        cb();
    }
    Json(ApiMsg {
        ok: true,
        message: "Ventana mostrada".into(),
    })
}

async fn post_open_folder(
    State(st): State<Arc<UiState>>,
    Json(req): Json<OpenFolderReq>,
) -> Json<ApiMsg> {
    if let Ok(cfg) = AppConfig::load(&st.config_path) {
        let target = match req.account {
            Some(ref name) => cfg.accounts.iter().find(|a| &a.name == name),
            None => cfg.enabled_accounts().into_iter().next(),
        };
        if let Some(acc) = target {
            let _ = std::fs::create_dir_all(&acc.local_dir);
            let _ = open::that(&acc.local_dir);
            return Json(ApiMsg {
                ok: true,
                message: format!("Abriendo {}", acc.local_dir.display()),
            });
        }
    }
    Json(ApiMsg {
        ok: false,
        message: "No se encontró carpeta local configurada".into(),
    })
}

async fn get_onedrive_quota(
    State(st): State<Arc<UiState>>,
    Query(q): Query<AccountQuery>,
) -> (StatusCode, Json<serde_json::Value>) {
    let cfg = AppConfig::load(&st.config_path).unwrap_or_default();
    let acc = q
        .account
        .as_deref()
        .and_then(|n| cfg.accounts.iter().find(|a| a.name == n))
        .or_else(|| cfg.enabled_accounts().into_iter().next());

    let Some(acc) = acc else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "Sin cuenta configurada" })),
        );
    };

    if TokenStore::load(&acc.name).ok().flatten().is_none() {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "Cuenta no autenticada" })),
        );
    }

    let Ok(http) = Client::builder()
        .user_agent("LapiDrive/0.1.0")
        .timeout(Duration::from_secs(30))
        .build()
    else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": "Error cliente HTTP" })),
        );
    };

    let auth = Arc::new(AuthProvider::new(acc.clone(), http.clone()));
    let graph = GraphClient::new(http, auth);
    match graph.get_drive_info().await {
        Ok(drive) => {
            let q = drive.quota;
            let res = QuotaRes {
                drive_type: drive.drive_type.unwrap_or_else(|| "personal".into()),
                used: q.as_ref().and_then(|x| x.used).unwrap_or(0),
                total: q.as_ref().and_then(|x| x.total).unwrap_or(0),
                remaining: q.as_ref().and_then(|x| x.remaining).unwrap_or(0),
            };
            (StatusCode::OK, Json(serde_json::to_value(res).unwrap()))
        }
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({ "error": e.to_string() })),
        ),
    }
}

async fn get_remote_folders(
    State(st): State<Arc<UiState>>,
    Query(q): Query<AccountQuery>,
) -> (StatusCode, Json<serde_json::Value>) {
    let cfg = AppConfig::load(&st.config_path).unwrap_or_default();
    let acc = q
        .account
        .as_deref()
        .and_then(|n| cfg.accounts.iter().find(|a| a.name == n))
        .or_else(|| cfg.enabled_accounts().into_iter().next());

    let Some(acc) = acc else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "items": [], "error": "Sin cuenta" })),
        );
    };

    if TokenStore::load(&acc.name).ok().flatten().is_none() {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "items": [], "error": "Inicia sesión para explorar tu OneDrive" })),
        );
    }

    let Ok(http) = Client::builder()
        .user_agent("LapiDrive/0.1.0")
        .timeout(Duration::from_secs(30))
        .build()
    else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "items": [], "error": "Error HTTP" })),
        );
    };

    let base_path = q.path.unwrap_or_default();
    let auth = Arc::new(AuthProvider::new(acc.clone(), http.clone()));
    let graph = GraphClient::new(http, auth);

    match graph.list_children(&base_path).await {
        Ok(items) => {
            let trimmed = base_path.trim_matches('/');
            let mapped: Vec<RemoteEntryDto> = items
                .into_iter()
                .map(|it| {
                    let path = if trimmed.is_empty() {
                        it.name.clone()
                    } else {
                        format!("{trimmed}/{}", it.name)
                    };
                    RemoteEntryDto {
                        is_dir: it.is_dir(),
                        name: it.name,
                        path,
                        size: it.size,
                    }
                })
                .collect();
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "account": acc.name,
                    "path": trimmed,
                    "selective_folders": acc.selective_folders,
                    "items": mapped
                })),
            )
        }
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({ "items": [], "error": e.to_string() })),
        ),
    }
}

async fn post_system_autostart(
    State(st): State<Arc<UiState>>,
    Json(req): Json<AutostartReq>,
) -> (StatusCode, Json<ApiMsg>) {
    match set_lapidrive_autostart(req.enabled) {
        Ok(msg) => {
            st.activity.push("info", "sistema", &msg);
            (
                StatusCode::OK,
                Json(ApiMsg {
                    ok: true,
                    message: msg,
                }),
            )
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiMsg {
                ok: false,
                message: e.to_string(),
            }),
        ),
    }
}

async fn post_system_context_menu(
    State(st): State<Arc<UiState>>,
    Json(req): Json<AutostartReq>,
) -> (StatusCode, Json<ApiMsg>) {
    match set_explorer_context_menu(req.enabled) {
        Ok(msg) => {
            st.activity.push("info", "sistema", &msg);
            (
                StatusCode::OK,
                Json(ApiMsg {
                    ok: true,
                    message: msg,
                }),
            )
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiMsg {
                ok: false,
                message: e.to_string(),
            }),
        ),
    }
}

async fn post_system_cloud_filter(
    State(st): State<Arc<UiState>>,
    Json(req): Json<AutostartReq>,
) -> (StatusCode, Json<ApiMsg>) {
    let mut cfg = AppConfig::load(&st.config_path).unwrap_or_default();
    let targets: Vec<(String, PathBuf)> = cfg
        .enabled_accounts()
        .into_iter()
        .map(|a| (a.name.clone(), a.local_dir.clone()))
        .collect();

    if targets.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiMsg {
                ok: false,
                message: "No hay cuentas habilitadas.".into(),
            }),
        );
    }

    let enabled = req.enabled;
    let res = tokio::task::spawn_blocking(move || -> Result<String> {
        let mut last_msg = String::new();
        for (name, dir) in targets {
            if enabled {
                last_msg = register_cloud_filter(&name, &dir)?;
            } else {
                last_msg = unregister_cloud_filter(&name)?;
            }
        }
        Ok(last_msg)
    })
    .await;

    match res {
        Ok(Ok(msg)) => {
            cfg.sync.cloud_filter_enabled = enabled;
            let _ = cfg.save(&st.config_path);
            let _ = st.cmd_tx.send(DaemonCommand::ReloadConfig).await;
            st.activity.push("ok", "sistema", &msg);
            (
                StatusCode::OK,
                Json(ApiMsg {
                    ok: true,
                    message: msg,
                }),
            )
        }
        Ok(Err(e)) => (
            StatusCode::BAD_REQUEST,
            Json(ApiMsg {
                ok: false,
                message: e.to_string(),
            }),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiMsg {
                ok: false,
                message: e.to_string(),
            }),
        ),
    }
}

async fn get_global_search(
    State(st): State<Arc<UiState>>,
    Query(q): Query<SearchQuery>,
) -> Json<Vec<SyncItem>> {
    if q.q.trim().is_empty() {
        return Json(Vec::new());
    }
    let cfg = AppConfig::load(&st.config_path).unwrap_or_default();
    let acc_name = q
        .account
        .or_else(|| cfg.enabled_accounts().first().map(|a| a.name.clone()))
        .or_else(|| cfg.accounts.first().map(|a| a.name.clone()))
        .unwrap_or_default();
    let items = StateDb::open(&st.db_path)
        .ok()
        .and_then(|db| db.search_items(&acc_name, &q.q, 40).ok())
        .unwrap_or_default();
    Json(items)
}

fn exclusion_patterns_for(norm_path: &str, is_dir: bool) -> Vec<String> {
    if is_dir {
        vec![format!("/{norm_path}"), format!("/{norm_path}/**")]
    } else {
        vec![format!("/{norm_path}")]
    }
}

async fn get_explorer_list(
    State(st): State<Arc<UiState>>,
    Query(q): Query<ExplorerQuery>,
) -> (StatusCode, Json<serde_json::Value>) {
    let cfg = AppConfig::load(&st.config_path).unwrap_or_default();
    let acc = q
        .account
        .as_deref()
        .and_then(|n| cfg.accounts.iter().find(|a| a.name == n))
        .or_else(|| cfg.enabled_accounts().into_iter().next())
        .or_else(|| cfg.accounts.first());

    let Some(acc) = acc.cloned() else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "items": [], "error": "No hay cuentas configuradas" })),
        );
    };

    let source = q.source.unwrap_or_else(|| "unified".to_string());
    let rel_dir = normalize_rel_path(q.path.as_deref().unwrap_or(""));

    let ignore_rules = if cfg.filters.respect_ignore_files {
        FilterEngine::load_ignore_file(&acc.local_dir)
    } else {
        Vec::new()
    };
    let Ok(filter) = FilterEngine::new(&cfg.filters, &acc, &ignore_rules) else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "items": [], "error": "Error compilando reglas de filtro" })),
        );
    };

    let is_explicit = |norm_p: &str, is_dir: bool| -> bool {
        let pats = exclusion_patterns_for(norm_p, is_dir);
        pats.iter()
            .any(|p| acc.extra_exclude_patterns.contains(p) || cfg.filters.exclude_patterns.contains(p))
    };

    let db_items = StateDb::open(&st.db_path)
        .ok()
        .and_then(|db| db.list_items(&acc.name).ok())
        .unwrap_or_default();

    let mut by_path: std::collections::HashMap<String, ExplorerEntryDto> =
        std::collections::HashMap::new();

    if source == "remote" {
        if TokenStore::load(&acc.name).ok().flatten().is_none() {
            return (
                StatusCode::UNAUTHORIZED,
                Json(serde_json::json!({
                    "items": [],
                    "error": "Inicia sesión con Microsoft para explorar los archivos de tu nube."
                })),
            );
        }
        let Ok(http) = Client::builder()
            .user_agent("LapiDrive/0.1.0")
            .timeout(Duration::from_secs(30))
            .build()
        else {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "items": [], "error": "Error creando cliente HTTP" })),
            );
        };
        let auth = Arc::new(AuthProvider::new(acc.clone(), http.clone()));
        let graph = GraphClient::new(http, auth);
        match graph.list_children(&rel_dir).await {
            Ok(items) => {
                for it in items {
                    let full_rel = if rel_dir.is_empty() {
                        it.name.clone()
                    } else {
                        format!("{rel_dir}/{}", it.name)
                    };
                    let is_dir = it.is_dir();
                    let allowed = filter.should_sync(&full_rel, is_dir, Some(it.size));
                    let local_p = acc.local_dir.join(&full_rel);
                    let real_local = local_p
                        .metadata()
                        .map(|m| !is_windows_cloud_placeholder(&m))
                        .unwrap_or(false);
                    let location = if real_local { "on_prem" } else { "on_cloud" }.to_string();
                    by_path.insert(
                        full_rel.clone(),
                        ExplorerEntryDto {
                            name: it.name,
                            explicitly_excluded: is_explicit(&full_rel, is_dir),
                            path: full_rel,
                            is_dir,
                            size: it.size,
                            excluded: !allowed,
                            local_exists: real_local,
                            location,
                            remote_id: Some(it.id),
                        },
                    );
                }
            }
            Err(e) => {
                return (
                    StatusCode::BAD_GATEWAY,
                    Json(serde_json::json!({ "items": [], "error": e.to_string() })),
                );
            }
        }
    } else {
        // 1. Leer catálogo indexado en SQLite (hijos directos de `rel_dir`, incluye On-Prem y On-Cloud)
        for item in db_items.values() {
            let parent = match item.rel_path.rsplit_once('/') {
                Some((p, _)) => p,
                None => "",
            };
            if parent != rel_dir {
                continue;
            }
            let name = item
                .rel_path
                .rsplit_once('/')
                .map(|(_, n)| n)
                .unwrap_or(&item.rel_path)
                .to_string();
            let allowed = filter.should_sync(&item.rel_path, item.is_dir, Some(item.size));
            let local_p = acc.local_dir.join(&item.rel_path);
            let real_local = local_p
                .metadata()
                .map(|m| !is_windows_cloud_placeholder(&m))
                .unwrap_or(false);
            let location = if real_local { "on_prem" } else { "on_cloud" }.to_string();

            by_path.insert(
                item.rel_path.clone(),
                ExplorerEntryDto {
                    name,
                    explicitly_excluded: is_explicit(&item.rel_path, item.is_dir),
                    path: item.rel_path.clone(),
                    is_dir: item.is_dir,
                    size: item.size,
                    excluded: !allowed,
                    local_exists: real_local,
                    location,
                    remote_id: Some(item.remote_id.clone()),
                },
            );
        }

        // 2. Fusionar con el disco local (detecta archivos locales nuevos y placeholders cloud-only de OneDrive)
        let target_dir = if rel_dir.is_empty() {
            acc.local_dir.clone()
        } else {
            acc.local_dir.join(&rel_dir)
        };
        if let Ok(rd) = std::fs::read_dir(&target_dir) {
            for entry in rd.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                let meta = match entry.metadata() {
                    Ok(m) => m,
                    Err(_) => continue,
                };
                let is_dir = meta.is_dir();
                let is_placeholder = is_windows_cloud_placeholder(&meta);
                let size = if is_dir { 0 } else { meta.len() };
                let full_rel = if rel_dir.is_empty() {
                    name.clone()
                } else {
                    format!("{rel_dir}/{name}")
                };

                if let Some(existing) = by_path.get_mut(&full_rel) {
                    if !is_placeholder {
                        existing.local_exists = true;
                        existing.location = "on_prem".to_string();
                    }
                    continue;
                }

                let allowed = filter.should_sync(&full_rel, is_dir, Some(size));
                let location = if is_placeholder {
                    "on_cloud"
                } else {
                    "local_only"
                }
                .to_string();

                by_path.insert(
                    full_rel.clone(),
                    ExplorerEntryDto {
                        name,
                        explicitly_excluded: is_explicit(&full_rel, is_dir),
                        path: full_rel,
                        is_dir,
                        size,
                        excluded: !allowed,
                        local_exists: !is_placeholder,
                        location,
                        remote_id: None,
                    },
                );
            }
        }
    }

    let mut entries: Vec<ExplorerEntryDto> = by_path.into_values().collect();
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "account": acc.name,
            "source": source,
            "path": rel_dir,
            "local_root": acc.local_dir.to_string_lossy(),
            "excluded_count": acc.extra_exclude_patterns.len(),
            "items": entries
        })),
    )
}

async fn post_explorer_toggle_exclude(
    State(st): State<Arc<UiState>>,
    Json(req): Json<ToggleExcludeReq>,
) -> (StatusCode, Json<ApiMsg>) {
    let mut cfg = AppConfig::load(&st.config_path).unwrap_or_default();
    let acc_idx = match req.account.as_deref() {
        Some(name) => cfg.accounts.iter().position(|a| a.name == name),
        None => cfg
            .accounts
            .iter()
            .position(|a| a.enabled)
            .or_else(|| if cfg.accounts.is_empty() { None } else { Some(0) }),
    };

    let Some(idx) = acc_idx else {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiMsg {
                ok: false,
                message: "Cuenta no encontrada".into(),
            }),
        );
    };

    let norm = normalize_rel_path(&req.path);
    if norm.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiMsg {
                ok: false,
                message: "Ruta inválida".into(),
            }),
        );
    }

    let pats = exclusion_patterns_for(&norm, req.is_dir);
    let acc_name = cfg.accounts[idx].name.clone();

    if req.exclude {
        for p in pats {
            if !cfg.accounts[idx].extra_exclude_patterns.contains(&p) {
                cfg.accounts[idx].extra_exclude_patterns.push(p);
            }
        }
    } else {
        cfg.accounts[idx]
            .extra_exclude_patterns
            .retain(|existing| !pats.contains(existing));
        cfg.filters
            .exclude_patterns
            .retain(|existing| !pats.contains(existing));
    }

    if let Err(e) = cfg.save(&st.config_path) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiMsg {
                ok: false,
                message: e.to_string(),
            }),
        );
    }

    let _ = st.cmd_tx.send(DaemonCommand::ReloadConfig).await;
    let msg = if req.exclude {
        format!("Excluido de la sincronización: {norm}")
    } else {
        format!("Incluido de nuevo en la sincronización: {norm}")
    };
    st.activity.push("info", &acc_name, &msg);

    (StatusCode::OK, Json(ApiMsg { ok: true, message: msg }))
}

async fn post_explorer_open(
    State(st): State<Arc<UiState>>,
    Json(req): Json<ExplorerOpenReq>,
) -> Json<ApiMsg> {
    let cfg = AppConfig::load(&st.config_path).unwrap_or_default();
    let acc = req
        .account
        .as_deref()
        .and_then(|n| cfg.accounts.iter().find(|a| a.name == n))
        .or_else(|| cfg.enabled_accounts().into_iter().next())
        .or_else(|| cfg.accounts.first());

    if let Some(acc) = acc {
        let norm = normalize_rel_path(&req.path);
        let target = if norm.is_empty() {
            acc.local_dir.clone()
        } else {
            acc.local_dir.join(&norm)
        };
        if target.exists() {
            let _ = open::that(&target);
            return Json(ApiMsg {
                ok: true,
                message: format!("Abriendo {}", target.display()),
            });
        }
    }
    Json(ApiMsg {
        ok: false,
        message: "Ese elemento aún no existe localmente".into(),
    })
}

/// Descarga bajo demanda un archivo On-Cloud a disco local (lo pasa a On-Prem).
async fn post_explorer_download(
    State(st): State<Arc<UiState>>,
    Json(req): Json<ExplorerItemReq>,
) -> (StatusCode, Json<ApiMsg>) {
    let cfg = AppConfig::load(&st.config_path).unwrap_or_default();
    let Some(acc) = req
        .account
        .as_deref()
        .and_then(|n| cfg.accounts.iter().find(|a| a.name == n))
        .or_else(|| cfg.enabled_accounts().into_iter().next())
        .or_else(|| cfg.accounts.first())
        .cloned()
    else {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiMsg { ok: false, message: "Cuenta no encontrada".into() }),
        );
    };

    let norm = normalize_rel_path(&req.path);
    let Ok(db) = StateDb::open(&st.db_path) else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiMsg { ok: false, message: "Error abriendo base local".into() }),
        );
    };
    let Ok(Some(mut item)) = db.get_item(&acc.name, &norm) else {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiMsg {
                ok: false,
                message: "Archivo no encontrado en el índice. Ejecuta una sincronización primero.".into(),
            }),
        );
    };

    let Ok(http) = Client::builder()
        .user_agent("LapiDrive/0.1.0")
        .timeout(Duration::from_secs(120))
        .build()
    else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiMsg { ok: false, message: "Error cliente HTTP".into() }),
        );
    };

    let auth = Arc::new(AuthProvider::new(acc.clone(), http.clone()));
    let graph = GraphClient::new(http, auth);
    let dest = acc.local_dir.join(&norm);

    match graph.download_file(&item.remote_id, &dest).await {
        Ok(()) => {
            item.local_present = true;
            item.local_mtime = std::fs::metadata(&dest)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(item.remote_mtime);
            let _ = db.upsert_item(&item);
            st.activity.push("ok", &acc.name, format!("Descargado (On-Prem): {norm}"));
            (
                StatusCode::OK,
                Json(ApiMsg {
                    ok: true,
                    message: format!("Descargado en este equipo (On-Prem): {norm}"),
                }),
            )
        }
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            Json(ApiMsg { ok: false, message: format!("Error descargando: {e}") }),
        ),
    }
}

/// Libera espacio en disco borrando la copia local sin borrar el archivo de OneDrive (pasa a On-Cloud).
async fn post_explorer_free_space(
    State(st): State<Arc<UiState>>,
    Json(req): Json<ExplorerItemReq>,
) -> (StatusCode, Json<ApiMsg>) {
    let cfg = AppConfig::load(&st.config_path).unwrap_or_default();
    let Some(acc) = req
        .account
        .as_deref()
        .and_then(|n| cfg.accounts.iter().find(|a| a.name == n))
        .or_else(|| cfg.enabled_accounts().into_iter().next())
        .or_else(|| cfg.accounts.first())
        .cloned()
    else {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiMsg { ok: false, message: "Cuenta no encontrada".into() }),
        );
    };

    let norm = normalize_rel_path(&req.path);
    let Ok(db) = StateDb::open(&st.db_path) else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiMsg { ok: false, message: "Error abriendo base local".into() }),
        );
    };
    let Ok(Some(mut item)) = db.get_item(&acc.name, &norm) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiMsg {
                ok: false,
                message: "Solo se puede liberar espacio de archivos que ya están respaldados en OneDrive.".into(),
            }),
        );
    };

    // Marcar primero en SQLite como On-Cloud para que el file watcher NO lo borre de OneDrive
    item.local_present = false;
    item.local_mtime = 0;
    if let Err(e) = db.upsert_item(&item) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiMsg { ok: false, message: e.to_string() }),
        );
    }

    let local_path = acc.local_dir.join(&norm);
    if local_path.exists() {
        let _ = std::fs::remove_file(&local_path);
    }

    st.activity
        .push("info", &acc.name, format!("Espacio liberado (ahora On-Cloud): {norm}"));

    (
        StatusCode::OK,
        Json(ApiMsg {
            ok: true,
            message: format!("Copia local eliminada; el archivo sigue seguro en OneDrive (On-Cloud): {norm}"),
        }),
    )
}

async fn post_explorer_download_folder(
    State(st): State<Arc<UiState>>,
    Json(req): Json<ExplorerItemReq>,
) -> (StatusCode, Json<ApiMsg>) {
    let cfg = AppConfig::load(&st.config_path).unwrap_or_default();
    let Some(acc) = req
        .account
        .as_deref()
        .and_then(|n| cfg.accounts.iter().find(|a| a.name == n))
        .or_else(|| cfg.enabled_accounts().into_iter().next())
        .or_else(|| cfg.accounts.first())
        .cloned()
    else {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiMsg { ok: false, message: "Cuenta no encontrada".into() }),
        );
    };

    let norm = normalize_rel_path(&req.path);
    let Ok(db) = StateDb::open(&st.db_path) else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiMsg { ok: false, message: "Error abriendo base local".into() }),
        );
    };
    let files = db
        .list_files_under_folder(&acc.name, &norm)
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i.local_present)
        .collect::<Vec<_>>();

    if files.is_empty() {
        return (
            StatusCode::OK,
            Json(ApiMsg {
                ok: true,
                message: "Todos los archivos de esa carpeta ya están descargados (On-Prem).".into(),
            }),
        );
    }

    let count = files.len();
    let db_path = st.db_path.clone();
    let activity = st.activity.clone();
    let max_down = cfg.general.max_download_kbps;
    let folder_label = norm.clone();

    tokio::spawn(async move {
        let Ok(http) = Client::builder()
            .user_agent("LapiDrive/0.1.0")
            .timeout(Duration::from_secs(120))
            .build()
        else {
            return;
        };
        let auth = Arc::new(AuthProvider::new(acc.clone(), http.clone()));
        let graph = GraphClient::new(http, auth);
        let mut ok_n = 0usize;
        for mut item in files {
            let dest = acc.local_dir.join(&item.rel_path);
            if graph
                .download_file_throttled(&item.remote_id, &dest, max_down)
                .await
                .is_ok()
            {
                item.local_present = true;
                item.local_mtime = std::fs::metadata(&dest)
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(item.remote_mtime);
                if let Ok(db) = StateDb::open(&db_path) {
                    let _ = db.upsert_item(&item);
                }
                ok_n += 1;
            }
        }
        activity.push(
            "ok",
            &acc.name,
            format!("Carpeta descargada (On-Prem): {folder_label} ({ok_n}/{count} archivos)"),
        );
    });

    (
        StatusCode::OK,
        Json(ApiMsg {
            ok: true,
            message: format!("Descargando {count} archivo(s) de '{norm}' en segundo plano..."),
        }),
    )
}

async fn post_explorer_free_folder(
    State(st): State<Arc<UiState>>,
    Json(req): Json<ExplorerItemReq>,
) -> (StatusCode, Json<ApiMsg>) {
    let cfg = AppConfig::load(&st.config_path).unwrap_or_default();
    let Some(acc) = req
        .account
        .as_deref()
        .and_then(|n| cfg.accounts.iter().find(|a| a.name == n))
        .or_else(|| cfg.enabled_accounts().into_iter().next())
        .or_else(|| cfg.accounts.first())
        .cloned()
    else {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiMsg { ok: false, message: "Cuenta no encontrada".into() }),
        );
    };

    let norm = normalize_rel_path(&req.path);
    let Ok(db) = StateDb::open(&st.db_path) else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiMsg { ok: false, message: "Error abriendo base local".into() }),
        );
    };
    let files = db
        .list_files_under_folder(&acc.name, &norm)
        .unwrap_or_default();

    let mut freed = 0usize;
    for mut item in files {
        if !item.local_present {
            continue;
        }
        item.local_present = false;
        item.local_mtime = 0;
        if db.upsert_item(&item).is_ok() {
            let p = acc.local_dir.join(&item.rel_path);
            if p.exists() {
                let _ = std::fs::remove_file(&p);
            }
            freed += 1;
        }
    }

    st.activity.push(
        "info",
        &acc.name,
        format!("Espacio liberado en carpeta '{norm}': {freed} archivo(s) ahora On-Cloud"),
    );

    (
        StatusCode::OK,
        Json(ApiMsg {
            ok: true,
            message: format!("Liberados {freed} archivo(s) en '{norm}' (siguen seguros en OneDrive)."),
        }),
    )
}

async fn post_explorer_share(
    State(st): State<Arc<UiState>>,
    Json(req): Json<ShareReq>,
) -> (StatusCode, Json<serde_json::Value>) {
    let cfg = AppConfig::load(&st.config_path).unwrap_or_default();
    let Some(acc) = req
        .account
        .as_deref()
        .and_then(|n| cfg.accounts.iter().find(|a| a.name == n))
        .or_else(|| cfg.enabled_accounts().into_iter().next())
        .or_else(|| cfg.accounts.first())
        .cloned()
    else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "message": "Cuenta no encontrada" })),
        );
    };
    let norm = normalize_rel_path(&req.path);
    let Ok(Some(item)) = StateDb::open(&st.db_path).and_then(|db| db.get_item(&acc.name, &norm)) else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "message": "Elemento no indexado aún en OneDrive" })),
        );
    };
    let Ok(http) = Client::builder().user_agent("LapiDrive/0.1.0").timeout(Duration::from_secs(30)).build() else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "message": "Error HTTP" })),
        );
    };
    let auth = Arc::new(AuthProvider::new(acc, http.clone()));
    let graph = GraphClient::new(http, auth);
    match graph.create_share_link(&item.remote_id, req.edit.unwrap_or(false)).await {
        Ok(url) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "url": url })),
        ),
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({ "ok": false, "message": format!("No se pudo generar enlace: {e}") })),
        ),
    }
}

async fn get_explorer_versions(
    State(st): State<Arc<UiState>>,
    Query(q): Query<AccountQuery>,
) -> (StatusCode, Json<serde_json::Value>) {
    let cfg = AppConfig::load(&st.config_path).unwrap_or_default();
    let Some(acc) = q
        .account
        .as_deref()
        .and_then(|n| cfg.accounts.iter().find(|a| a.name == n))
        .or_else(|| cfg.enabled_accounts().into_iter().next())
        .or_else(|| cfg.accounts.first())
        .cloned()
    else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "versions": [], "error": "Cuenta no encontrada" })),
        );
    };
    let norm = normalize_rel_path(q.path.as_deref().unwrap_or(""));
    let Ok(Some(item)) = StateDb::open(&st.db_path).and_then(|db| db.get_item(&acc.name, &norm)) else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "versions": [], "error": "Archivo no indexado aún en OneDrive" })),
        );
    };
    let Ok(http) = Client::builder().user_agent("LapiDrive/0.1.0").timeout(Duration::from_secs(30)).build() else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "versions": [], "error": "Error HTTP" })),
        );
    };
    let auth = Arc::new(AuthProvider::new(acc, http.clone()));
    let graph = GraphClient::new(http, auth);
    match graph.list_versions(&item.remote_id).await {
        Ok(versions) => (
            StatusCode::OK,
            Json(serde_json::json!({ "path": norm, "versions": versions })),
        ),
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({ "versions": [], "error": format!("No se pudieron leer versiones: {e}") })),
        ),
    }
}

async fn post_explorer_restore_version(
    State(st): State<Arc<UiState>>,
    Json(req): Json<RestoreVersionReq>,
) -> (StatusCode, Json<ApiMsg>) {
    let cfg = AppConfig::load(&st.config_path).unwrap_or_default();
    let Some(acc) = req
        .account
        .as_deref()
        .and_then(|n| cfg.accounts.iter().find(|a| a.name == n))
        .or_else(|| cfg.enabled_accounts().into_iter().next())
        .or_else(|| cfg.accounts.first())
        .cloned()
    else {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiMsg { ok: false, message: "Cuenta no encontrada".into() }),
        );
    };
    let norm = normalize_rel_path(&req.path);
    let Ok(Some(item)) = StateDb::open(&st.db_path).and_then(|db| db.get_item(&acc.name, &norm)) else {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiMsg { ok: false, message: "Archivo no encontrado en índice".into() }),
        );
    };
    let Ok(http) = Client::builder().user_agent("LapiDrive/0.1.0").timeout(Duration::from_secs(30)).build() else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiMsg { ok: false, message: "Error HTTP".into() }),
        );
    };
    let auth = Arc::new(AuthProvider::new(acc.clone(), http.clone()));
    let graph = GraphClient::new(http, auth);
    match graph.restore_version(&item.remote_id, &req.version_id).await {
        Ok(()) => {
            st.activity.push(
                "ok",
                &acc.name,
                format!("Versión {} restaurada para {norm}", req.version_id),
            );
            let _ = st.cmd_tx.send(DaemonCommand::SyncNow).await;
            (
                StatusCode::OK,
                Json(ApiMsg {
                    ok: true,
                    message: format!("Versión {} restaurada; sincronizando cambio...", req.version_id),
                }),
            )
        }
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            Json(ApiMsg { ok: false, message: format!("Error restaurando versión: {e}") }),
        ),
    }
}

async fn get_recent_files(
    State(st): State<Arc<UiState>>,
    Query(q): Query<AccountQuery>,
) -> Json<Vec<SyncItem>> {
    let cfg = AppConfig::load(&st.config_path).unwrap_or_default();
    let acc_name = q
        .account
        .or_else(|| cfg.enabled_accounts().first().map(|a| a.name.clone()))
        .unwrap_or_default();

    let items = StateDb::open(&st.db_path)
        .ok()
        .and_then(|db| db.list_recent_items(&acc_name, 50).ok())
        .unwrap_or_default();
    Json(items)
}

async fn post_resolve_conflict(
    State(st): State<Arc<UiState>>,
    Json(req): Json<ResolveConflictReq>,
) -> (StatusCode, Json<ApiMsg>) {
    let Ok(db) = StateDb::open(&st.db_path) else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiMsg {
                ok: false,
                message: "No se pudo abrir la base de datos local".into(),
            }),
        );
    };

    let Ok(Some(conflict)) = db.get_conflict(req.id) else {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiMsg {
                ok: false,
                message: "Conflicto no encontrado".into(),
            }),
        );
    };

    let cfg = AppConfig::load(&st.config_path).unwrap_or_default();
    let local_dir = cfg
        .accounts
        .iter()
        .find(|a| a.name == conflict.account)
        .map(|a| a.local_dir.clone());

    match req.action.as_str() {
        "keep_remote" => {
            if let Some(ref copy) = conflict.conflict_copy {
                let _ = std::fs::remove_file(copy);
            }
            let _ = db.resolve_conflict(conflict.id);
            st.activity.push(
                "ok",
                &conflict.account,
                format!("Conflicto resuelto (versión remota conservada): {}", conflict.rel_path),
            );
        }
        "keep_local" => {
            if let (Some(ref copy), Some(dir)) = (conflict.conflict_copy, local_dir) {
                let orig = dir.join(&conflict.rel_path);
                if std::path::Path::new(copy).exists() {
                    let _ = std::fs::rename(copy, &orig);
                }
            }
            let _ = db.resolve_conflict(conflict.id);
            st.activity.push(
                "ok",
                &conflict.account,
                format!("Conflicto resuelto (versión local restaurada): {}", conflict.rel_path),
            );
            let _ = st.cmd_tx.send(DaemonCommand::SyncNow).await;
        }
        _ => {
            let _ = db.resolve_conflict(conflict.id);
        }
    }

    (
        StatusCode::OK,
        Json(ApiMsg {
            ok: true,
            message: "Conflicto resuelto".into(),
        }),
    )
}

async fn post_open_conflict(
    State(st): State<Arc<UiState>>,
    Json(req): Json<OpenConflictReq>,
) -> Json<ApiMsg> {
    if let Ok(db) = StateDb::open(&st.db_path) {
        if let Ok(Some(c)) = db.get_conflict(req.id) {
            if let Some(copy) = c.conflict_copy {
                let _ = open::that(&copy);
                return Json(ApiMsg {
                    ok: true,
                    message: format!("Abriendo {copy}"),
                });
            }
            if let Ok(cfg) = AppConfig::load(&st.config_path) {
                if let Some(acc) = cfg.accounts.iter().find(|a| a.name == c.account) {
                    let p = acc.local_dir.join(&c.rel_path);
                    let _ = open::that(&p);
                    return Json(ApiMsg {
                        ok: true,
                        message: format!("Abriendo {}", p.display()),
                    });
                }
            }
        }
    }
    Json(ApiMsg {
        ok: false,
        message: "No se pudo abrir el archivo en conflicto".into(),
    })
}

async fn post_auth_login(
    State(st): State<Arc<UiState>>,
    Json(req): Json<AuthLoginReq>,
) -> (StatusCode, Json<ApiMsg>) {
    let mut cfg = AppConfig::load(&st.config_path).unwrap_or_default();

    let Some(acc) = cfg.accounts.iter_mut().find(|a| a.name == req.account) else {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiMsg {
                ok: false,
                message: format!("Cuenta '{}' no encontrada", req.account),
            }),
        );
    };

    if let Some(cid) = req.client_id {
        let trimmed = cid.trim();
        if !trimmed.is_empty() {
            acc.client_id = trimmed.to_string();
        }
    }

    if acc.client_id.trim().is_empty() || acc.client_id == "TU_CLIENT_ID_AQUI" {
        acc.client_id = crate::config::DEFAULT_PUBLIC_CLIENT_ID.to_string();
    }

    let account_clone = acc.clone();
    if let Err(e) = cfg.save(&st.config_path) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiMsg {
                ok: false,
                message: format!("No se pudo guardar config.toml: {e}"),
            }),
        );
    }

    let activity = st.activity.clone();
    let cmd_tx = st.cmd_tx.clone();
    tokio::spawn(async move {
        let http = match Client::builder()
            .user_agent("LapiDrive/0.1.0")
            .timeout(Duration::from_secs(120))
            .build()
        {
            Ok(c) => c,
            Err(e) => {
                activity.push("error", &account_clone.name, format!("Error HTTP: {e}"));
                return;
            }
        };

        let auth = Arc::new(AuthProvider::new(account_clone.clone(), http.clone()));
        activity.push(
            "info",
            &account_clone.name,
            "Abriendo inicio de sesión de Microsoft en el navegador...",
        );

        match auth.login_pkce().await {
            Ok(_) => {
                let graph = GraphClient::new(http, auth);
                match graph.get_profile().await {
                    Ok(p) => {
                        let who = p
                            .mail
                            .or(p.user_principal_name)
                            .or(p.display_name)
                            .unwrap_or_else(|| "cuenta Microsoft".into());
                        activity.push(
                            "ok",
                            &account_clone.name,
                            format!("Sesión iniciada como {who}; iniciando sincronización..."),
                        );
                    }
                    Err(_) => {
                        activity.push(
                            "ok",
                            &account_clone.name,
                            "Sesión iniciada correctamente; iniciando sincronización...",
                        );
                    }
                }
                let _ = cmd_tx.send(DaemonCommand::ReloadConfig).await;
            }
            Err(e) => {
                error!("[{}] Error iniciando sesión: {e}", account_clone.name);
                activity.push("error", &account_clone.name, format!("Error de login: {e}"));
            }
        }
    });

    (
        StatusCode::OK,
        Json(ApiMsg {
            ok: true,
            message: "Abriendo inicio de sesión de Microsoft...".into(),
        }),
    )
}

async fn post_auth_logout(
    State(st): State<Arc<UiState>>,
    Json(req): Json<AuthLogoutReq>,
) -> Json<ApiMsg> {
    match TokenStore::delete(&req.account) {
        Ok(()) => {
            st.activity
                .push("info", &req.account, "Sesión cerrada");
            // El motor guarda la sesión en memoria: sin recargarlo seguiría sincronizando.
            let _ = st.cmd_tx.send(DaemonCommand::ReloadConfig).await;
            Json(ApiMsg {
                ok: true,
                message: format!("Sesión cerrada para '{}'", req.account),
            })
        }
        Err(e) => Json(ApiMsg {
            ok: false,
            message: e.to_string(),
        }),
    }
}

async fn post_onedrive_import(State(st): State<Arc<UiState>>) -> (StatusCode, Json<ApiMsg>) {
    let info = detect_official_onedrive();
    if info.accounts.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiMsg {
                ok: false,
                message: "No se detectaron cuentas configuradas en Microsoft OneDrive.".into(),
            }),
        );
    }

    let mut cfg = AppConfig::load(&st.config_path).unwrap_or_default();
    let existing_cid = cfg
        .accounts
        .iter()
        .find(|a| !a.client_id.is_empty() && a.client_id != "TU_CLIENT_ID_AQUI")
        .map(|a| a.client_id.clone());

    let mut imported = 0usize;
    for det in &info.accounts {
        let candidate = to_lapidrive_account(det, existing_cid.as_deref());
        if let Some(existing) = cfg.accounts.iter_mut().find(|a| a.name == candidate.name) {
            existing.local_dir = candidate.local_dir;
            existing.tenant = candidate.tenant;
        } else {
            cfg.accounts.push(candidate);
        }
        imported += 1;
    }

    if let Err(e) = cfg.save(&st.config_path) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiMsg {
                ok: false,
                message: e.to_string(),
            }),
        );
    }

    let _ = st.cmd_tx.send(DaemonCommand::ReloadConfig).await;
    st.activity.push(
        "ok",
        "sistema",
        format!("Se importaron {imported} cuenta(s) del OneDrive oficial sin modificar su instalación"),
    );

    (
        StatusCode::OK,
        Json(ApiMsg {
            ok: true,
            message: format!(
                "Importadas {imported} cuenta(s) a LapiDrive (el OneDrive oficial no fue modificado)."
            ),
        }),
    )
}

async fn post_onedrive_disable(State(st): State<Arc<UiState>>) -> (StatusCode, Json<ApiMsg>) {
    match tokio::task::spawn_blocking(disable_official_onedrive).await {
        Ok(Ok(msg)) => {
            st.invalidate_od_cache();
            st.activity.push("warn", "sistema", &msg);
            (
                StatusCode::OK,
                Json(ApiMsg {
                    ok: true,
                    message: msg,
                }),
            )
        }
        Ok(Err(e)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiMsg {
                ok: false,
                message: e.to_string(),
            }),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiMsg {
                ok: false,
                message: e.to_string(),
            }),
        ),
    }
}

async fn post_onedrive_enable(State(st): State<Arc<UiState>>) -> (StatusCode, Json<ApiMsg>) {
    match tokio::task::spawn_blocking(enable_official_onedrive).await {
        Ok(Ok(msg)) => {
            st.invalidate_od_cache();
            st.activity.push("ok", "sistema", &msg);
            (
                StatusCode::OK,
                Json(ApiMsg {
                    ok: true,
                    message: msg,
                }),
            )
        }
        Ok(Err(e)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiMsg {
                ok: false,
                message: e.to_string(),
            }),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiMsg {
                ok: false,
                message: e.to_string(),
            }),
        ),
    }
}

async fn post_config(
    State(st): State<Arc<UiState>>,
    Json(cfg): Json<AppConfig>,
) -> (StatusCode, Json<ApiMsg>) {
    if let Err(e) = cfg.validate() {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiMsg {
                ok: false,
                message: e.to_string(),
            }),
        );
    }
    if let Err(e) = cfg.save(&st.config_path) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiMsg {
                ok: false,
                message: e.to_string(),
            }),
        );
    }
    let _ = st.cmd_tx.send(DaemonCommand::ReloadConfig).await;
    st.activity
        .push("ok", "sistema", "Configuración guardada y recargada");
    (
        StatusCode::OK,
        Json(ApiMsg {
            ok: true,
            message: "Configuración guardada y aplicada en caliente".into(),
        }),
    )
}

async fn get_config_raw(State(st): State<Arc<UiState>>) -> impl IntoResponse {
    let raw = std::fs::read_to_string(&st.config_path).unwrap_or_else(|_| {
        toml::to_string_pretty(&AppConfig::default()).unwrap_or_default()
    });
    Json(serde_json::json!({ "toml": raw }))
}

async fn post_config_raw(
    State(st): State<Arc<UiState>>,
    Json(req): Json<RawTomlReq>,
) -> (StatusCode, Json<ApiMsg>) {
    let parsed: AppConfig = match toml::from_str(&req.toml) {
        Ok(c) => c,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(ApiMsg {
                    ok: false,
                    message: format!("TOML inválido: {e}"),
                }),
            )
        }
    };
    if let Err(e) = parsed.validate() {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiMsg {
                ok: false,
                message: e.to_string(),
            }),
        );
    }
    if let Some(parent) = st.config_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(e) = std::fs::write(&st.config_path, &req.toml) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiMsg {
                ok: false,
                message: e.to_string(),
            }),
        );
    }
    let _ = st.cmd_tx.send(DaemonCommand::ReloadConfig).await;
    st.activity
        .push("ok", "sistema", "config.toml actualizado y recargado");
    (
        StatusCode::OK,
        Json(ApiMsg {
            ok: true,
            message: "config.toml guardado y aplicado".into(),
        }),
    )
}

async fn post_filter_test(
    State(st): State<Arc<UiState>>,
    Json(req): Json<FilterTestReq>,
) -> (StatusCode, Json<FilterTestRes>) {
    let cfg = AppConfig::load(&st.config_path).unwrap_or_default();
    let acc = req
        .account
        .as_deref()
        .and_then(|n| cfg.accounts.iter().find(|a| a.name == n))
        .or_else(|| cfg.accounts.first())
        .cloned()
        .unwrap_or_else(|| AppConfig::default().accounts.remove(0));

    let ignore_rules = if cfg.filters.respect_ignore_files {
        FilterEngine::load_ignore_file(&acc.local_dir)
    } else {
        Vec::new()
    };

    match FilterEngine::new(&cfg.filters, &acc, &ignore_rules) {
        Ok(engine) => {
            let bytes = req
                .size_mb
                .map(|mb| (mb.max(0.0) * 1024.0 * 1024.0) as u64);
            let allowed = engine.should_sync(&req.path, req.is_dir, bytes);
            let reason = if allowed {
                "Se sincronizará (cumple todas las reglas activas)".to_string()
            } else {
                "Excluido por reglas de filtrado, extensión, tamaño máximo o carpetas selectivas"
                    .to_string()
            };
            (StatusCode::OK, Json(FilterTestRes { allowed, reason }))
        }
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(FilterTestRes {
                allowed: false,
                reason: format!("Error compilando filtros: {e}"),
            }),
        ),
    }
}

async fn get_update_status(State(st): State<Arc<UiState>>) -> Json<UpdateInfo> {
    let info = st
        .update_cache
        .read()
        .map(|g| g.clone())
        .unwrap_or_else(|_| UpdateInfo::unchecked());
    Json(info)
}

async fn post_update_check(State(st): State<Arc<UiState>>) -> Json<UpdateInfo> {
    let info = check_for_updates().await;
    if let Ok(mut guard) = st.update_cache.write() {
        *guard = info.clone();
    }
    Json(info)
}

async fn post_update_install(State(st): State<Arc<UiState>>) -> (StatusCode, Json<ApiMsg>) {
    let info = check_for_updates().await;
    if let Ok(mut guard) = st.update_cache.write() {
        *guard = info.clone();
    }

    if let Some(err) = info.error {
        return (
            StatusCode::BAD_GATEWAY,
            Json(ApiMsg {
                ok: false,
                message: err,
            }),
        );
    }

    if !info.update_available {
        return (
            StatusCode::OK,
            Json(ApiMsg {
                ok: true,
                message: format!("Ya estás usando la última versión (v{}).", info.current_version),
            }),
        );
    }

    let Some(download_url) = info.download_url else {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiMsg {
                ok: false,
                message: "El release publicado no incluye un ejecutable descargable.".into(),
            }),
        );
    };

    match download_and_apply_update(&download_url).await {
        Ok(_) => {
            let target_ver = info.latest_version.unwrap_or_else(|| "nueva".into());
            st.activity.push(
                "ok",
                "sistema",
                format!("Actualización v{target_ver} descargada; reiniciando LapiDrive..."),
            );
            // Dar tiempo para que la respuesta HTTP llegue a la interfaz antes de salir
            tokio::spawn(async {
                tokio::time::sleep(Duration::from_millis(450)).await;
                std::process::exit(0);
            });
            (
                StatusCode::OK,
                Json(ApiMsg {
                    ok: true,
                    message: format!(
                        "Actualización v{target_ver} lista. Reiniciando LapiDrive automáticamente..."
                    ),
                }),
            )
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiMsg {
                ok: false,
                message: format!("Error instalando actualización: {e}"),
            }),
        ),
    }
}
