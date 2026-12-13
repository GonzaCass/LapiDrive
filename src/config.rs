use crate::error::{LapiError, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Client ID público oficial de Microsoft Graph Command Line Tools (soporta Personal y M365 sin registro en Azure).
pub const DEFAULT_PUBLIC_CLIENT_ID: &str = "14d82eec-204b-4c2f-b7e8-296a70dab67e";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub general: GeneralConfig,
    #[serde(default)]
    pub sync: SyncConfig,
    #[serde(default)]
    pub filters: FilterConfig,
    #[serde(default)]
    pub accounts: Vec<AccountConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeneralConfig {
    #[serde(default = "default_poll_interval")]
    pub poll_interval_secs: u64,
    #[serde(default = "default_debounce_ms")]
    pub debounce_ms: u64,
    #[serde(default = "default_max_concurrent")]
    pub max_concurrent_transfers: usize,
    #[serde(default = "default_log_level")]
    pub log_level: String,
    #[serde(default = "default_true")]
    pub verify_hashes: bool,
    /// Pausar sincronización automática cuando el equipo funciona con batería
    #[serde(default)]
    pub pause_on_battery: bool,
    /// Límite máximo de subida en KB/s (0 = sin límite)
    #[serde(default)]
    pub max_upload_kbps: u64,
    /// Límite máximo de bajada en KB/s (0 = sin límite)
    #[serde(default)]
    pub max_download_kbps: u64,
    /// Buscar actualizaciones automáticamente en segundo plano desde GitHub Releases
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ConflictPolicy {
    #[default]
    RenameLocal,
    LocalWins,
    RemoteWins,
    Skip,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncConfig {
    #[serde(default)]
    pub conflict_policy: ConflictPolicy,
    /// Si es `false` (por defecto), los archivos que solo existen en la nube se indexan como
    /// `On-Cloud` y NO se descargan automáticamente (solo bajo demanda desde el Explorador).
    #[serde(default)]
    pub auto_download_new_remote: bool,
    /// Mover archivos eliminados remotamente a la Papelera de reciclaje de Windows en vez de borrarlos definitivamente.
    #[serde(default = "default_true")]
    pub use_recycle_bin: bool,
    /// Habilitar integración nativa con el Explorador de Windows (Cloud Filter API / iconos de estado y Files On-Demand)
    #[serde(default)]
    pub cloud_filter_enabled: bool,
    #[serde(default = "default_chunk_threshold_mb")]
    pub chunked_upload_threshold_mb: u64,
    #[serde(default = "default_chunk_size_kb")]
    pub chunk_size_kb: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilterConfig {
    /// Tamaño máximo de archivo en MB (0 = sin límite)
    #[serde(default)]
    pub max_file_size_mb: u64,
    #[serde(default = "default_true")]
    pub ignore_hidden: bool,
    #[serde(default = "default_true")]
    pub respect_ignore_files: bool,
    #[serde(default = "default_exclude_patterns")]
    pub exclude_patterns: Vec<String>,
    #[serde(default = "default_exclude_extensions")]
    pub exclude_extensions: Vec<String>,
    #[serde(default)]
    pub include_extensions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountConfig {
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub client_id: String,
    #[serde(default = "default_tenant")]
    pub tenant: String,
    pub local_dir: PathBuf,
    #[serde(default)]
    pub remote_root: String,
    #[serde(default)]
    pub selective_folders: Vec<String>,
    #[serde(default)]
    pub extra_exclude_patterns: Vec<String>,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            poll_interval_secs: default_poll_interval(),
            debounce_ms: default_debounce_ms(),
            max_concurrent_transfers: default_max_concurrent(),
            log_level: default_log_level(),
            verify_hashes: true,
            pause_on_battery: false,
            max_upload_kbps: 0,
            max_download_kbps: 0,
            auto_check_updates: true,
        }
    }
}

impl Default for SyncConfig {
    fn default() -> Self {
        Self {
            conflict_policy: ConflictPolicy::RenameLocal,
            auto_download_new_remote: false,
            use_recycle_bin: true,
            cloud_filter_enabled: false,
            chunked_upload_threshold_mb: default_chunk_threshold_mb(),
            chunk_size_kb: default_chunk_size_kb(),
        }
    }
}

impl Default for FilterConfig {
    fn default() -> Self {
        Self {
            max_file_size_mb: 0,
            ignore_hidden: true,
            respect_ignore_files: true,
            exclude_patterns: default_exclude_patterns(),
            exclude_extensions: default_exclude_extensions(),
            include_extensions: Vec::new(),
        }
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            general: GeneralConfig::default(),
            sync: SyncConfig::default(),
            filters: FilterConfig::default(),
            accounts: vec![AccountConfig {
                name: "personal".to_string(),
                enabled: true,
                client_id: DEFAULT_PUBLIC_CLIENT_ID.to_string(),
                tenant: "common".to_string(),
                local_dir: default_sync_dir().join("Personal"),
                remote_root: String::new(),
                selective_folders: Vec::new(),
                extra_exclude_patterns: Vec::new(),
            }],
        }
    }
}

impl AppConfig {
    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path).map_err(|e| {
            LapiError::Config(format!(
                "No se pudo leer el archivo de configuración '{}': {e}",
                path.display()
            ))
        })?;
        let cfg: AppConfig = toml::from_str(&raw)
            .map_err(|e| LapiError::Config(format!("TOML inválido en '{}': {e}", path.display())))?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let content = toml::to_string_pretty(self)
            .map_err(|e| LapiError::Config(format!("Error serializando configuración: {e}")))?;
        std::fs::write(path, content)?;
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        if self.general.max_concurrent_transfers == 0 {
            return Err(LapiError::Config(
                "general.max_concurrent_transfers debe ser mayor a 0".into(),
            ));
        }
        if self.sync.chunk_size_kb == 0 || self.sync.chunk_size_kb % 320 != 0 {
            return Err(LapiError::Config(
                "sync.chunk_size_kb debe ser un múltiplo de 320 KB (requisito de Microsoft Graph)"
                    .into(),
            ));
        }
        let mut names = std::collections::HashSet::new();
        for acc in &self.accounts {
            if acc.name.trim().is_empty() {
                return Err(LapiError::Config(
                    "Cada cuenta debe tener un `name` no vacío".into(),
                ));
            }
            if !names.insert(&acc.name) {
                return Err(LapiError::Config(format!(
                    "Nombre de cuenta duplicado: '{}'",
                    acc.name
                )));
            }
        }
        Ok(())
    }

    pub fn get_account(&self, name: &str) -> Result<&AccountConfig> {
        self.accounts
            .iter()
            .find(|a| a.name == name)
            .ok_or_else(|| LapiError::Config(format!("Cuenta '{name}' no encontrada en config.toml")))
    }

    pub fn enabled_accounts(&self) -> Vec<&AccountConfig> {
        self.accounts.iter().filter(|a| a.enabled).collect()
    }
}

pub fn app_dirs() -> ProjectDirs {
    ProjectDirs::from("dev", "LapiDrive", "LapiDrive")
        .expect("No se pudieron determinar los directorios del sistema")
}

pub fn default_config_path() -> PathBuf {
    app_dirs().config_dir().join("config.toml")
}

pub fn default_data_dir() -> PathBuf {
    app_dirs().data_local_dir().to_path_buf()
}

pub fn default_db_path() -> PathBuf {
    default_data_dir().join("state.db")
}

pub fn default_sync_dir() -> PathBuf {
    directories::UserDirs::new()
        .map(|u| u.home_dir().join("LapiDrive"))
        .unwrap_or_else(|| PathBuf::from("LapiDrive"))
}

fn default_poll_interval() -> u64 {
    60
}
fn default_debounce_ms() -> u64 {
    1500
}
fn default_max_concurrent() -> usize {
    4
}
fn default_log_level() -> String {
    "info".to_string()
}
fn default_true() -> bool {
    true
}
fn default_chunk_threshold_mb() -> u64 {
    4
}
fn default_chunk_size_kb() -> usize {
    3200
}
fn default_tenant() -> String {
    "common".to_string()
}

fn default_exclude_patterns() -> Vec<String> {
    vec![
        "node_modules/**".into(),
        "target/**".into(),
        ".git/**".into(),
        "__pycache__/**".into(),
        "*.tmp".into(),
        "*.bak".into(),
        "~$*".into(),
        "Thumbs.db".into(),
        "desktop.ini".into(),
        ".DS_Store".into(),
    ]
}

fn default_exclude_extensions() -> Vec<String> {
    vec!["tmp".into(), "crdownload".into(), "part".into()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_valid() {
        let cfg = AppConfig::default();
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn invalid_chunk_size_rejected() {
        let mut cfg = AppConfig::default();
        cfg.sync.chunk_size_kb = 500;
        assert!(cfg.validate().is_err());
    }
}
