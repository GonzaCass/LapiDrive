use crate::error::{LapiError, Result};
use notify::RecursiveMode;
use notify_debouncer_mini::{new_debouncer, DebouncedEventKind, Debouncer};
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::mpsc;
use tracing::{debug, warn};

/// Mantiene activo el observador del sistema de archivos para una cuenta.
pub struct FolderWatcher {
    _debouncer: Debouncer<notify::RecommendedWatcher>,
}

impl FolderWatcher {
    pub fn start(
        account_name: String,
        local_dir: PathBuf,
        debounce_ms: u64,
        tx: mpsc::Sender<String>,
    ) -> Result<Self> {
        std::fs::create_dir_all(&local_dir)?;

        let acc = account_name.clone();
        let mut debouncer = new_debouncer(
            Duration::from_millis(debounce_ms),
            move |res: std::result::Result<Vec<notify_debouncer_mini::DebouncedEvent>, notify::Error>| {
                match res {
                    Ok(events) => {
                        let relevant = events
                            .iter()
                            .any(|e| matches!(e.kind, DebouncedEventKind::Any));
                        if relevant {
                            debug!("[{acc}] Cambio local detectado ({} eventos)", events.len());
                            let _ = tx.try_send(acc.clone());
                        }
                    }
                    Err(e) => {
                        warn!("[{acc}] Error en file watcher: {e}");
                    }
                }
            },
        )
        .map_err(|e| LapiError::Sync(format!("No se pudo iniciar watcher: {e}")))?;

        debouncer
            .watcher()
            .watch(&local_dir, RecursiveMode::Recursive)
            .map_err(|e| {
                LapiError::Sync(format!(
                    "No se pudo vigilar el directorio '{}': {e}",
                    local_dir.display()
                ))
            })?;

        Ok(Self {
            _debouncer: debouncer,
        })
    }
}
