use crate::error::{LapiError, Result};
use crate::graph::models::{DriveItem, UploadSession};
use crate::graph::{encode_graph_path, GraphClient, GRAPH_BASE};
use futures_util::StreamExt;
use serde_json::json;
use std::path::Path;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tracing::debug;

async fn throttle_bytes(bytes_transferred: usize, started_at: Instant, max_kbps: u64) {
    if max_kbps == 0 || bytes_transferred == 0 {
        return;
    }
    let expected_secs = (bytes_transferred as f64) / ((max_kbps as f64) * 1024.0);
    let elapsed = started_at.elapsed().as_secs_f64();
    if expected_secs > elapsed {
        let wait = Duration::from_secs_f64((expected_secs - elapsed).min(5.0));
        tokio::time::sleep(wait).await;
    }
}

impl GraphClient {
    /// Descarga un archivo remoto por su `item_id` hacia `dest_path` usando streaming + rename atómico.
    pub async fn download_file(&self, item_id: &str, dest_path: &Path) -> Result<()> {
        self.download_file_throttled(item_id, dest_path, 0).await
    }

    pub async fn download_file_throttled(
        &self,
        item_id: &str,
        dest_path: &Path,
        max_download_kbps: u64,
    ) -> Result<()> {
        if let Some(parent) = dest_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        let url = format!("{GRAPH_BASE}/me/drive/items/{item_id}/content");
        let resp = self
            .send_with_retry(|c, tok| c.get(&url).bearer_auth(tok))
            .await?;

        let tmp_name = format!(
            "{}.lapidrive_tmp",
            dest_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("download")
        );
        let tmp_path = dest_path.with_file_name(tmp_name);
        let write_res: Result<()> = async {
            let mut file = tokio::fs::File::create(&tmp_path).await?;
            let mut stream = resp.bytes_stream();
            let started = Instant::now();
            let mut total_written: usize = 0;

            while let Some(chunk) = stream.next().await {
                let bytes = chunk?;
                file.write_all(&bytes).await?;
                total_written += bytes.len();
                throttle_bytes(total_written, started, max_download_kbps).await;
            }
            file.flush().await?;
            Ok(())
        }
        .await;

        if let Err(e) = write_res {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return Err(e);
        }

        if dest_path.exists() {
            let _ = tokio::fs::remove_file(dest_path).await;
        }
        tokio::fs::rename(&tmp_path, dest_path).await?;
        Ok(())
    }

    /// Sube un archivo local hacia `remote_path`, eligiendo subida simple (< threshold)
    /// o sesión resumible por chunks (>= threshold) con soporte opcional de límite KB/s.
    pub async fn upload_file(
        &self,
        local_path: &Path,
        remote_path: &str,
        chunk_threshold_bytes: u64,
        chunk_size_bytes: usize,
    ) -> Result<DriveItem> {
        self.upload_file_throttled(
            local_path,
            remote_path,
            chunk_threshold_bytes,
            chunk_size_bytes,
            0,
        )
        .await
    }

    pub async fn upload_file_throttled(
        &self,
        local_path: &Path,
        remote_path: &str,
        chunk_threshold_bytes: u64,
        chunk_size_bytes: usize,
        max_upload_kbps: u64,
    ) -> Result<DriveItem> {
        let meta = tokio::fs::metadata(local_path).await?;
        let file_size = meta.len();

        if file_size < chunk_threshold_bytes {
            let started = Instant::now();
            let item = self.upload_small_file(local_path, remote_path).await?;
            throttle_bytes(file_size as usize, started, max_upload_kbps).await;
            Ok(item)
        } else {
            self.upload_large_file(
                local_path,
                remote_path,
                file_size,
                chunk_size_bytes,
                max_upload_kbps,
            )
            .await
        }
    }

    async fn upload_small_file(&self, local_path: &Path, remote_path: &str) -> Result<DriveItem> {
        let encoded = encode_graph_path(remote_path);
        let url = format!("{GRAPH_BASE}/me/drive/root:/{encoded}:/content");
        let data = tokio::fs::read(local_path).await?;

        debug!("Subida simple ({} bytes) -> {remote_path}", data.len());
        let resp = self
            .send_with_retry(|c, tok| {
                c.put(&url)
                    .bearer_auth(tok)
                    .header("Content-Type", "application/octet-stream")
                    .body(data.clone())
            })
            .await?;

        Ok(resp.json().await?)
    }

    async fn upload_large_file(
        &self,
        local_path: &Path,
        remote_path: &str,
        file_size: u64,
        chunk_size: usize,
        max_upload_kbps: u64,
    ) -> Result<DriveItem> {
        let encoded = encode_graph_path(remote_path);
        let session_url = format!("{GRAPH_BASE}/me/drive/root:/{encoded}:/createUploadSession");

        let body = json!({
            "item": {
                "@microsoft.graph.conflictBehavior": "replace"
            }
        });

        let resp = self
            .send_with_retry(|c, tok| c.post(&session_url).bearer_auth(tok).json(&body))
            .await?;
        let session: UploadSession = resp.json().await?;

        debug!(
            "Subida por chunks ({file_size} bytes, chunk={chunk_size}) -> {remote_path}"
        );

        let mut file = tokio::fs::File::open(local_path).await?;
        let mut buf = vec![0u8; chunk_size];
        let mut offset: u64 = 0;
        let started = Instant::now();

        loop {
            let n = file.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            let end = offset + (n as u64) - 1;
            let content_range = format!("bytes {offset}-{end}/{file_size}");
            let slice = buf[..n].to_vec();

            let put_resp = self
                .http
                .put(&session.upload_url)
                .header("Content-Length", n.to_string())
                .header("Content-Range", &content_range)
                .body(slice)
                .send()
                .await?;

            let status = put_resp.status();
            throttle_bytes((offset as usize) + n, started, max_upload_kbps).await;

            if status.as_u16() == 200 || status.as_u16() == 201 {
                let item: DriveItem = put_resp.json().await?;
                return Ok(item);
            } else if status.as_u16() == 202 {
                offset += n as u64;
                continue;
            } else {
                let code = status.as_u16();
                let msg = put_resp.text().await.unwrap_or_default();
                return Err(LapiError::GraphApi {
                    status: code,
                    message: format!("Error subiendo chunk ({content_range}): {msg}"),
                });
            }
        }

        Err(LapiError::Sync(format!(
            "La sesión de subida terminó sin devolver DriveItem para '{remote_path}'"
        )))
    }
}
