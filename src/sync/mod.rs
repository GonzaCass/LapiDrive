pub mod planner;
pub mod scanner;

use crate::config::{AccountConfig, AppConfig, ConflictPolicy};
use crate::error::Result;
use crate::filter::{normalize_rel_path, FilterEngine};
use crate::graph::GraphClient;
use crate::hash::file_quickxorhash;
use crate::state::{StateDb, SyncItem};
use chrono::Utc;
use planner::{build_plan, RemoteEntry, SyncAction};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::UNIX_EPOCH;
use tokio::sync::watch;
use tokio::task::JoinSet;
use tracing::{debug, error, info, warn};

/// Progreso en tiempo real de una sincronización para mostrar en la interfaz.
#[derive(Debug, Clone, Serialize)]
pub struct SyncProgress {
    pub active: bool,
    pub account: String,
    pub phase: String,
    pub current_file: Option<String>,
    pub completed: usize,
    pub total: usize,
    pub uploaded: usize,
    pub downloaded: usize,
    pub deleted: usize,
    pub conflicts: usize,
}

impl Default for SyncProgress {
    fn default() -> Self {
        Self {
            active: false,
            account: String::new(),
            phase: "En espera".into(),
            current_file: None,
            completed: 0,
            total: 0,
            uploaded: 0,
            downloaded: 0,
            deleted: 0,
            conflicts: 0,
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct SyncSummary {
    pub account: String,
    pub uploaded: usize,
    pub downloaded: usize,
    pub deleted_local: usize,
    pub deleted_remote: usize,
    pub dirs_created: usize,
    pub conflicts: usize,
    pub skipped_by_hash: usize,
    pub errors: usize,
}

pub struct SyncEngine {
    config: AppConfig,
    account: AccountConfig,
    graph: GraphClient,
    db_path: PathBuf,
    progress_tx: Option<watch::Sender<SyncProgress>>,
}

impl SyncEngine {
    pub fn new(
        config: AppConfig,
        account: AccountConfig,
        graph: GraphClient,
        db_path: PathBuf,
    ) -> Self {
        Self {
            config,
            account,
            graph,
            db_path,
            progress_tx: None,
        }
    }

    pub fn with_progress(mut self, tx: watch::Sender<SyncProgress>) -> Self {
        self.progress_tx = Some(tx);
        self
    }

    fn emit_progress(&self, p: SyncProgress) {
        if let Some(ref tx) = self.progress_tx {
            let _ = tx.send(p);
        }
    }

    /// Ejecuta un ciclo completo de sincronización bidireccional para la cuenta.
    pub async fn sync_once(&self, dry_run: bool) -> Result<SyncSummary> {
        let mut summary = SyncSummary {
            account: self.account.name.clone(),
            ..Default::default()
        };

        tokio::fs::create_dir_all(&self.account.local_dir).await?;
        // Limpiar temporales .lapidrive_tmp huérfanos de descargas interrumpidas previamente
        cleanup_orphan_tmps(&self.account.local_dir);

        let ignore_rules = if self.config.filters.respect_ignore_files {
            FilterEngine::load_ignore_file(&self.account.local_dir)
        } else {
            Vec::new()
        };
        let filter = FilterEngine::new(&self.config.filters, &self.account, &ignore_rules)?;

        let mut db = StateDb::open(&self.db_path)?;
        let prev_delta_link = db.get_delta_link(&self.account.name)?;
        let is_full_remote_scan = prev_delta_link.is_none();
        let base_state = db.list_items(&self.account.name)?;

        info!(
            "[{}] Consultando cambios remotos ({})...",
            self.account.name,
            if is_full_remote_scan {
                "escaneo inicial"
            } else {
                "delta incremental"
            }
        );

        self.emit_progress(SyncProgress {
            active: true,
            account: self.account.name.clone(),
            phase: if is_full_remote_scan {
                "Consultando índice inicial de OneDrive...".into()
            } else {
                "Consultando cambios remotos (delta)...".into()
            },
            ..Default::default()
        });

        let acc_name_for_delta = self.account.name.clone();
        let progress_for_delta = self.progress_tx.clone();
        let (remote_items, new_delta_link) = self
            .graph
            .fetch_delta(
                prev_delta_link.as_deref(),
                &self.account.remote_root,
                |seen| {
                    if let Some(ref tx) = progress_for_delta {
                        let _ = tx.send(SyncProgress {
                            active: true,
                            account: acc_name_for_delta.clone(),
                            phase: if is_full_remote_scan {
                                format!("Indexando OneDrive ({seen} elementos leídos)...")
                            } else {
                                format!("Leyendo cambios remotos ({seen})...")
                            },
                            ..Default::default()
                        });
                    }
                },
            )
            .await?;

        let remote_root_prefix = normalize_rel_path(&self.account.remote_root);
        let mut remote_map: HashMap<String, RemoteEntry> = HashMap::new();
        let mut shared_shortcut_prefixes: Vec<String> = Vec::new();

        for item in remote_items {
            if item.is_root() {
                continue;
            }
            let Some(full_rel) = item.relative_path() else {
                // Los ítems borrados en delta a veces solo traen `id` sin `parentReference.path`
                if item.is_deleted() {
                    if let Some(prev) = base_state.values().find(|b| b.remote_id == item.id) {
                        remote_map.insert(
                            prev.rel_path.clone(),
                            RemoteEntry {
                                rel_path: prev.rel_path.clone(),
                                remote_id: item.id,
                                is_dir: prev.is_dir,
                                is_deleted: true,
                                size: 0,
                                remote_mtime: 0,
                                etag: None,
                                ctag: None,
                                quickxorhash: None,
                            },
                        );
                    }
                }
                continue;
            };

            let rel_path = strip_remote_root(&full_rel, &remote_root_prefix);
            if rel_path.is_empty() {
                continue;
            }

            // Las carpetas compartidas (`remoteItem`) pertenecen a otro `driveId` distinto a `/me/drive/root`:
            // las omitimos del plan principal para no intentar subir sus archivos locales a `/me/drive/root` (404).
            if item.remote_item.is_some() {
                shared_shortcut_prefixes.push(rel_path.clone());
                continue;
            }

            if !item.is_deleted()
                && !filter.should_sync(&rel_path, item.is_dir(), Some(item.size))
            {
                debug!("[{}] Excluido remoto por filtro: {rel_path}", self.account.name);
                continue;
            }

            remote_map.insert(
                rel_path.clone(),
                RemoteEntry {
                    rel_path,
                    remote_id: item.id.clone(),
                    is_dir: item.is_dir(),
                    is_deleted: item.is_deleted(),
                    size: item.size,
                    remote_mtime: item.remote_mtime_secs(),
                    etag: item.e_tag.clone(),
                    ctag: item.c_tag.clone(),
                    quickxorhash: item.quickxorhash().map(|s| s.to_string()),
                },
            );
        }

        self.emit_progress(SyncProgress {
            active: true,
            account: self.account.name.clone(),
            phase: "Escaneando carpeta local...".into(),
            ..Default::default()
        });

        // También detectar carpetas compartidas conocidas en SQLite (donde remote_id contiene '!' de otro drive o estaba marcada)
        let mut local_map = scanner::scan_local(&self.account.local_dir, &filter)?;
        // Si alguna carpeta compartida (`remoteItem`) fue detectada en delta, excluirla del árbol local
        if !shared_shortcut_prefixes.is_empty() {
            local_map.retain(|path, _| {
                !shared_shortcut_prefixes.iter().any(|p| {
                    path == p || path.starts_with(&format!("{p}/"))
                })
            });
        }
        // Además, excluir cualquier acceso directo de carpeta compartida cuyo nombre ya tenga regla de `remoteItem` en OneDrive
        // (si en delta incremental no volvió a venir el remoteItem, comprobar en base_state si había una carpeta sin hijos remotos que falló)
        let actions = build_plan(
            &base_state,
            &local_map,
            &remote_map,
            is_full_remote_scan,
            self.config.sync.conflict_policy,
            self.config.sync.auto_download_new_remote,
        );

        if actions.is_empty() {
            info!("[{}] Todo sincronizado (sin cambios).", self.account.name);
            if !dry_run {
                db.set_delta_link(
                    &self.account.name,
                    new_delta_link.as_deref().or(prev_delta_link.as_deref()),
                    Utc::now().timestamp(),
                )?;
            }
            self.emit_progress(SyncProgress {
                active: false,
                account: self.account.name.clone(),
                phase: "Todo al día".into(),
                ..Default::default()
            });
            return Ok(summary);
        }

        let total_actions = actions.len();
        let completed_counter = Arc::new(AtomicUsize::new(0));
        let uploaded_counter = Arc::new(AtomicUsize::new(0));
        let downloaded_counter = Arc::new(AtomicUsize::new(0));
        let deleted_counter = Arc::new(AtomicUsize::new(0));
        let conflicts_counter = Arc::new(AtomicUsize::new(0));

        self.emit_progress(SyncProgress {
            active: true,
            account: self.account.name.clone(),
            phase: format!("Sincronizando {total_actions} elemento(s)..."),
            current_file: Some("Preparando carpetas y transferencias...".into()),
            completed: 0,
            total: total_actions,
            ..Default::default()
        });

        info!(
            "[{}] Plan de sincronización: {} acciones{}",
            self.account.name,
            actions.len(),
            if dry_run { " (DRY RUN)" } else { "" }
        );

        if dry_run {
            for act in &actions {
                println!("  [DRY-RUN] {:?}", act);
            }
            return Ok(summary);
        }

        // Fase 1: Separar lotes instantáneos de SQLite (`MarkOnPrem` + `IndexCloudOnly`) de directorios y transferencias
        let mut metadata_batch: Vec<SyncItem> = Vec::new();
        let mut dir_actions = Vec::new();
        let mut transfer_actions = Vec::new();
        let mut delete_actions = Vec::new();

        for act in actions {
            match act {
                SyncAction::MarkOnPrem {
                    rel_path,
                    remote_id,
                    is_dir,
                    size,
                    local_mtime,
                    remote_mtime,
                    etag,
                    ctag,
                    quickxorhash,
                } => {
                    metadata_batch.push(SyncItem {
                        account: self.account.name.clone(),
                        rel_path,
                        remote_id,
                        is_dir,
                        size,
                        local_mtime,
                        remote_mtime,
                        etag,
                        ctag,
                        quickxorhash,
                        local_present: true,
                    });
                }
                SyncAction::IndexCloudOnly {
                    rel_path,
                    remote_id,
                    is_dir,
                    size,
                    remote_mtime,
                    etag,
                    ctag,
                    quickxorhash,
                } => {
                    metadata_batch.push(SyncItem {
                        account: self.account.name.clone(),
                        rel_path,
                        remote_id,
                        is_dir,
                        size,
                        local_mtime: 0,
                        remote_mtime,
                        etag,
                        ctag,
                        quickxorhash,
                        local_present: false,
                    });
                }
                SyncAction::CreateLocalDir { .. } | SyncAction::CreateRemoteDir { .. } => {
                    dir_actions.push(act);
                }
                SyncAction::DeleteLocal { .. } | SyncAction::DeleteRemote { .. } => {
                    delete_actions.push(act);
                }
                other => transfer_actions.push(other),
            }
        }

        // Ejecutar PRIMERO la transacción batch SQLite (empareja decenas de miles de archivos en < 200ms)
        if !metadata_batch.is_empty() {
            let batch_len = metadata_batch.len();
            self.emit_progress(SyncProgress {
                active: true,
                account: self.account.name.clone(),
                phase: format!("Emparejando índice ({batch_len} elementos)..."),
                current_file: Some("Transacción rápida SQLite (sin transferencias)".into()),
                completed: completed_counter.load(Ordering::Relaxed).min(total_actions),
                total: total_actions,
                ..Default::default()
            });
            db.upsert_items_batch(&metadata_batch)?;
            let done = completed_counter.fetch_add(batch_len, Ordering::Relaxed) + batch_len;
            self.emit_progress(SyncProgress {
                active: true,
                account: self.account.name.clone(),
                phase: "Índice emparejado".into(),
                current_file: None,
                completed: done.min(total_actions),
                total: total_actions,
                ..Default::default()
            });
        }

        // Fase 1b: Crear directorios faltantes (saltando descendientes si un padre falló)
        let mut failed_dir_prefixes: Vec<String> = Vec::new();
        for act in dir_actions {
            match act {
                SyncAction::CreateLocalDir {
                    rel_path,
                    remote_id,
                    remote_mtime,
                    etag,
                    ctag,
                } => {
                    let local_path = self.account.local_dir.join(&rel_path);
                    tokio::fs::create_dir_all(&local_path).await?;
                    let local_mtime = file_mtime_secs(&local_path).unwrap_or(remote_mtime);
                    db.upsert_item(&SyncItem {
                        account: self.account.name.clone(),
                        rel_path: rel_path.clone(),
                        remote_id,
                        is_dir: true,
                        size: 0,
                        local_mtime,
                        remote_mtime,
                        etag,
                        ctag,
                        quickxorhash: None,
                        local_present: true,
                    })?;
                    summary.dirs_created += 1;
                    let done = completed_counter.fetch_add(1, Ordering::Relaxed) + 1;
                    self.emit_progress(SyncProgress {
                        active: true,
                        account: self.account.name.clone(),
                        phase: "Creando carpetas locales...".into(),
                        current_file: Some(format!("📁 {rel_path}")),
                        completed: done.min(total_actions),
                        total: total_actions,
                        ..Default::default()
                    });
                }
                SyncAction::CreateRemoteDir { rel_path } => {
                    if failed_dir_prefixes
                        .iter()
                        .any(|p| rel_path.starts_with(p.as_str()))
                    {
                        completed_counter.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                    let remote_full = join_remote_root(&self.account.remote_root, &rel_path);
                    match self.graph.create_folder_by_path(&remote_full).await {
                        Ok(created) => {
                            let local_mtime =
                                file_mtime_secs(&self.account.local_dir.join(&rel_path))
                                    .unwrap_or(0);
                            let remote_mtime = created.remote_mtime_secs();
                            db.upsert_item(&SyncItem {
                                account: self.account.name.clone(),
                                rel_path: rel_path.clone(),
                                remote_id: created.id,
                                is_dir: true,
                                size: 0,
                                local_mtime,
                                remote_mtime,
                                etag: created.e_tag,
                                ctag: created.c_tag,
                                quickxorhash: None,
                                local_present: true,
                            })?;
                            summary.dirs_created += 1;
                            let done = completed_counter.fetch_add(1, Ordering::Relaxed) + 1;
                            self.emit_progress(SyncProgress {
                                active: true,
                                account: self.account.name.clone(),
                                phase: "Creando carpetas remotas...".into(),
                                current_file: Some(format!("☁ {rel_path}")),
                                completed: done.min(total_actions),
                                total: total_actions,
                                ..Default::default()
                            });
                        }
                        Err(e) => {
                            let done = completed_counter.fetch_add(1, Ordering::Relaxed) + 1;
                            failed_dir_prefixes.push(format!("{rel_path}/"));
                            error!("[{}] Error creando carpeta remota '{rel_path}': {e}", self.account.name);
                            summary.errors += 1;
                            self.emit_progress(SyncProgress {
                                active: true,
                                account: self.account.name.clone(),
                                phase: "Creando carpetas remotas...".into(),
                                current_file: Some(format!("⚠ {rel_path} — {e}")),
                                completed: done.min(total_actions),
                                total: total_actions,
                                ..Default::default()
                            });
                        }
                    }
                }
                _ => {}
            }
        }

        // Fase 2: Transferencias concurrentes ACOTADAS (nunca más de `max_conc` tareas en RAM)
        let max_conc = self.config.general.max_concurrent_transfers.max(1);
        let mut join_set = JoinSet::new();
        let mut last_progress_emit = std::time::Instant::now() - std::time::Duration::from_secs(1);

        let mut pending_iter = transfer_actions.into_iter();
        loop {
            while join_set.len() < max_conc {
                let Some(act) = pending_iter.next() else {
                    break;
                };
                let graph = self.graph.clone();
                let account = self.account.clone();
                let sync_cfg = self.config.sync.clone();
                let verify_hashes = self.config.general.verify_hashes;
                let max_up_kbps = self.config.general.max_upload_kbps;
                let max_down_kbps = self.config.general.max_download_kbps;
                let p_tx = self.progress_tx.clone();
                let c_done = completed_counter.clone();
                let c_up = uploaded_counter.clone();
                let c_down = downloaded_counter.clone();
                let c_del = deleted_counter.clone();
                let c_conf = conflicts_counter.clone();

                if last_progress_emit.elapsed() >= std::time::Duration::from_millis(200) {
                    last_progress_emit = std::time::Instant::now();
                    if let Some(ref tx) = p_tx {
                        let label = match &act {
                            SyncAction::Upload { rel_path } => format!("↑ Subiendo: {rel_path}"),
                            SyncAction::Download { rel_path, .. } => format!("↓ Descargando: {rel_path}"),
                            SyncAction::Conflict { rel_path, .. } => format!("✓ Verificando: {rel_path}"),
                            _ => String::new(),
                        };
                        let _ = tx.send(SyncProgress {
                            active: true,
                            account: account.name.clone(),
                            phase: "Sincronizando archivos...".into(),
                            current_file: Some(label),
                            completed: c_done.load(Ordering::Relaxed).min(total_actions),
                            total: total_actions,
                            uploaded: c_up.load(Ordering::Relaxed),
                            downloaded: c_down.load(Ordering::Relaxed),
                            deleted: c_del.load(Ordering::Relaxed),
                            conflicts: c_conf.load(Ordering::Relaxed),
                        });
                    }
                }

                join_set.spawn(async move {
                    execute_transfer_action(
                        act,
                        &graph,
                        &account,
                        &sync_cfg,
                        verify_hashes,
                        max_up_kbps,
                        max_down_kbps,
                    )
                    .await
                });
            }

            let Some(res) = join_set.join_next().await else {
                break;
            };
            let done = completed_counter.fetch_add(1, Ordering::Relaxed) + 1;
            match res {
                Ok(Ok(outcome)) => {
                    let current_name = match &outcome {
                        TransferOutcome::Uploaded(i) => Some(format!("↑ Subido: {}", i.rel_path)),
                        TransferOutcome::Downloaded(i) => Some(format!("↓ Descargado: {}", i.rel_path)),
                        TransferOutcome::SkippedHashMatch(i) => Some(format!("✓ Emparejado: {}", i.rel_path)),
                        TransferOutcome::ConflictResolved(i, _) => Some(format!("⚠ Conflicto: {}", i.rel_path)),
                        TransferOutcome::SkippedConflict(p) => Some(format!("⚠ Conflicto omitido: {p}")),
                    };
                    match outcome {
                        TransferOutcome::Uploaded(item) => {
                            db.upsert_item(&item)?;
                            summary.uploaded += 1;
                            uploaded_counter.fetch_add(1, Ordering::Relaxed);
                        }
                        TransferOutcome::Downloaded(item) => {
                            db.upsert_item(&item)?;
                            summary.downloaded += 1;
                            downloaded_counter.fetch_add(1, Ordering::Relaxed);
                        }
                        TransferOutcome::ConflictResolved(item, copy_path) => {
                            db.record_conflict(
                                &self.account.name,
                                &item.rel_path,
                                copy_path.as_deref(),
                                &format!("{:?}", self.config.sync.conflict_policy),
                                Utc::now().timestamp(),
                            )?;
                            db.upsert_item(&item)?;
                            summary.conflicts += 1;
                            conflicts_counter.fetch_add(1, Ordering::Relaxed);
                        }
                        TransferOutcome::SkippedHashMatch(item) => {
                            db.upsert_item(&item)?;
                            summary.skipped_by_hash += 1;
                        }
                        TransferOutcome::SkippedConflict(rel_path) => {
                            db.record_conflict(
                                &self.account.name,
                                &rel_path,
                                None,
                                "Skip",
                                Utc::now().timestamp(),
                            )?;
                            summary.conflicts += 1;
                            conflicts_counter.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    if last_progress_emit.elapsed() >= std::time::Duration::from_millis(200)
                        || done >= total_actions
                    {
                        last_progress_emit = std::time::Instant::now();
                        self.emit_progress(SyncProgress {
                            active: true,
                            account: self.account.name.clone(),
                            phase: "Sincronizando archivos...".into(),
                            current_file: current_name,
                            completed: done.min(total_actions),
                            total: total_actions,
                            uploaded: summary.uploaded,
                            downloaded: summary.downloaded,
                            deleted: summary.deleted_local + summary.deleted_remote,
                            conflicts: summary.conflicts,
                        });
                    }
                }
                Ok(Err(e)) => {
                    error!("[{}] Error en transferencia: {e}", self.account.name);
                    summary.errors += 1;
                }
                Err(e) => {
                    error!("[{}] Task join error: {e}", self.account.name);
                    summary.errors += 1;
                }
            }
        }

        // Fase 3: Borrados (de más profundo a menos profundo, usando Papelera de Windows si está activado)
        for act in delete_actions {
            match act {
                SyncAction::DeleteLocal { rel_path, is_dir } => {
                    let local_path = self.account.local_dir.join(&rel_path);
                    if local_path.exists() {
                        if self.config.sync.use_recycle_bin {
                            if let Err(e) = trash::delete(&local_path) {
                                warn!(
                                    "[{}] No se pudo mover a la papelera '{rel_path}': {e}",
                                    self.account.name
                                );
                                summary.errors += 1;
                                continue;
                            }
                        } else {
                            let res = if is_dir {
                                tokio::fs::remove_dir_all(&local_path).await
                            } else {
                                tokio::fs::remove_file(&local_path).await
                            };
                            if let Err(e) = res {
                                if e.kind() != std::io::ErrorKind::NotFound {
                                    warn!(
                                        "[{}] No se pudo borrar local '{rel_path}': {e}",
                                        self.account.name
                                    );
                                    summary.errors += 1;
                                    continue;
                                }
                            }
                        }
                    }
                    db.delete_item(&self.account.name, &rel_path)?;
                    summary.deleted_local += 1;
                    let done = completed_counter.fetch_add(1, Ordering::Relaxed) + 1;
                    deleted_counter.fetch_add(1, Ordering::Relaxed);
                    self.emit_progress(SyncProgress {
                        active: true,
                        account: self.account.name.clone(),
                        phase: "Aplicando eliminaciones...".into(),
                        current_file: Some(format!("✕ Local: {rel_path}")),
                        completed: done.min(total_actions),
                        total: total_actions,
                        uploaded: summary.uploaded,
                        downloaded: summary.downloaded,
                        deleted: summary.deleted_local + summary.deleted_remote,
                        conflicts: summary.conflicts,
                    });
                }
                SyncAction::DeleteRemote { rel_path, remote_id } => {
                    match self.graph.delete_item(&remote_id).await {
                        Ok(()) => {
                            db.delete_item(&self.account.name, &rel_path)?;
                            summary.deleted_remote += 1;
                            let done = completed_counter.fetch_add(1, Ordering::Relaxed) + 1;
                            deleted_counter.fetch_add(1, Ordering::Relaxed);
                            self.emit_progress(SyncProgress {
                                active: true,
                                account: self.account.name.clone(),
                                phase: "Aplicando eliminaciones...".into(),
                                current_file: Some(format!("✕ Remoto: {rel_path}")),
                                completed: done.min(total_actions),
                                total: total_actions,
                                uploaded: summary.uploaded,
                                downloaded: summary.downloaded,
                                deleted: summary.deleted_local + summary.deleted_remote,
                                conflicts: summary.conflicts,
                            });
                        }
                        Err(e) => {
                            warn!("[{}] No se pudo borrar remoto '{rel_path}': {e}", self.account.name);
                            summary.errors += 1;
                        }
                    }
                }
                _ => {}
            }
        }

        // Guardar delta_link tras completar el ciclo para que los siguientes inicios usen /delta incremental
        if new_delta_link.is_some() || prev_delta_link.is_some() {
            db.set_delta_link(
                &self.account.name,
                new_delta_link.as_deref().or(prev_delta_link.as_deref()),
                Utc::now().timestamp(),
            )?;
        }

        // Si Cloud Filter (cfapi) está habilitado, actualizar placeholders ☁ y estados ✓ en Explorador de Windows
        if self.config.sync.cloud_filter_enabled
            && crate::cloud_filter::is_cloud_filter_registered(&self.account.name)
        {
            if let Ok(all_items) = db.list_items(&self.account.name) {
                let dir = self.account.local_dir.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    crate::cloud_filter::sync_explorer_placeholders(&dir, &all_items)
                })
                .await;
            }
        }

        info!(
            "[{}] Sincronización finalizada: ↑{} ↓{} ✕L:{} ✕R:{} ⚠{} (omitidos por hash: {}, errores: {})",
            summary.account,
            summary.uploaded,
            summary.downloaded,
            summary.deleted_local,
            summary.deleted_remote,
            summary.conflicts,
            summary.skipped_by_hash,
            summary.errors
        );

        self.emit_progress(SyncProgress {
            active: false,
            account: self.account.name.clone(),
            phase: "Sincronización completada".into(),
            current_file: None,
            completed: total_actions,
            total: total_actions,
            uploaded: summary.uploaded,
            downloaded: summary.downloaded,
            deleted: summary.deleted_local + summary.deleted_remote,
            conflicts: summary.conflicts,
        });

        Ok(summary)
    }
}

enum TransferOutcome {
    Uploaded(SyncItem),
    Downloaded(SyncItem),
    ConflictResolved(SyncItem, Option<String>),
    SkippedHashMatch(SyncItem),
    SkippedConflict(String),
}

async fn execute_transfer_action(
    act: SyncAction,
    graph: &GraphClient,
    account: &AccountConfig,
    sync_cfg: &crate::config::SyncConfig,
    verify_hashes: bool,
    max_up_kbps: u64,
    max_down_kbps: u64,
) -> Result<TransferOutcome> {
    let threshold = sync_cfg.chunked_upload_threshold_mb * 1024 * 1024;
    let chunk_size = sync_cfg.chunk_size_kb * 1024;

    match act {
        SyncAction::Upload { rel_path } => {
            let local_path = account.local_dir.join(&rel_path);
            let remote_full = join_remote_root(&account.remote_root, &rel_path);
            info!("[{}] Subiendo: {rel_path}", account.name);
            let uploaded = graph
                .upload_file_throttled(&local_path, &remote_full, threshold, chunk_size, max_up_kbps)
                .await?;
            let local_mtime = file_mtime_secs(&local_path).unwrap_or(0);
            Ok(TransferOutcome::Uploaded(SyncItem {
                account: account.name.clone(),
                rel_path,
                remote_id: uploaded.id.clone(),
                is_dir: false,
                size: uploaded.size,
                local_mtime,
                remote_mtime: uploaded.remote_mtime_secs(),
                etag: uploaded.e_tag.clone(),
                ctag: uploaded.c_tag.clone(),
                quickxorhash: uploaded.quickxorhash().map(|s| s.to_string()),
                local_present: true,
            }))
        }

        SyncAction::Download {
            rel_path,
            remote_id,
            size,
            remote_mtime,
            etag,
            ctag,
            quickxorhash,
        } => {
            let local_path = account.local_dir.join(&rel_path);
            if verify_hashes && local_path.exists() {
                if let Some(ref rhash) = quickxorhash {
                    let p_clone = local_path.clone();
                    if let Ok(Ok(lhash)) =
                        tokio::task::spawn_blocking(move || file_quickxorhash(&p_clone)).await
                    {
                        if &lhash == rhash {
                            debug!("[{}] Hash idéntico, omitiendo descarga: {rel_path}", account.name);
                            let local_mtime = file_mtime_secs(&local_path).unwrap_or(remote_mtime);
                            return Ok(TransferOutcome::SkippedHashMatch(SyncItem {
                                account: account.name.clone(),
                                rel_path,
                                remote_id,
                                is_dir: false,
                                size,
                                local_mtime,
                                remote_mtime,
                                etag,
                                ctag,
                                quickxorhash,
                                local_present: true,
                            }));
                        }
                    }
                }
            }

            info!("[{}] Descargando: {rel_path}", account.name);
            graph.download_file_throttled(&remote_id, &local_path, max_down_kbps).await?;
            let local_mtime = file_mtime_secs(&local_path).unwrap_or(remote_mtime);
            Ok(TransferOutcome::Downloaded(SyncItem {
                account: account.name.clone(),
                rel_path,
                remote_id,
                is_dir: false,
                size,
                local_mtime,
                remote_mtime,
                etag,
                ctag,
                quickxorhash,
                local_present: true,
            }))
        }

        SyncAction::Conflict {
            rel_path,
            remote_id,
            size,
            remote_mtime,
            etag,
            ctag,
            quickxorhash,
            policy,
        } => {
            let local_path = account.local_dir.join(&rel_path);

            // Nunca aplicar resolución de conflicto de archivo sobre una carpeta local (ej. carpetas compartidas remoteItem)
            if local_path.is_dir() {
                let local_mtime = file_mtime_secs(&local_path).unwrap_or(remote_mtime);
                return Ok(TransferOutcome::SkippedHashMatch(SyncItem {
                    account: account.name.clone(),
                    rel_path,
                    remote_id,
                    is_dir: true,
                    size: 0,
                    local_mtime,
                    remote_mtime,
                    etag,
                    ctag,
                    quickxorhash: None,
                    local_present: true,
                }));
            }

            // Fast-path sin leer el disco: si tamaño y fecha (±2s) coinciden, ya está emparejado
            if let Ok(meta) = tokio::fs::metadata(&local_path).await {
                let local_mtime = file_mtime_secs(&local_path).unwrap_or(0);
                if meta.len() == size && (local_mtime - remote_mtime).abs() <= 2 {
                    return Ok(TransferOutcome::SkippedHashMatch(SyncItem {
                        account: account.name.clone(),
                        rel_path,
                        remote_id,
                        is_dir: false,
                        size,
                        local_mtime,
                        remote_mtime,
                        etag,
                        ctag,
                        quickxorhash,
                        local_present: true,
                    }));
                }
            }

            // Si difiere la fecha, verificar QuickXorHash en spawn_blocking sin bloquear tokio
            if verify_hashes && local_path.exists() {
                if let Some(ref rhash) = quickxorhash {
                    let p_clone = local_path.clone();
                    if let Ok(Ok(lhash)) =
                        tokio::task::spawn_blocking(move || file_quickxorhash(&p_clone)).await
                    {
                        if &lhash == rhash {
                            let local_mtime = file_mtime_secs(&local_path).unwrap_or(remote_mtime);
                            return Ok(TransferOutcome::SkippedHashMatch(SyncItem {
                                account: account.name.clone(),
                                rel_path,
                                remote_id,
                                is_dir: false,
                                size,
                                local_mtime,
                                remote_mtime,
                                etag,
                                ctag,
                                quickxorhash,
                                local_present: true,
                            }));
                        }
                    }
                }
            }

            warn!(
                "[{}] Conflicto detectado en '{rel_path}' (política: {:?})",
                account.name, policy
            );

            match policy {
                ConflictPolicy::Skip => Ok(TransferOutcome::SkippedConflict(rel_path)),
                ConflictPolicy::LocalWins => {
                    let remote_full = join_remote_root(&account.remote_root, &rel_path);
                    let uploaded = graph
                        .upload_file_throttled(&local_path, &remote_full, threshold, chunk_size, max_up_kbps)
                        .await?;
                    let local_mtime = file_mtime_secs(&local_path).unwrap_or(0);
                    Ok(TransferOutcome::ConflictResolved(
                        SyncItem {
                            account: account.name.clone(),
                            rel_path,
                            remote_id: uploaded.id.clone(),
                            is_dir: false,
                            size: uploaded.size,
                            local_mtime,
                            remote_mtime: uploaded.remote_mtime_secs(),
                            etag: uploaded.e_tag.clone(),
                            ctag: uploaded.c_tag.clone(),
                            quickxorhash: uploaded.quickxorhash().map(|s| s.to_string()),
                            local_present: true,
                        },
                        None,
                    ))
                }
                ConflictPolicy::RemoteWins => {
                    graph.download_file_throttled(&remote_id, &local_path, max_down_kbps).await?;
                    let local_mtime = file_mtime_secs(&local_path).unwrap_or(remote_mtime);
                    Ok(TransferOutcome::ConflictResolved(
                        SyncItem {
                            account: account.name.clone(),
                            rel_path,
                            remote_id,
                            is_dir: false,
                            size,
                            local_mtime,
                            remote_mtime,
                            etag,
                            ctag,
                            quickxorhash,
                            local_present: true,
                        },
                        None,
                    ))
                }
                ConflictPolicy::RenameLocal => {
                    let conflict_path = make_conflict_path(&local_path);
                    tokio::fs::rename(&local_path, &conflict_path).await?;
                    info!(
                        "[{}] Copia local preservada en '{}'",
                        account.name,
                        conflict_path.display()
                    );
                    graph.download_file_throttled(&remote_id, &local_path, max_down_kbps).await?;
                    let local_mtime = file_mtime_secs(&local_path).unwrap_or(remote_mtime);
                    Ok(TransferOutcome::ConflictResolved(
                        SyncItem {
                            account: account.name.clone(),
                            rel_path,
                            remote_id,
                            is_dir: false,
                            size,
                            local_mtime,
                            remote_mtime,
                            etag,
                            ctag,
                            quickxorhash,
                            local_present: true,
                        },
                        Some(conflict_path.to_string_lossy().to_string()),
                    ))
                }
            }
        }
        _ => unreachable!(),
    }
}

fn cleanup_orphan_tmps(root: &Path) {
    for entry in walkdir::WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .flatten()
    {
        if entry.file_type().is_file() {
            if let Some(name) = entry.file_name().to_str() {
                if name.ends_with(".lapidrive_tmp") {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
    }
}

fn make_conflict_path(orig: &Path) -> PathBuf {
    let stamp = Utc::now().format("%Y%m%d-%H%M%S");
    let stem = orig
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("archivo");
    let new_name = match orig.extension().and_then(|e| e.to_str()) {
        Some(ext) => format!("{stem} (conflicto {stamp}).{ext}"),
        None => format!("{stem} (conflicto {stamp})"),
    };
    orig.with_file_name(new_name)
}

fn file_mtime_secs(path: &Path) -> Option<i64> {
    std::fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs() as i64)
}

fn strip_remote_root(full_rel: &str, remote_root: &str) -> String {
    let norm = normalize_rel_path(full_rel);
    if remote_root.is_empty() {
        return norm;
    }
    let prefix = format!("{remote_root}/");
    if let Some(stripped) = norm.strip_prefix(&prefix) {
        stripped.to_string()
    } else if norm == remote_root {
        String::new()
    } else {
        norm
    }
}

fn join_remote_root(remote_root: &str, rel_path: &str) -> String {
    let root = normalize_rel_path(remote_root);
    let rel = normalize_rel_path(rel_path);
    if root.is_empty() {
        rel
    } else if rel.is_empty() {
        root
    } else {
        format!("{root}/{rel}")
    }
}
