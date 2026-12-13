use crate::config::default_data_dir;
use crate::error::{LapiError, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tracing::warn;

const SERVICE_NAME: &str = "LapiDrive";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredToken {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at: DateTime<Utc>,
    pub scope: Option<String>,
}

impl StoredToken {
    pub fn is_expired(&self) -> bool {
        // Refrescar con 2 minutos de margen
        Utc::now() + chrono::Duration::seconds(120) >= self.expires_at
    }
}

/// Almacena tokens en Windows Credential Manager (via `keyring`) con fallback a archivo local.
pub struct TokenStore;

impl TokenStore {
    fn fallback_path(account: &str) -> PathBuf {
        default_data_dir().join("tokens").join(format!("{account}.json"))
    }

    pub fn save(account: &str, token: &StoredToken) -> Result<()> {
        let payload = serde_json::to_string(token)?;
        match keyring::Entry::new(SERVICE_NAME, account) {
            Ok(entry) => {
                if let Err(e) = entry.set_password(&payload) {
                    warn!(
                        "No se pudo guardar el token en Windows Credential Manager ({e}); usando almacenamiento local."
                    );
                    Self::save_fallback(account, &payload)?;
                }
            }
            Err(e) => {
                warn!("Keyring no disponible ({e}); usando almacenamiento local.");
                Self::save_fallback(account, &payload)?;
            }
        }
        Ok(())
    }

    pub fn load(account: &str) -> Result<Option<StoredToken>> {
        if let Ok(entry) = keyring::Entry::new(SERVICE_NAME, account) {
            match entry.get_password() {
                Ok(raw) => {
                    let tok: StoredToken = serde_json::from_str(&raw)?;
                    return Ok(Some(tok));
                }
                Err(keyring::Error::NoEntry) => {}
                Err(e) => {
                    warn!("Error leyendo Windows Credential Manager ({e}); probando fallback local.");
                }
            }
        }

        let path = Self::fallback_path(account);
        if path.exists() {
            let raw = std::fs::read_to_string(&path)?;
            let tok: StoredToken = serde_json::from_str(&raw)?;
            return Ok(Some(tok));
        }
        Ok(None)
    }

    pub fn delete(account: &str) -> Result<()> {
        if let Ok(entry) = keyring::Entry::new(SERVICE_NAME, account) {
            let _ = entry.delete_credential();
        }
        let path = Self::fallback_path(account);
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        Ok(())
    }

    fn save_fallback(account: &str, payload: &str) -> Result<()> {
        let path = Self::fallback_path(account);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, payload).map_err(|e| {
            LapiError::Auth(format!("No se pudo escribir token fallback en '{}': {e}", path.display()))
        })?;
        Ok(())
    }
}
