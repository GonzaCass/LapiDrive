use crate::config::AppConfig;
use crate::daemon::{run_daemon, ActivityHub, DaemonCommand, DaemonStatus};
use crate::error::{LapiError, Result};
use crate::icon::{build_tray_icon, render_retro_rgba, RetroPalette};
use crate::sync::SyncProgress;
use crate::ui::{serve_ui, UiState, DEFAULT_UI_PORT};
use std::path::PathBuf;
use std::sync::Arc;
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::{Icon as WindowIcon, WindowBuilder};
use tokio::sync::{mpsc, watch};
use tracing::{error, info};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::TrayIconBuilder;
use wry::{PageLoadEvent, WebViewBuilder};

#[derive(Debug)]
enum UserEvent {
    ShowWindow,
}

/// Inicia la app de escritorio nativa (ventana WebView2 + icono retro-bit en bandeja + daemon en segundo plano).
pub fn run_tray(
    config: AppConfig,
    config_path: PathBuf,
    db_path: PathBuf,
    open_ui_on_start: bool,
) -> Result<()> {
    let (cmd_tx, cmd_rx) = mpsc::channel::<DaemonCommand>(16);
    let (status_tx, mut status_rx) = watch::channel(DaemonStatus::Idle);
    let (progress_tx, progress_rx) = watch::channel(SyncProgress::default());
    let activity = ActivityHub::new();

    let first_sync_dir = config
        .enabled_accounts()
        .first()
        .map(|a| a.local_dir.clone());

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let daemon_cfg = config.clone();
    let daemon_cfg_path = config_path.clone();
    let show_proxy = proxy.clone();
    let ui_state = UiState::new(
        config_path.clone(),
        db_path.clone(),
        cmd_tx.clone(),
        status_rx.clone(),
        progress_rx,
        activity.clone(),
        Some(Arc::new(move || {
            let _ = show_proxy.send_event(UserEvent::ShowWindow);
        })),
    );

    // Arrancar servidor local + daemon en hilo tokio de fondo, señalando justo al abrir el puerto
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        let rt = match tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(e) => {
                error!("No se pudo crear el runtime tokio: {e}");
                return;
            }
        };
        rt.block_on(async move {
            let (bind_tx, bind_rx) = tokio::sync::oneshot::channel();
            tokio::spawn(async move {
                if let Err(e) = serve_ui(ui_state, DEFAULT_UI_PORT, Some(bind_tx)).await {
                    error!("Error en servidor de interfaz local: {e}");
                }
            });
            let _ = bind_rx.await;
            let _ = ready_tx.send(());

            if let Err(e) = run_daemon(
                daemon_cfg,
                daemon_cfg_path,
                db_path,
                cmd_rx,
                status_tx,
                progress_tx,
                activity,
            )
            .await
            {
                error!("Error en daemon: {e}");
            }
        });
    });

    // En una PC cargada (al iniciar Windows) puede tardar: si la ventana carga antes, muestra un error de conexión.
    let _ = ready_rx.recv_timeout(std::time::Duration::from_secs(30));

    // Icono retro-bit 32x32 para la ventana nativa de Windows
    let (rgba, dim) = render_retro_rgba(RetroPalette::for_status(&DaemonStatus::Idle), 2);
    let win_icon = WindowIcon::from_rgba(rgba, dim, dim).ok();

    // Iniciar oculta y mostrarla justo al finalizar la carga de WebView2 para evitar cualquier flash blanco/negro
    let window = WindowBuilder::new()
        .with_title("LapiDrive — Cliente OneDrive")
        .with_inner_size(LogicalSize::new(1380.0, 860.0))
        .with_min_inner_size(LogicalSize::new(960.0, 640.0))
        .with_visible(false)
        .with_window_icon(win_icon)
        .build(&event_loop)
        .map_err(|e| LapiError::Tray(format!("No se pudo crear la ventana nativa: {e}")))?;

    let load_proxy = proxy.clone();
    let shown_once = std::sync::atomic::AtomicBool::new(false);
    let url = format!("http://127.0.0.1:{DEFAULT_UI_PORT}");
    let _webview = WebViewBuilder::new()
        .with_url(&url)
        .with_background_color((20, 22, 28, 255))
        .with_on_page_load_handler(move |ev, _| {
            if open_ui_on_start
                && matches!(ev, PageLoadEvent::Finished)
                && !shown_once.swap(true, std::sync::atomic::Ordering::SeqCst)
            {
                let _ = load_proxy.send_event(UserEvent::ShowWindow);
            }
        })
        .with_new_window_req_handler(|target_url| {
            // Cualquier enlace externo (ej. Azure Portal) se abre en el navegador del sistema
            let _ = open::that(target_url);
            false
        })
        .build(&window)
        .map_err(|e| LapiError::Tray(format!("No se pudo inicializar WebView2: {e}")))?;

    // Menú de la bandeja del sistema
    let status_item = MenuItem::new("Estado: Iniciando...", false, None);
    let open_ui_item = MenuItem::new("Abrir LapiDrive", true, None);
    let sync_now_item = MenuItem::new("Sincronizar ahora", true, None);
    let pause_item = MenuItem::new("Pausar sincronización", true, None);
    let open_folder_item = MenuItem::new("Abrir carpeta local", true, None);
    let open_config_item = MenuItem::new("Editar config.toml", true, None);
    let quit_item = MenuItem::new("Salir", true, None);

    let menu = Menu::new();
    let _ = menu.append(&status_item);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&open_ui_item);
    let _ = menu.append(&sync_now_item);
    let _ = menu.append(&pause_item);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&open_folder_item);
    let _ = menu.append(&open_config_item);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&quit_item);

    let icon = build_tray_icon(&DaemonStatus::Idle)?;
    let tray_icon = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("LapiDrive - Cliente OneDrive ligero en Rust")
        .with_icon(icon)
        .build()
        .map_err(|e| LapiError::Tray(format!("No se pudo crear el icono de bandeja: {e}")))?;

    let menu_channel = MenuEvent::receiver();
    let mut is_paused = false;

    info!("LapiDrive iniciado (ventana nativa + bandeja del sistema).");

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::WaitUntil(
            std::time::Instant::now() + std::time::Duration::from_millis(200),
        );

        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                // Ocultar a la bandeja en lugar de cerrar el daemon
                window.set_visible(false);
            }
            Event::UserEvent(UserEvent::ShowWindow) => {
                window.set_visible(true);
                window.set_minimized(false);
                window.set_focus();
            }
            _ => {}
        }

        if status_rx.has_changed().unwrap_or(false) {
            let st = status_rx.borrow_and_update().clone();
            status_item.set_text(st.label());
            let _ = tray_icon.set_tooltip(Some(format!("LapiDrive — {}", st.label())));

            if let Ok(new_icon) = build_tray_icon(&st) {
                let _ = tray_icon.set_icon(Some(new_icon));
            }
        }

        if let Ok(ev) = menu_channel.try_recv() {
            if ev.id == open_ui_item.id() {
                window.set_visible(true);
                window.set_minimized(false);
                window.set_focus();
            } else if ev.id == sync_now_item.id() {
                let _ = cmd_tx.try_send(DaemonCommand::SyncNow);
            } else if ev.id == pause_item.id() {
                if is_paused {
                    is_paused = false;
                    pause_item.set_text("Pausar sincronización");
                    let _ = cmd_tx.try_send(DaemonCommand::Resume);
                } else {
                    is_paused = true;
                    pause_item.set_text("Reanudar sincronización");
                    let _ = cmd_tx.try_send(DaemonCommand::Pause);
                }
            } else if ev.id == open_folder_item.id() {
                if let Some(ref dir) = first_sync_dir {
                    let _ = std::fs::create_dir_all(dir);
                    let _ = open::that(dir);
                }
            } else if ev.id == open_config_item.id() {
                let _ = open::that(&config_path);
            } else if ev.id == quit_item.id() {
                let _ = cmd_tx.try_send(DaemonCommand::Shutdown);
                *control_flow = ControlFlow::Exit;
            }
        }
    });
}
