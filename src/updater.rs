use crate::error::{LapiError, Result};
use chrono::Utc;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const GITHUB_LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/GonzaCass/LapiDrive/releases/latest";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub release_url: Option<String>,
    pub release_notes: Option<String>,
    pub download_url: Option<String>,
    pub asset_name: Option<String>,
    pub asset_size: Option<u64>,
    pub checked_at: i64,
    pub error: Option<String>,
}

impl UpdateInfo {
    pub fn unchecked() -> Self {
        Self {
            current_version: CURRENT_VERSION.to_string(),
            latest_version: None,
            update_available: false,
            release_url: None,
            release_notes: None,
            download_url: None,
            asset_name: None,
            asset_size: None,
            checked_at: 0,
            error: None,
        }
    }
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    html_url: String,
    body: Option<String>,
    draft: Option<bool>,
    prerelease: Option<bool>,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
    size: u64,
}

/// Parsea una versión semver básica (`v0.2.0`, `0.2.0`, `v1.2.3-beta`) a `(major, minor, patch)`.
pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

/// Devuelve `true` si `latest` es estrictamente mayor que `current`.
pub fn is_newer_version(latest: &str, current: &str) -> bool {
    match (parse_semver(latest), parse_semver(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

fn build_http_client() -> Result<Client> {
    Client::builder()
        .user_agent(format!("LapiDrive/{CURRENT_VERSION}"))
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| LapiError::Sync(format!("Error creando cliente HTTP para updates: {e}")))
}

/// Consulta GitHub Releases para verificar si existe una versión estable más nueva.
pub async fn check_for_updates() -> UpdateInfo {
    let now = Utc::now().timestamp();
    let client = match build_http_client() {
        Ok(c) => c,
        Err(e) => {
            return UpdateInfo {
                checked_at: now,
                error: Some(e.to_string()),
                ..UpdateInfo::unchecked()
            };
        }
    };

    let resp = match client
        .get(GITHUB_LATEST_RELEASE_URL)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return UpdateInfo {
                checked_at: now,
                error: Some(format!("No se pudo contactar con GitHub: {e}")),
                ..UpdateInfo::unchecked()
            };
        }
    };

    if !resp.status().is_success() {
        return UpdateInfo {
            checked_at: now,
            error: Some(format!("GitHub respondió HTTP {}", resp.status().as_u16())),
            ..UpdateInfo::unchecked()
        };
    }

    let release: GithubRelease = match resp.json().await {
        Ok(r) => r,
        Err(e) => {
            return UpdateInfo {
                checked_at: now,
                error: Some(format!("Respuesta inválida de GitHub: {e}")),
                ..UpdateInfo::unchecked()
            };
        }
    };

    if release.draft.unwrap_or(false) || release.prerelease.unwrap_or(false) {
        return UpdateInfo {
            checked_at: now,
            ..UpdateInfo::unchecked()
        };
    }

    let exe_asset = release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("LapiDrive-UI.exe"))
        .or_else(|| {
            release
                .assets
                .iter()
                .find(|a| a.name.to_ascii_lowercase().ends_with(".exe"))
        });

    let latest_clean = release.tag_name.trim_start_matches(['v', 'V']).to_string();
    let update_available =
        is_newer_version(&latest_clean, CURRENT_VERSION) && exe_asset.is_some();

    UpdateInfo {
        current_version: CURRENT_VERSION.to_string(),
        latest_version: Some(latest_clean),
        update_available,
        release_url: Some(release.html_url),
        release_notes: release.body.map(|b| b.trim().to_string()),
        download_url: exe_asset.map(|a| a.browser_download_url.clone()),
        asset_name: exe_asset.map(|a| a.name.clone()),
        asset_size: exe_asset.map(|a| a.size),
        checked_at: now,
        error: None,
    }
}

/// Descarga el nuevo ejecutable y lanza un script desacoplado que reemplaza el `.exe` actual y reinicia LapiDrive.
pub async fn download_and_apply_update(download_url: &str) -> Result<PathBuf> {
    if !download_url.starts_with("https://github.com/GonzaCass/LapiDrive/")
        && !download_url.starts_with("https://objects.githubusercontent.com/")
    {
        return Err(LapiError::Sync(
            "URL de descarga no permitida para actualización automática.".to_string(),
        ));
    }

    let current_exe = std::env::current_exe()
        .map_err(|e| LapiError::Sync(format!("No se pudo ubicar el ejecutable actual: {e}")))?;

    let staged_exe = current_exe.with_extension("exe.new");

    let client = Client::builder()
        .user_agent(format!("LapiDrive/{CURRENT_VERSION}"))
        .timeout(Duration::from_secs(180))
        .build()
        .map_err(|e| LapiError::Sync(format!("Error creando cliente HTTP: {e}")))?;

    let mut resp = client
        .get(download_url)
        .send()
        .await
        .map_err(|e| LapiError::Sync(format!("Error descargando actualización: {e}")))?;

    if !resp.status().is_success() {
        return Err(LapiError::Sync(format!(
            "Error HTTP {} al descargar la actualización",
            resp.status().as_u16()
        )));
    }

    let mut file = tokio::fs::File::create(&staged_exe).await.map_err(|e| {
        LapiError::Sync(format!(
            "No se pudo crear el archivo temporal {}: {e}",
            staged_exe.display()
        ))
    })?;

    let mut total_bytes: u64 = 0;
    let mut header = [0u8; 2];
    let mut header_filled = 0usize;

    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| LapiError::Sync(format!("Error leyendo descarga de actualización: {e}")))?
    {
        if header_filled < 2 {
            let take = (2 - header_filled).min(chunk.len());
            header[header_filled..header_filled + take].copy_from_slice(&chunk[..take]);
            header_filled += take;
        }
        file.write_all(&chunk)
            .await
            .map_err(|e| LapiError::Sync(format!("Error escribiendo actualización: {e}")))?;
        total_bytes += chunk.len() as u64;
    }
    file.flush()
        .await
        .map_err(|e| LapiError::Sync(format!("Error cerrando archivo de actualización: {e}")))?;
    drop(file);

    // Validación básica de integridad: ejecutable Windows PE ("MZ") y tamaño mínimo razonable
    if header != *b"MZ" || total_bytes < 512_000 {
        let _ = std::fs::remove_file(&staged_exe);
        return Err(LapiError::Sync(
            "El archivo descargado no parece un ejecutable válido de LapiDrive.".to_string(),
        ));
    }

    spawn_windows_swap_script(&current_exe, &staged_exe)?;
    Ok(staged_exe)
}

#[cfg(windows)]
fn spawn_windows_swap_script(current_exe: &std::path::Path, staged_exe: &std::path::Path) -> Result<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let pid = std::process::id();
    let script_path = std::env::temp_dir().join(format!("lapidrive_update_{pid}.cmd"));
    let cur = current_exe.to_string_lossy();
    let new = staged_exe.to_string_lossy();

    let script = format!(
        "@echo off\r\n\
         set \"CUR={cur}\"\r\n\
         set \"NEW={new}\"\r\n\
         for /L %%i in (1,1,40) do (\r\n\
           tasklist /FI \"PID eq {pid}\" 2>NUL | find \"{pid}\" >NUL\r\n\
           if errorlevel 1 goto swap\r\n\
           ping -n 2 127.0.0.1 >NUL\r\n\
         )\r\n\
         :swap\r\n\
         for /L %%i in (1,1,15) do (\r\n\
           move /Y \"%NEW%\" \"%CUR%\" >NUL 2>&1\r\n\
           if not errorlevel 1 goto launch\r\n\
           ping -n 2 127.0.0.1 >NUL\r\n\
         )\r\n\
         :launch\r\n\
         start \"\" \"%CUR%\"\r\n\
         del \"%~f0\" >NUL 2>&1\r\n"
    );

    std::fs::write(&script_path, script)
        .map_err(|e| LapiError::Sync(format!("No se pudo crear el script de actualización: {e}")))?;

    std::process::Command::new("cmd.exe")
        .args(["/C", &script_path.to_string_lossy()])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| LapiError::Sync(format!("No se pudo lanzar el actualizador: {e}")))?;

    Ok(())
}

#[cfg(not(windows))]
fn spawn_windows_swap_script(_current_exe: &std::path::Path, _staged_exe: &std::path::Path) -> Result<()> {
    Err(LapiError::Sync(
        "La auto-actualización en caliente solo está soportada en Windows.".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_versions_correctly() {
        assert_eq!(parse_semver("v0.2.0"), Some((0, 2, 0)));
        assert_eq!(parse_semver("1.10.3-rc1"), Some((1, 10, 3)));
        assert!(is_newer_version("v0.2.1", "0.2.0"));
        assert!(is_newer_version("1.0.0", "0.9.9"));
        assert!(!is_newer_version("0.2.0", "0.2.0"));
        assert!(!is_newer_version("0.1.9", "0.2.0"));
    }
}
