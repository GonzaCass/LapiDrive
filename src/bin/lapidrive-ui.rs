#![windows_subsystem = "windows"]

use lapidrive::config::{default_config_path, default_db_path, AppConfig};
use lapidrive::filter::normalize_rel_path;
use lapidrive::onedrive_detect::{detect_official_onedrive, to_lapidrive_account};
use lapidrive::state::StateDb;
use lapidrive::tray::run_tray;
use lapidrive::ui::DEFAULT_UI_PORT;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

/// Le manda una acción al LapiDrive que ya está abierto. Devuelve `false` si no hay ninguno.
/// Espera la respuesta: si se corta la conexión antes, el servidor descarta el pedido.
fn notify_running(path: &str) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], DEFAULT_UI_PORT));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(250)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{DEFAULT_UI_PORT}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(req.as_bytes()).is_ok() {
        let _ = stream.read(&mut [0u8; 512]);
    }
    true
}

fn handle_context_menu_action(flag: &str, target: &str) {
    let config_path = default_config_path();
    let Ok(mut cfg) = AppConfig::load(&config_path) else {
        return;
    };
    let target_path = PathBuf::from(target);
    let is_dir = target_path.is_dir();

    for acc in &mut cfg.accounts {
        if let Ok(rel) = target_path.strip_prefix(&acc.local_dir) {
            let norm = normalize_rel_path(&rel.to_string_lossy());
            if norm.is_empty() {
                return;
            }
            if flag == "--exclude" {
                let pats = if is_dir {
                    vec![format!("/{norm}"), format!("/{norm}/**")]
                } else {
                    vec![format!("/{norm}")]
                };
                for p in pats {
                    if !acc.extra_exclude_patterns.contains(&p) {
                        acc.extra_exclude_patterns.push(p);
                    }
                }
                let _ = cfg.save(&config_path);
            } else if flag == "--free-space" && !is_dir {
                if let Ok(db) = StateDb::open(&default_db_path()) {
                    if let Ok(Some(mut item)) = db.get_item(&acc.name, &norm) {
                        item.local_present = false;
                        item.local_mtime = 0;
                        if db.upsert_item(&item).is_ok() && target_path.exists() {
                            let _ = std::fs::remove_file(&target_path);
                        }
                    }
                }
            }
            // Si LapiDrive está corriendo, recargar configuración en caliente
            notify_running("/api/action/reload");
            return;
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();

    // Acciones rápidas del menú contextual del Explorador de Windows (sin abrir ventana)
    if args.len() >= 3 && (args[1] == "--exclude" || args[1] == "--free-space") {
        handle_context_menu_action(&args[1], &args[2]);
        return;
    }

    let start_minimized = args.iter().any(|a| a == "--minimized");

    // Si LapiDrive ya está corriendo, pedirle a la instancia existente que muestre su ventana nativa y salir.
    if start_minimized {
        let addr = SocketAddr::from(([127, 0, 0, 1], DEFAULT_UI_PORT));
        if TcpStream::connect_timeout(&addr, Duration::from_millis(250)).is_ok() {
            return;
        }
    } else if notify_running("/api/window/show") {
        return;
    }

    let config_path = default_config_path();
    if !config_path.exists() {
        let mut cfg = AppConfig::default();
        let detected = detect_official_onedrive();
        if !detected.accounts.is_empty() {
            cfg.accounts = detected
                .accounts
                .iter()
                .map(|d| to_lapidrive_account(d, None))
                .collect();
        }
        let _ = cfg.save(&config_path);
    }

    let cfg = AppConfig::load(&config_path).unwrap_or_default();
    let _ = run_tray(cfg, config_path, default_db_path(), !start_minimized);
}
