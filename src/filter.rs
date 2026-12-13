use crate::config::{AccountConfig, FilterConfig};
use crate::error::Result;
use globset::{Glob, GlobSet, GlobSetBuilder};
use std::collections::HashSet;
use std::path::Path;

/// Motor de filtrado estilo `.gitignore` + extensiones + tamaño máximo + sincronización selectiva.
#[derive(Debug, Clone)]
pub struct FilterEngine {
    exclude_set: GlobSet,
    exclude_extensions: HashSet<String>,
    include_extensions: HashSet<String>,
    max_file_size_bytes: u64,
    ignore_hidden: bool,
    selective_folders: Vec<String>,
}

impl FilterEngine {
    pub fn new(global: &FilterConfig, account: &AccountConfig, extra_ignore_rules: &[String]) -> Result<Self> {
        let mut builder = GlobSetBuilder::new();

        let all_patterns = global
            .exclude_patterns
            .iter()
            .chain(account.extra_exclude_patterns.iter())
            .chain(extra_ignore_rules.iter());

        for raw in all_patterns {
            let pat = raw.trim();
            if pat.is_empty() || pat.starts_with('#') {
                continue;
            }
            let normalized = pat.replace('\\', "/");
            let anchored = normalized.starts_with('/');
            let trimmed = normalized.trim_start_matches('/');
            if anchored {
                builder.add(Glob::new(trimmed)?);
                if trimmed.ends_with('/') {
                    builder.add(Glob::new(&format!("{trimmed}**"))?);
                }
            } else {
                // Sin `/` inicial: coincide tanto en la raíz como en cualquier subcarpeta (estilo .gitignore)
                builder.add(Glob::new(trimmed)?);
                builder.add(Glob::new(&format!("**/{trimmed}"))?);
                if trimmed.ends_with('/') {
                    builder.add(Glob::new(&format!("{trimmed}**"))?);
                    builder.add(Glob::new(&format!("**/{trimmed}**"))?);
                }
            }
        }

        let exclude_set = builder.build()?;

        let exclude_extensions = global
            .exclude_extensions
            .iter()
            .map(|e| e.trim_start_matches('.').to_ascii_lowercase())
            .collect();

        let include_extensions = global
            .include_extensions
            .iter()
            .map(|e| e.trim_start_matches('.').to_ascii_lowercase())
            .collect();

        let selective_folders = account
            .selective_folders
            .iter()
            .map(|f| normalize_rel_path(f))
            .filter(|f| !f.is_empty())
            .collect();

        Ok(Self {
            exclude_set,
            exclude_extensions,
            include_extensions,
            max_file_size_bytes: global.max_file_size_mb.saturating_mul(1024 * 1024),
            ignore_hidden: global.ignore_hidden,
            selective_folders,
        })
    }

    /// Lee un archivo `.lapidriveignore` si existe en `root_dir`.
    pub fn load_ignore_file(root_dir: &Path) -> Vec<String> {
        let path = root_dir.join(".lapidriveignore");
        match std::fs::read_to_string(path) {
            Ok(content) => content
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    /// Evalúa si una ruta relativa (con separadores `/`) debe sincronizarse.
    pub fn should_sync(&self, rel_path: &str, is_dir: bool, file_size: Option<u64>) -> bool {
        let norm = normalize_rel_path(rel_path);
        if norm.is_empty() {
            return true;
        }

        // Nunca sincronizar archivos internos ni temporales de descarga de LapiDrive
        if norm == ".lapidriveignore"
            || norm.ends_with("/.lapidriveignore")
            || norm.ends_with(".lapidrive_tmp")
        {
            return false;
        }

        // 1. Sincronización selectiva de carpetas
        if !self.selective_folders.is_empty() && !self.matches_selective_folder(&norm, is_dir) {
            return false;
        }

        // 2. Archivos o carpetas ocultos (empiezan con `.`)
        if self.ignore_hidden {
            for segment in norm.split('/') {
                if segment.starts_with('.') && segment != "." && segment != ".." {
                    return false;
                }
            }
        }

        // 3. Patrones de exclusión glob
        if self.exclude_set.is_match(&norm) {
            return false;
        }
        if is_dir && self.exclude_set.is_match(format!("{norm}/")) {
            return false;
        }

        if !is_dir {
            // 4. Tamaño máximo de archivo
            if self.max_file_size_bytes > 0 {
                if let Some(size) = file_size {
                    if size > self.max_file_size_bytes {
                        return false;
                    }
                }
            }

            // 5. Extensiones excluidas / incluidas
            let ext = Path::new(&norm)
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase());

            if let Some(ref e) = ext {
                if self.exclude_extensions.contains(e) {
                    return false;
                }
            }

            if !self.include_extensions.is_empty() {
                match ext {
                    Some(ref e) if self.include_extensions.contains(e) => {}
                    _ => return false,
                }
            }
        }

        true
    }

    fn matches_selective_folder(&self, norm_path: &str, is_dir: bool) -> bool {
        for folder in &self.selective_folders {
            // Exactamente la carpeta seleccionada o un hijo dentro de ella
            if norm_path == folder || norm_path.starts_with(&format!("{folder}/")) {
                return true;
            }
            // Si es un directorio padre necesario para llegar a la carpeta seleccionada
            if is_dir && folder.starts_with(&format!("{norm_path}/")) {
                return true;
            }
        }
        false
    }
}

/// Normaliza una ruta relativa a formato POSIX (`/` sin prefijo ni sufijo `/`).
pub fn normalize_rel_path(path: &str) -> String {
    path.replace('\\', "/")
        .trim_matches('/')
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sample_account() -> AccountConfig {
        AccountConfig {
            name: "test".into(),
            enabled: true,
            client_id: "id".into(),
            tenant: "common".into(),
            local_dir: PathBuf::from("."),
            remote_root: String::new(),
            selective_folders: vec![],
            extra_exclude_patterns: vec!["*.iso".into()],
        }
    }

    #[test]
    fn excludes_gitignore_patterns_and_extensions() {
        let cfg = FilterConfig::default();
        let acc = sample_account();
        let engine = FilterEngine::new(&cfg, &acc, &[]).unwrap();

        assert!(!engine.should_sync("node_modules/pkg/index.js", false, Some(100)));
        assert!(!engine.should_sync("proyecto/target/debug/app.exe", false, Some(100)));
        assert!(!engine.should_sync("notas/borrador.tmp", false, Some(50)));
        assert!(!engine.should_sync("ubuntu.iso", false, Some(100)));
        assert!(!engine.should_sync(".git/config", false, Some(100)));
        assert!(engine.should_sync("Documentos/informe.pdf", false, Some(1024)));
    }

    #[test]
    fn enforces_max_size_and_include_extensions() {
        let mut cfg = FilterConfig::default();
        cfg.max_file_size_mb = 5;
        cfg.include_extensions = vec!["md".into(), "rs".into()];
        let acc = sample_account();
        let engine = FilterEngine::new(&cfg, &acc, &[]).unwrap();

        assert!(engine.should_sync("src/main.rs", false, Some(1024)));
        assert!(!engine.should_sync("src/video.mp4", false, Some(1024)));
        assert!(!engine.should_sync("docs/huge.md", false, Some(6 * 1024 * 1024)));
    }

    #[test]
    fn selective_folders_allows_ancestors_and_descendants() {
        let cfg = FilterConfig::default();
        let mut acc = sample_account();
        acc.selective_folders = vec!["Proyectos/Rust".into()];
        let engine = FilterEngine::new(&cfg, &acc, &[]).unwrap();

        assert!(engine.should_sync("Proyectos", true, None));
        assert!(engine.should_sync("Proyectos/Rust", true, None));
        assert!(engine.should_sync("Proyectos/Rust/Cargo.toml", false, Some(500)));
        assert!(!engine.should_sync("Proyectos/Python/app.py", false, Some(500)));
        assert!(!engine.should_sync("Fotos/vacaciones.jpg", false, Some(500)));
    }
}
