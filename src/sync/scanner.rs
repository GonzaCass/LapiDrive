use crate::error::Result;
use crate::filter::{normalize_rel_path, FilterEngine};
use std::collections::HashMap;
use std::path::Path;
use std::time::UNIX_EPOCH;
use walkdir::WalkDir;

#[derive(Debug, Clone)]
pub struct LocalEntry {
    pub rel_path: String,
    pub is_dir: bool,
    pub size: u64,
    pub mtime: i64,
}

/// Detecta si un archivo/carpeta en Windows es un placeholder "solo en la nube" de OneDrive Files On-Demand.
/// Evita leerlos/hidratarlos para no disparar descargas involuntarias ni tratarlos como archivos locales.
pub fn is_windows_cloud_placeholder(meta: &std::fs::Metadata) -> bool {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
        const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
        const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;

        let attrs = meta.file_attributes();
        !meta.is_dir()
            && (attrs
                & (FILE_ATTRIBUTE_OFFLINE
                    | FILE_ATTRIBUTE_RECALL_ON_OPEN
                    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS))
                != 0
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = meta;
        false
    }
}

/// Escanea el directorio local respetando las reglas del `FilterEngine`.
/// Poda directorios excluidos (ej. `node_modules`, `.git`, `target`) sin recorrer su interior,
/// e ignora placeholders cloud-only de Microsoft OneDrive para tratarlos como `On-Cloud`.
pub fn scan_local(root: &Path, filter: &FilterEngine) -> Result<HashMap<String, LocalEntry>> {
    let mut entries = HashMap::new();
    if !root.exists() {
        std::fs::create_dir_all(root)?;
        return Ok(entries);
    }

    let walker = WalkDir::new(root).follow_links(false).into_iter();
    for entry in walker.filter_entry(|e| {
        if e.depth() == 0 {
            return true;
        }
        let Ok(rel) = e.path().strip_prefix(root) else {
            return false;
        };
        let rel_str = normalize_rel_path(&rel.to_string_lossy());
        let is_dir = e.file_type().is_dir();
        let size = if is_dir {
            None
        } else {
            e.metadata().ok().map(|m| m.len())
        };
        filter.should_sync(&rel_str, is_dir, size)
    }) {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        if entry.depth() == 0 {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(root) else {
            continue;
        };
        let rel_path = normalize_rel_path(&rel.to_string_lossy());
        if rel_path.is_empty() {
            continue;
        }

        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };

        // Si es un placeholder "solo nube" de OneDrive oficial, no existe realmente On-Prem
        if is_windows_cloud_placeholder(&meta) {
            continue;
        }

        let is_dir = meta.is_dir();
        let size = if is_dir { 0 } else { meta.len() };
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        entries.insert(
            rel_path.clone(),
            LocalEntry {
                rel_path,
                is_dir,
                size,
                mtime,
            },
        );
    }

    Ok(entries)
}
