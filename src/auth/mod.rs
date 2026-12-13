pub mod token_store;

use crate::config::AccountConfig;
use crate::error::{LapiError, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{Duration, Utc};
use rand::RngCore;
use reqwest::Client;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use token_store::{StoredToken, TokenStore};
use tracing::info;
use url::Url;

const DEFAULT_SCOPES: &str = "Files.ReadWrite.All offline_access User.Read";
const REDIRECT_PORT: u16 = 53682;
const REDIRECT_URI: &str = "http://localhost:53682";

#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: i64,
    scope: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OAuthErrorResponse {
    error: String,
    error_description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DeviceCodeResponse {
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    interval: Option<u64>,
    message: Option<String>,
}

/// Proveedor de autenticación OAuth2 para una cuenta específica (con refresh automático seguro).
pub struct AuthProvider {
    account: AccountConfig,
    http: Client,
    cached: Mutex<Option<StoredToken>>,
}

impl AuthProvider {
    pub fn new(account: AccountConfig, http: Client) -> Self {
        Self {
            account,
            http,
            cached: Mutex::new(None),
        }
    }

    fn token_endpoint(&self) -> String {
        format!(
            "https://login.microsoftonline.com/{}/oauth2/v2.0/token",
            self.account.tenant
        )
    }

    fn authorize_endpoint(&self) -> String {
        format!(
            "https://login.microsoftonline.com/{}/oauth2/v2.0/authorize",
            self.account.tenant
        )
    }

    fn device_code_endpoint(&self) -> String {
        format!(
            "https://login.microsoftonline.com/{}/oauth2/v2.0/devicecode",
            self.account.tenant
        )
    }

    /// Devuelve un `access_token` válido, refrescándolo automáticamente si expiró.
    pub async fn get_access_token(&self) -> Result<String> {
        let mut guard = self.cached.lock().await;
        if guard.is_none() {
            *guard = TokenStore::load(&self.account.name)?;
        }

        let token = guard.clone().ok_or_else(|| {
            LapiError::Auth(format!(
                "La cuenta '{}' no está autenticada. Ejecuta: lapidrive auth login --account {}",
                self.account.name, self.account.name
            ))
        })?;

        if !token.is_expired() {
            return Ok(token.access_token);
        }

        let refresh_token = token.refresh_token.ok_or_else(|| {
            LapiError::Auth(format!(
                "El token de '{}' expiró y no hay refresh_token. Vuelve a iniciar sesión.",
                self.account.name
            ))
        })?;

        info!("Refrescando token OAuth2 para cuenta '{}'...", self.account.name);
        let refreshed = self.refresh(&refresh_token).await?;
        TokenStore::save(&self.account.name, &refreshed)?;
        let access = refreshed.access_token.clone();
        *guard = Some(refreshed);
        Ok(access)
    }

    /// Autenticación interactiva usando Authorization Code + PKCE en el navegador local.
    pub async fn login_pkce(&self) -> Result<StoredToken> {
        self.ensure_client_id()?;

        let (verifier, challenge) = generate_pkce();
        let state = random_url_safe(24);

        let client_id = self.effective_client_id();
        let mut auth_url = Url::parse(&self.authorize_endpoint())
            .map_err(|e| LapiError::Auth(format!("URL inválida: {e}")))?;
        auth_url
            .query_pairs_mut()
            .append_pair("client_id", client_id)
            .append_pair("response_type", "code")
            .append_pair("redirect_uri", REDIRECT_URI)
            .append_pair("response_mode", "query")
            .append_pair("scope", DEFAULT_SCOPES)
            .append_pair("state", &state)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256");

        let listener = TcpListener::bind(("127.0.0.1", REDIRECT_PORT))
            .await
            .map_err(|e| {
                LapiError::Auth(format!(
                    "No se pudo abrir el puerto local {REDIRECT_PORT} para el callback OAuth2: {e}"
                ))
            })?;

        println!("Abriendo navegador para iniciar sesión en Microsoft OneDrive...");
        println!("Si no se abre automáticamente, visita:\n  {}\n", auth_url);
        let _ = open::that(auth_url.as_str());

        let code = wait_for_callback(listener, &state).await?;

        let params = [
            ("client_id", client_id),
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", REDIRECT_URI),
            ("code_verifier", verifier.as_str()),
            ("scope", DEFAULT_SCOPES),
        ];

        let token = self.exchange_token(&params).await?;
        TokenStore::save(&self.account.name, &token)?;
        *self.cached.lock().await = Some(token.clone());
        Ok(token)
    }

    /// Autenticación mediante Device Code Flow (ideal para terminal sin navegador).
    pub async fn login_device_code(&self) -> Result<StoredToken> {
        self.ensure_client_id()?;

        let client_id = self.effective_client_id();
        let resp = self
            .http
            .post(self.device_code_endpoint())
            .form(&[
                ("client_id", client_id),
                ("scope", DEFAULT_SCOPES),
            ])
            .send()
            .await?;

        if !resp.status().is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(LapiError::Auth(format!(
                "Error iniciando Device Code Flow: {text}"
            )));
        }

        let dc: DeviceCodeResponse = resp.json().await?;
        if let Some(msg) = &dc.message {
            println!("\n{msg}\n");
        } else {
            println!(
                "\nAbre {} e introduce el código: {}\n",
                dc.verification_uri, dc.user_code
            );
        }

        let interval = dc.interval.unwrap_or(5).max(2);
        let deadline = Utc::now() + Duration::seconds(dc.expires_in as i64);

        loop {
            if Utc::now() >= deadline {
                return Err(LapiError::Auth("El código de dispositivo expiró.".into()));
            }
            tokio::time::sleep(std::time::Duration::from_secs(interval)).await;

            let poll = self
                .http
                .post(self.token_endpoint())
                .form(&[
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                    ("client_id", client_id),
                    ("device_code", dc.device_code.as_str()),
                ])
                .send()
                .await?;

            if poll.status().is_success() {
                let body: TokenResponse = poll.json().await?;
                let stored = StoredToken {
                    access_token: body.access_token,
                    refresh_token: body.refresh_token,
                    expires_at: Utc::now() + Duration::seconds(body.expires_in),
                    scope: body.scope,
                };
                TokenStore::save(&self.account.name, &stored)?;
                *self.cached.lock().await = Some(stored.clone());
                return Ok(stored);
            }

            let err_text = poll.text().await.unwrap_or_default();
            if let Ok(err) = serde_json::from_str::<OAuthErrorResponse>(&err_text) {
                match err.error.as_str() {
                    "authorization_pending" => continue,
                    "slow_down" => {
                        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                        continue;
                    }
                    _ => {
                        return Err(LapiError::Auth(format!(
                            "Error en autenticación: {} ({})",
                            err.error,
                            err.error_description.unwrap_or_default()
                        )));
                    }
                }
            }
        }
    }

    async fn refresh(&self, refresh_token: &str) -> Result<StoredToken> {
        let params = [
            ("client_id", self.effective_client_id()),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("scope", DEFAULT_SCOPES),
        ];
        let mut token = self.exchange_token(&params).await?;
        if token.refresh_token.is_none() {
            token.refresh_token = Some(refresh_token.to_string());
        }
        Ok(token)
    }

    async fn exchange_token(&self, params: &[(&str, &str)]) -> Result<StoredToken> {
        let resp = self
            .http
            .post(self.token_endpoint())
            .form(params)
            .send()
            .await?;

        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            return Err(LapiError::Auth(format!(
                "Error obteniendo token ({status}): {text}"
            )));
        }

        let body: TokenResponse = resp.json().await?;
        Ok(StoredToken {
            access_token: body.access_token,
            refresh_token: body.refresh_token,
            expires_at: Utc::now() + Duration::seconds(body.expires_in),
            scope: body.scope,
        })
    }

    fn effective_client_id(&self) -> &str {
        let trimmed = self.account.client_id.trim();
        if trimmed.is_empty() || trimmed == "TU_CLIENT_ID_AQUI" {
            crate::config::DEFAULT_PUBLIC_CLIENT_ID
        } else {
            trimmed
        }
    }

    fn ensure_client_id(&self) -> Result<()> {
        let _ = self.effective_client_id();
        Ok(())
    }
}

fn generate_pkce() -> (String, String) {
    let verifier = random_url_safe(64);
    let digest = Sha256::digest(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(digest);
    (verifier, challenge)
}

fn random_url_safe(len: usize) -> String {
    let mut bytes = vec![0u8; len];
    rand::thread_rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

async fn wait_for_callback(listener: TcpListener, expected_state: &str) -> Result<String> {
    let (mut stream, _) = listener.accept().await?;
    let mut buf = [0u8; 4096];
    let n = stream.read(&mut buf).await?;
    let req = String::from_utf8_lossy(&buf[..n]);

    let first_line = req.lines().next().unwrap_or_default();
    let path = first_line.split_whitespace().nth(1).unwrap_or("/");
    let full_url = Url::parse(&format!("http://localhost:{REDIRECT_PORT}{path}"))
        .map_err(|e| LapiError::Auth(format!("Callback URL inválida: {e}")))?;

    let params: HashMap<String, String> = full_url.query_pairs().into_owned().collect();

    if let Some(err) = params.get("error") {
        let desc = params.get("error_description").cloned().unwrap_or_default();
        let html = format!(
            "HTTP/1.1 400 Bad Request\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
             <html><body><h2>Error de autenticación en LapiDrive</h2><p>{err}: {desc}</p></body></html>"
        );
        let _ = stream.write_all(html.as_bytes()).await;
        return Err(LapiError::Auth(format!("{err}: {desc}")));
    }

    let state = params.get("state").map(|s| s.as_str()).unwrap_or_default();
    if state != expected_state {
        return Err(LapiError::Auth("El parámetro OAuth2 `state` no coincide.".into()));
    }

    let code = params
        .get("code")
        .cloned()
        .ok_or_else(|| LapiError::Auth("No se recibió `code` en el callback OAuth2.".into()))?;

    let html = "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
        <html><body style='font-family:sans-serif;text-align:center;margin-top:4rem;'>\
        <h2>¡Autenticación completada en LapiDrive!</h2>\
        <p>Ya puedes cerrar esta ventana y volver a la terminal.</p>\
        </body></html>";
    let _ = stream.write_all(html.as_bytes()).await;

    Ok(code)
}
