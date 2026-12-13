#![allow(dead_code)]

use chrono::{DateTime, Utc};
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserProfile {
    pub display_name: Option<String>,
    pub user_principal_name: Option<String>,
    pub mail: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveInfo {
    pub id: String,
    pub drive_type: Option<String>,
    pub quota: Option<DriveQuota>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveQuota {
    pub total: Option<u64>,
    pub used: Option<u64>,
    pub remaining: Option<u64>,
    pub state: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveItem {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub size: u64,
    pub e_tag: Option<String>,
    pub c_tag: Option<String>,
    pub last_modified_date_time: Option<DateTime<Utc>>,
    pub folder: Option<FolderFacet>,
    pub file: Option<FileFacet>,
    pub remote_item: Option<serde_json::Value>,
    pub deleted: Option<DeletedFacet>,
    pub root: Option<serde_json::Value>,
    pub parent_reference: Option<ParentReference>,
    #[serde(rename = "@microsoft.graph.downloadUrl")]
    pub download_url: Option<String>,
}

impl DriveItem {
    pub fn is_dir(&self) -> bool {
        self.folder.is_some() || self.remote_item.is_some()
    }

    pub fn is_deleted(&self) -> bool {
        self.deleted.is_some()
    }

    pub fn is_root(&self) -> bool {
        self.root.is_some()
    }

    pub fn quickxorhash(&self) -> Option<&str> {
        self.file
            .as_ref()
            .and_then(|f| f.hashes.as_ref())
            .and_then(|h| h.quick_xor_hash.as_deref())
    }

    pub fn remote_mtime_secs(&self) -> i64 {
        self.last_modified_date_time
            .map(|dt| dt.timestamp())
            .unwrap_or(0)
    }

    /// Calcula la ruta relativa respecto a la raíz del drive (sin `/drive/root:`),
    /// decodificando correctamente `%20` y caracteres UTF-8 percent-encoded que devuelve Microsoft Graph.
    pub fn relative_path(&self) -> Option<String> {
        if self.is_root() {
            return Some(String::new());
        }
        let parent_path = self
            .parent_reference
            .as_ref()
            .and_then(|p| p.path.as_deref())?;

        // Formato típico de Graph: "/drive/root:" o "/drive/root:/Fotos%20Familia/Sub"
        let after_root = if let Some(idx) = parent_path.find("root:") {
            &parent_path[idx + "root:".len()..]
        } else {
            ""
        };

        let decoded_parent = percent_decode_path(after_root);
        let trimmed = decoded_parent.trim_matches('/');
        if trimmed.is_empty() {
            Some(self.name.clone())
        } else {
            Some(format!("{trimmed}/{}", self.name))
        }
    }
}

fn percent_decode_path(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_percent_encoded_parent_path() {
        let item = DriveItem {
            id: "1".into(),
            name: "vacaciones.jpg".into(),
            size: 100,
            e_tag: None,
            c_tag: None,
            last_modified_date_time: None,
            folder: None,
            file: None,
            remote_item: None,
            deleted: None,
            root: None,
            parent_reference: Some(ParentReference {
                drive_id: None,
                id: None,
                path: Some("/drive/root:/Fotos%20Familia/A%C3%B1o%202026".into()),
            }),
            download_url: None,
        };
        assert_eq!(
            item.relative_path().as_deref(),
            Some("Fotos Familia/Año 2026/vacaciones.jpg")
        );
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderFacet {
    pub child_count: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileFacet {
    pub mime_type: Option<String>,
    pub hashes: Option<FileHashes>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileHashes {
    pub quick_xor_hash: Option<String>,
    pub sha256_hash: Option<String>,
    pub sha1_hash: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeletedFacet {
    pub state: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParentReference {
    pub drive_id: Option<String>,
    pub id: Option<String>,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DriveItemList {
    pub value: Vec<DriveItem>,
    #[serde(rename = "@odata.nextLink")]
    pub next_link: Option<String>,
    #[serde(rename = "@odata.deltaLink")]
    pub delta_link: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadSession {
    pub upload_url: String,
    pub expiration_date_time: Option<DateTime<Utc>>,
}
