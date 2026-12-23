use lapidrive::{auth, config, daemon, error, graph, state, sync, tray, ui};

use auth::token_store::TokenStore;
use auth::AuthProvider;
use chrono::{DateTime, Local};
use clap::{Parser, Subcommand};
use config::{default_config_path, default_db_path, AppConfig};
use daemon::{run_daemon, ActivityHub, DaemonCommand, DaemonStatus};
use error::Result;
use graph::GraphClient;
use reqwest::Client;
use state::StateDb;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use sync::SyncEngine;
use tokio::sync::{mpsc, watch};
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(
    name = "lapidrive",
    version,
    about = "Cliente de OneDrive ligero y personalizable escrito en Rust"
)]
struct Cli {
    /// Ruta personalizada al archivo config.toml
    #[arg(short, long, global = true)]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Gestión de configuración (init, path, edit, validate)
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    /// Autenticación OAuth2 con cuentas de OneDrive Personal o Microsoft 365
    Auth {
        #[command(subcommand)]
        action: AuthAction,
    },
    /// Ejecuta una sincronización bidireccional inmediata
    Sync {
        /// Sincronizar solo una cuenta específica
        #[arg(short, long)]
        account: Option<String>,
        /// Simula las acciones sin modificar archivos locales ni remotos
        #[arg(long)]
        dry_run: bool,
    },
    /// Ejecuta el daemon continuo en primer plano (file watcher + delta polling)
    Daemon,
    /// Inicia el daemon junto con el icono retro-bit en la bandeja del sistema de Windows
    Tray,
    /// Abre el panel de interfaz moderno (Modern Web Platform + icono retro-bit) junto al daemon
    Ui {
        /// Puerto local para el servidor de interfaz
        #[arg(short, long, default_value_t = ui::DEFAULT_UI_PORT)]
        port: u16,
        /// No abrir ventana automáticamente al iniciar
        #[arg(long)]
        no_open: bool,
    },
    /// Muestra el estado de las cuentas, archivos sincronizados y cuota de OneDrive
    Status,
    /// Lista archivos y carpetas remotas en OneDrive (útil para configurar selective_folders)
    Ls {
        /// Ruta remota dentro de OneDrive (vacío = raíz)
        #[arg(default_value = "")]
        path: String,
        /// Cuenta a consultar
        #[arg(short, long)]
        account: Option<String>,
    },
    /// Reinicia el estado local SQLite (delta_link e índice) para forzar re-escaneo
    Reset {
        #[arg(short, long)]
        account: Option<String>,
    },
}

#[derive(Subcommand)]
enum ConfigAction {
    /// Crea un config.toml inicial en el directorio de configuración
    Init {
        #[arg(long)]
        force: bool,
    },
    /// Muestra la ruta del archivo config.toml activo
    Path,
    /// Abre config.toml en el editor predeterminado
    Edit,
    /// Valida la sintaxis y reglas del archivo config.toml
    Validate,
}

#[derive(Subcommand)]
enum AuthAction {
    /// Inicia sesión OAuth2 para una cuenta
    Login {
        #[arg(short, long)]
        account: Option<String>,
        /// Usar Device Code Flow en lugar de abrir navegador local
        #[arg(long)]
        device_code: bool,
    },
    /// Cierra sesión y elimina el token guardado de una cuenta
    Logout {
        #[arg(short, long)]
        account: Option<String>,
    },
    /// Muestra qué cuentas tienen sesión activa
    Status,
}

fn main() {
    let cli = Cli::parse();
    let config_path = cli.config.clone().unwrap_or_else(default_config_path);

    // El modo `tray` necesita poseer el hilo principal para el EventLoop nativo de Windows
    if matches!(cli.command, Commands::Tray) {
        init_tracing("info");
        match AppConfig::load(&config_path) {
            Ok(cfg) => {
                if let Err(e) = tray::run_tray(cfg, config_path, default_db_path(), false) {
                    eprintln!("Error: {e}");
                    std::process::exit(1);
                }
            }
            Err(e) => {
                eprintln!("Error cargando configuración: {e}");
                eprintln!("Sugerencia: ejecuta `lapidrive config init` primero.");
                std::process::exit(1);
            }
        }
        return;
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("No se pudo iniciar tokio");

    if let Err(e) = rt.block_on(async_main(cli, config_path)) {
        eprintln!("Error: {e}");
        if let error::LapiError::LoginRequired(account) = &e {
            eprintln!("Iniciá sesión con: lapidrive auth login --account {account}");
        }
        std::process::exit(1);
    }
}

async fn async_main(cli: Cli, config_path: PathBuf) -> Result<()> {
    match cli.command {
        Commands::Config { action } => match action {
            ConfigAction::Init { force } => {
                if config_path.exists() && !force {
                    println!(
                        "El archivo '{}' ya existe. Usa `--force` para sobrescribirlo.",
                        config_path.display()
                    );
                    return Ok(());
                }
                let default_cfg = AppConfig::default();
                default_cfg.save(&config_path)?;
                println!("Configuración creada en: {}", config_path.display());
                println!(
                    "Edita el archivo para configurar tu `client_id`, `local_dir` y reglas de exclusión."
                );
                Ok(())
            }
            ConfigAction::Path => {
                println!("{}", config_path.display());
                Ok(())
            }
            ConfigAction::Edit => {
                if !config_path.exists() {
                    AppConfig::default().save(&config_path)?;
                }
                open::that(&config_path)?;
                Ok(())
            }
            ConfigAction::Validate => {
                let cfg = AppConfig::load(&config_path)?;
                println!(
                    "Configuración válida ({} cuentas configuradas, {} habilitadas).",
                    cfg.accounts.len(),
                    cfg.enabled_accounts().len()
                );
                Ok(())
            }
        },

        Commands::Auth { action } => {
            let cfg = AppConfig::load(&config_path)?;
            init_tracing(&cfg.general.log_level);
            let http = build_http_client()?;

            match action {
                AuthAction::Login {
                    account,
                    device_code,
                } => {
                    let acc = resolve_account(&cfg, account.as_deref())?;
                    let auth = Arc::new(AuthProvider::new(acc.clone(), http.clone()));
                    if device_code {
                        auth.login_device_code().await?;
                    } else {
                        auth.login_pkce().await?;
                    }
                    let graph = GraphClient::new(http, auth);
                    let profile = graph.get_profile().await?;
                    println!(
                        "¡Sesión iniciada correctamente en cuenta '{}' como {} ({})!",
                        acc.name,
                        profile.display_name.unwrap_or_else(|| "Usuario".into()),
                        profile
                            .mail
                            .or(profile.user_principal_name)
                            .unwrap_or_default()
                    );
                }
                AuthAction::Logout { account } => {
                    let acc = resolve_account(&cfg, account.as_deref())?;
                    TokenStore::delete(&acc.name)?;
                    println!("Sesión cerrada para cuenta '{}'.", acc.name);
                }
                AuthAction::Status => {
                    for acc in &cfg.accounts {
                        let status = match TokenStore::load(&acc.name)? {
                            Some(tok) if !tok.is_expired() => "Autenticada (token activo)",
                            Some(_) => "Autenticada (se refrescará automáticamente)",
                            None => "Sin autenticar",
                        };
                        println!(
                            "- {} [{}] -> {}",
                            acc.name,
                            if acc.enabled { "habilitada" } else { "deshabilitada" },
                            status
                        );
                    }
                }
            }
            Ok(())
        }

        Commands::Sync { account, dry_run } => {
            let cfg = AppConfig::load(&config_path)?;
            init_tracing(&cfg.general.log_level);
            let http = build_http_client()?;
            let db_path = default_db_path();

            let targets: Vec<_> = match account {
                Some(name) => vec![cfg.get_account(&name)?.clone()],
                None => cfg.enabled_accounts().into_iter().cloned().collect(),
            };

            for acc in targets {
                let auth = Arc::new(AuthProvider::new(acc.clone(), http.clone()));
                let graph = GraphClient::new(http.clone(), auth);
                let engine = SyncEngine::new(cfg.clone(), acc, graph, db_path.clone());
                let summary = engine.sync_once(dry_run).await?;
                println!(
                    "[{}] ↑{} subidos | ↓{} descargados | ✕L:{} ✕R:{} | ⚠{} conflictos | {} errores",
                    summary.account,
                    summary.uploaded,
                    summary.downloaded,
                    summary.deleted_local,
                    summary.deleted_remote,
                    summary.conflicts,
                    summary.errors
                );
            }
            Ok(())
        }

        Commands::Daemon => {
            let cfg = AppConfig::load(&config_path)?;
            init_tracing(&cfg.general.log_level);
            let (_cmd_tx, cmd_rx) = mpsc::channel::<DaemonCommand>(8);
            let (status_tx, _status_rx) = watch::channel(DaemonStatus::Idle);
            let (progress_tx, _progress_rx) = watch::channel(sync::SyncProgress::default());
            run_daemon(
                cfg,
                config_path,
                default_db_path(),
                cmd_rx,
                status_tx,
                progress_tx,
                ActivityHub::new(),
            )
            .await
        }

        Commands::Ui { port, no_open } => {
            if !config_path.exists() {
                AppConfig::default().save(&config_path)?;
            }
            let cfg = AppConfig::load(&config_path)?;
            init_tracing(&cfg.general.log_level);

            let (cmd_tx, cmd_rx) = mpsc::channel::<DaemonCommand>(16);
            let (status_tx, status_rx) = watch::channel(DaemonStatus::Idle);
            let (progress_tx, progress_rx) = watch::channel(sync::SyncProgress::default());
            let activity = ActivityHub::new();

            let ui_state = ui::UiState::new(
                config_path.clone(),
                default_db_path(),
                cmd_tx,
                status_rx,
                progress_rx,
                activity.clone(),
                None,
            );

            let ui_handle = tokio::spawn(async move {
                if let Err(e) = ui::serve_ui(ui_state, port, None).await {
                    eprintln!("Error en servidor UI: {e}");
                }
            });

            println!("Panel de LapiDrive activo en http://127.0.0.1:{port}");
            if !no_open {
                ui::open_ui_window(port);
            }

            let res = run_daemon(
                cfg,
                config_path,
                default_db_path(),
                cmd_rx,
                status_tx,
                progress_tx,
                activity,
            )
            .await;
            ui_handle.abort();
            res
        }

        Commands::Status => {
            let cfg = AppConfig::load(&config_path)?;
            let db = StateDb::open(&default_db_path())?;
            let http = build_http_client()?;

            println!("Configuración: {}", config_path.display());
            println!("Base de estado: {}\n", default_db_path().display());

            for acc in &cfg.accounts {
                let count = db.count_items(&acc.name)?;
                let last_sync = db
                    .get_last_sync_at(&acc.name)?
                    .and_then(|ts| DateTime::from_timestamp(ts, 0))
                    .map(|dt| dt.with_timezone(&Local).format("%Y-%m-%d %H:%M:%S").to_string())
                    .unwrap_or_else(|| "Nunca".to_string());

                println!(
                    "Cuenta: {} ({})",
                    acc.name,
                    if acc.enabled { "habilitada" } else { "deshabilitada" }
                );
                println!("  Carpeta local : {}", acc.local_dir.display());
                println!("  Ítems en índice: {count}");
                println!("  Última sync   : {last_sync}");

                if TokenStore::load(&acc.name)?.is_some() {
                    let auth = Arc::new(AuthProvider::new(acc.clone(), http.clone()));
                    let graph = GraphClient::new(http.clone(), auth);
                    if let Ok(drive) = graph.get_drive_info().await {
                        if let Some(q) = drive.quota {
                            let used_gb = q.used.unwrap_or(0) as f64 / (1024.0 * 1024.0 * 1024.0);
                            let total_gb = q.total.unwrap_or(0) as f64 / (1024.0 * 1024.0 * 1024.0);
                            println!(
                                "  OneDrive ({}) : {:.2} GB / {:.2} GB usados",
                                drive.drive_type.unwrap_or_else(|| "personal".into()),
                                used_gb,
                                total_gb
                            );
                        }
                    }
                } else {
                    println!("  Autenticación : No autenticado");
                }
                println!();
            }
            Ok(())
        }

        Commands::Ls { path, account } => {
            let cfg = AppConfig::load(&config_path)?;
            let acc = resolve_account(&cfg, account.as_deref())?;
            let http = build_http_client()?;
            let auth = Arc::new(AuthProvider::new(acc.clone(), http.clone()));
            let graph = GraphClient::new(http, auth);

            let items = graph.list_children(&path).await?;
            for item in items {
                let kind = if item.is_dir() { "DIR " } else { "FILE" };
                println!("{kind}  {:>10}  {}", format_bytes(item.size), item.name);
            }
            Ok(())
        }

        Commands::Reset { account } => {
            let cfg = AppConfig::load(&config_path)?;
            let db = StateDb::open(&default_db_path())?;
            match account {
                Some(name) => {
                    db.reset_account(&name)?;
                    println!("Estado local reiniciado para cuenta '{name}'.");
                }
                None => {
                    for acc in &cfg.accounts {
                        db.reset_account(&acc.name)?;
                    }
                    println!("Estado local reiniciado para todas las cuentas.");
                }
            }
            Ok(())
        }

        Commands::Tray => unreachable!(),
    }
}

fn resolve_account<'a>(
    cfg: &'a AppConfig,
    name: Option<&str>,
) -> Result<&'a config::AccountConfig> {
    match name {
        Some(n) => cfg.get_account(n),
        None => cfg.accounts.first().ok_or_else(|| {
            error::LapiError::Config("No hay ninguna cuenta definida en config.toml".into())
        }),
    }
}

fn build_http_client() -> Result<Client> {
    Ok(Client::builder()
        .user_agent("LapiDrive/0.1.0")
        .timeout(Duration::from_secs(120))
        .build()?)
}

fn init_tracing(level: &str) {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(level));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .try_init();
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}
