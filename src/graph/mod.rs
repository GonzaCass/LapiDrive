pub mod models;
pub mod transfer;

use crate::auth::AuthProvider;
use crate::error::{LapiError, Result};
use models::{DriveInfo, DriveItem, DriveItemList, UserProfile};
use reqwest::{Client, Method, Response, StatusCode};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tracing::{debug, warn};

pub const GRAPH_BASE: &str = "https://graph.microsoft.com/v1.0";
const MAX_RETRIES: u32 = 5;

/// Cliente asíncrono de Microsoft Graph API con reintentos automáticos ante 429/5xx.
#[derive(Clone)]
pub struct GraphClient {
    pub(crate) http: Client,
    pub(crate) auth: Arc<AuthProvider>,
}

impl GraphClient {
    pub fn new(http: Client, auth: Arc<AuthProvider>) -> Self {
        Self { http, auth }
    }

    pub async fn send_with_retry<F>(&self, mut build: F) -> Result<Response>
    where
        F: FnMut(&Client, &str) -> reqwest::RequestBuilder,
    {
        let mut attempt = 0u32;
        loop {
            let token = self.auth.get_access_token().await?;
            let resp = build(&self.http, &token).send().await?;
            let status = resp.status();

            if status.is_success() {
                return Ok(resp);
            }

            if status == StatusCode::TOO_MANY_REQUESTS || status == StatusCode::SERVICE_UNAVAILABLE {
                attempt += 1;
                let retry_after = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or_else(|| 2u64.pow(attempt.min(5)));

                if attempt > MAX_RETRIES {
                    return Err(LapiError::RateLimited {
                        retry_after_secs: retry_after,
                    });
                }
                warn!(
                    "Graph API respondió {} (intento {}/{}), esperando {}s...",
                    status, attempt, MAX_RETRIES, retry_after
                );
                tokio::time::sleep(Duration::from_secs(retry_after)).await;
                continue;
            }

            if status.is_server_error() && attempt < MAX_RETRIES {
                attempt += 1;
                let backoff = 2u64.pow(attempt.min(4));
                warn!(
                    "Graph API error de servidor {} (intento {}/{}), reintentando en {}s...",
                    status, attempt, MAX_RETRIES, backoff
                );
                tokio::time::sleep(Duration::from_secs(backoff)).await;
                continue;
            }

            let code = status.as_u16();
            let raw = resp.text().await.unwrap_or_default();
            let message = serde_json::from_str::<serde_json::Value>(&raw)
                .ok()
                .and_then(|v| {
                    let c = v.pointer("/error/code").and_then(|x| x.as_str());
                    let m = v.pointer("/error/message").and_then(|x| x.as_str());
                    match (c, m) {
                        (Some(c), Some(m)) => Some(format!("{c}: {m}")),
                        (None, Some(m)) => Some(m.to_string()),
                        _ => None,
                    }
                })
                .unwrap_or(raw);
            return Err(LapiError::GraphApi {
                status: code,
                message,
            });
        }
    }

    pub async fn get_profile(&self) -> Result<UserProfile> {
        let url = format!("{GRAPH_BASE}/me");
        let resp = self
            .send_with_retry(|c, tok| c.request(Method::GET, &url).bearer_auth(tok))
            .await?;
        Ok(resp.json().await?)
    }

    pub async fn get_drive_info(&self) -> Result<DriveInfo> {
        let url = format!("{GRAPH_BASE}/me/drive");
        let resp = self
            .send_with_retry(|c, tok| c.request(Method::GET, &url).bearer_auth(tok))
            .await?;
        Ok(resp.json().await?)
    }

    /// Lista los hijos directos de una ruta remota (vacío = raíz).
    pub async fn list_children(&self, remote_path: &str) -> Result<Vec<DriveItem>> {
        let trimmed = remote_path.trim_matches('/');
        let mut next_url = if trimmed.is_empty() {
            format!("{GRAPH_BASE}/me/drive/root/children")
        } else {
            let encoded = encode_graph_path(trimmed);
            format!("{GRAPH_BASE}/me/drive/root:/{encoded}:/children")
        };

        let mut items = Vec::new();
        loop {
            let url = next_url.clone();
            let resp = self
                .send_with_retry(|c, tok| c.get(&url).bearer_auth(tok))
                .await?;
            let page: DriveItemList = resp.json().await?;
            items.extend(page.value);
            match page.next_link {
                Some(n) => next_url = n,
                None => break,
            }
        }
        Ok(items)
    }

    /// Consulta todos los cambios remotos usando el endpoint `/delta` de Microsoft Graph.
    /// Devuelve `(items_cambiados, nuevo_delta_link)`.
    pub async fn fetch_delta<F>(
        &self,
        delta_link: Option<&str>,
        remote_root: &str,
        mut on_page: F,
    ) -> Result<(Vec<DriveItem>, Option<String>)>
    where
        F: FnMut(usize),
    {
        let mut next_url = match delta_link {
            Some(link) => link.to_string(),
            None => {
                let trimmed = remote_root.trim_matches('/');
                if trimmed.is_empty() {
                    format!("{GRAPH_BASE}/me/drive/root/delta")
                } else {
                    let encoded = encode_graph_path(trimmed);
                    format!("{GRAPH_BASE}/me/drive/root:/{encoded}:/delta")
                }
            }
        };

        let mut all_items = Vec::new();
        let mut final_delta_link = None;

        loop {
            let url = next_url.clone();
            debug!("Consultando delta: {url}");
            let resp = self
                .send_with_retry(|c, tok| c.get(&url).bearer_auth(tok))
                .await?;
            let page: DriveItemList = resp.json().await?;
            all_items.extend(page.value);
            on_page(all_items.len());

            if let Some(dl) = page.delta_link {
                final_delta_link = Some(dl);
                break;
            }
            match page.next_link {
                Some(nl) => next_url = nl,
                None => break,
            }
        }

        Ok((all_items, final_delta_link))
    }

    /// Crea una carpeta remota dado un path relativo.
    /// Nota: OneDrive Personal rechaza `conflictBehavior = "replace"` en carpetas,
    /// por eso usamos `"fail"` y si ya existe (409) devolvemos el ítem existente.
    pub async fn create_folder_by_path(&self, remote_path: &str) -> Result<DriveItem> {
        let clean = remote_path.trim_matches('/');
        let (parent_url, name) = match clean.rsplit_once('/') {
            Some((parent, name)) => {
                let enc = encode_graph_path(parent);
                (format!("{GRAPH_BASE}/me/drive/root:/{enc}:/children"), name)
            }
            None => (format!("{GRAPH_BASE}/me/drive/root/children"), clean),
        };

        let body = json!({
            "name": name,
            "folder": {},
            "@microsoft.graph.conflictBehavior": "fail"
        });

        match self
            .send_with_retry(|c, tok| c.post(&parent_url).bearer_auth(tok).json(&body))
            .await
        {
            Ok(resp) => Ok(resp.json().await?),
            Err(LapiError::GraphApi { status: 409, .. }) => {
                let encoded = encode_graph_path(clean);
                let get_url = format!("{GRAPH_BASE}/me/drive/root:/{encoded}");
                let resp = self
                    .send_with_retry(|c, tok| c.get(&get_url).bearer_auth(tok))
                    .await?;
                Ok(resp.json().await?)
            }
            Err(e) => Err(e),
        }
    }

    /// Elimina un elemento remoto (lo mueve a la papelera de OneDrive) por su ID.
    pub async fn delete_item(&self, item_id: &str) -> Result<()> {
        let url = format!("{GRAPH_BASE}/me/drive/items/{item_id}");
        self.send_with_retry(|c, tok| c.delete(&url).bearer_auth(tok))
            .await?;
        Ok(())
    }

    /// Crea un enlace para compartir (solo lectura o editable) de un archivo/carpeta en OneDrive.
    pub async fn create_share_link(&self, item_id: &str, edit: bool) -> Result<String> {
        let url = format!("{GRAPH_BASE}/me/drive/items/{item_id}/createLink");
        let body = json!({
            "type": if edit { "edit" } else { "view" },
            "scope": "anonymous"
        });
        let resp = self
            .send_with_retry(|c, tok| c.post(&url).bearer_auth(tok).json(&body))
            .await?;
        let val: serde_json::Value = resp.json().await?;
        val.pointer("/link/webUrl")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| LapiError::Sync("OneDrive no devolvió una URL de enlace compartido".into()))
    }

    /// Lista el historial de versiones de un archivo en OneDrive.
    pub async fn list_versions(&self, item_id: &str) -> Result<Vec<serde_json::Value>> {
        let url = format!("{GRAPH_BASE}/me/drive/items/{item_id}/versions");
        let resp = self
            .send_with_retry(|c, tok| c.get(&url).bearer_auth(tok))
            .await?;
        let val: serde_json::Value = resp.json().await?;
        Ok(val
            .get("value")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default())
    }

    /// Restaura una versión anterior de un archivo en OneDrive.
    pub async fn restore_version(&self, item_id: &str, version_id: &str) -> Result<()> {
        let url = format!("{GRAPH_BASE}/me/drive/items/{item_id}/versions/{version_id}/restoreVersion");
        self.send_with_retry(|c, tok| c.post(&url).bearer_auth(tok))
            .await?;
        Ok(())
    }
}

/// Codifica cada segmento de una ruta para URLs de Microsoft Graph `/root:/...:/`.
pub fn encode_graph_path(path: &str) -> String {
    path.trim_matches('/')
        .split('/')
        .map(|seg| url::form_urlencoded::byte_serialize(seg.as_bytes()).collect::<String>())
        .collect::<Vec<_>>()
        .join("/")
        .replace('+', "%20")
}
