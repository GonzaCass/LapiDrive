use thiserror::Error;

pub type Result<T> = std::result::Result<T, LapiError>;

#[derive(Debug, Error)]
pub enum LapiError {
    #[error("Error de configuración: {0}")]
    Config(String),

    #[error("Error de autenticación: {0}")]
    Auth(String),

    /// La cuenta nunca inició sesión, la cerró o le venció: falta un paso del usuario, no es una falla.
    #[error("Falta iniciar sesión en la cuenta '{0}'")]
    LoginRequired(String),

    #[error("Error de Microsoft Graph API ({status}): {message}")]
    GraphApi { status: u16, message: String },

    #[error("Límite de peticiones alcanzado (429), reintentar en {retry_after_secs}s")]
    RateLimited { retry_after_secs: u64 },

    #[error("Error de red: {0}")]
    Http(#[from] reqwest::Error),

    #[error("Error de E/S: {0}")]
    Io(#[from] std::io::Error),

    #[error("Error de base de datos local: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("Error de serialización JSON: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Error de patrón glob: {0}")]
    Glob(#[from] globset::Error),

    #[error("Error de sincronización: {0}")]
    Sync(String),

    #[error("Error de sistema de bandeja: {0}")]
    Tray(String),
}
