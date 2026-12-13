use crate::config::ConflictPolicy;
use crate::state::SyncItem;
use crate::sync::scanner::LocalEntry;
use std::collections::{BTreeSet, HashMap};

#[derive(Debug, Clone)]
pub struct RemoteEntry {
    pub rel_path: String,
    pub remote_id: String,
    pub is_dir: bool,
    pub is_deleted: bool,
    pub size: u64,
    pub remote_mtime: i64,
    pub etag: Option<String>,
    pub ctag: Option<String>,
    pub quickxorhash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncAction {
    CreateRemoteDir {
        rel_path: String,
    },
    CreateLocalDir {
        rel_path: String,
        remote_id: String,
        remote_mtime: i64,
        etag: Option<String>,
        ctag: Option<String>,
    },
    /// Marca un elemento ya existente en disco y en OneDrive como `On-Prem` (`local_present = true`) en SQLite sin transferirlo.
    MarkOnPrem {
        rel_path: String,
        remote_id: String,
        is_dir: bool,
        size: u64,
        local_mtime: i64,
        remote_mtime: i64,
        etag: Option<String>,
        ctag: Option<String>,
        quickxorhash: Option<String>,
    },
    /// Registra o actualiza un elemento remoto en SQLite como `On-Cloud` (`local_present = false`) sin descargarlo.
    IndexCloudOnly {
        rel_path: String,
        remote_id: String,
        is_dir: bool,
        size: u64,
        remote_mtime: i64,
        etag: Option<String>,
        ctag: Option<String>,
        quickxorhash: Option<String>,
    },
    Upload {
        rel_path: String,
    },
    Download {
        rel_path: String,
        remote_id: String,
        size: u64,
        remote_mtime: i64,
        etag: Option<String>,
        ctag: Option<String>,
        quickxorhash: Option<String>,
    },
    DeleteLocal {
        rel_path: String,
        is_dir: bool,
    },
    DeleteRemote {
        rel_path: String,
        remote_id: String,
    },
    Conflict {
        rel_path: String,
        remote_id: String,
        size: u64,
        remote_mtime: i64,
        etag: Option<String>,
        ctag: Option<String>,
        quickxorhash: Option<String>,
        policy: ConflictPolicy,
    },
}

/// Reconciliación de 3 vías entre:
/// - `base`: último estado conocido en SQLite
/// - `local`: estado actual en disco (On-Prem real, excluyendo placeholders cloud-only)
/// - `remote_delta`: cambios devueltos por `/delta` (o snapshot completo si `is_full_remote_scan`)
/// - `auto_download_new_remote`: si es `false`, los archivos remotos que no están en disco se indexan
///   como `On-Cloud` (`IndexCloudOnly`) en lugar de descargarse masivamente.
pub fn build_plan(
    base: &HashMap<String, SyncItem>,
    local: &HashMap<String, LocalEntry>,
    remote_delta: &HashMap<String, RemoteEntry>,
    is_full_remote_scan: bool,
    policy: ConflictPolicy,
    auto_download_new_remote: bool,
) -> Vec<SyncAction> {
    let mut all_paths: BTreeSet<&str> = BTreeSet::new();
    for k in base.keys() {
        all_paths.insert(k.as_str());
    }
    for k in local.keys() {
        all_paths.insert(k.as_str());
    }
    for k in remote_delta.keys() {
        all_paths.insert(k.as_str());
    }

    let mut actions = Vec::new();

    for path in all_paths {
        let b = base.get(path);
        let l = local.get(path);
        let r = remote_delta.get(path);

        let (remote_changed, remote_deleted, remote_present) = match r {
            Some(re) if re.is_deleted => (true, true, None),
            Some(re) => {
                let changed = match b {
                    None => true,
                    Some(prev) => {
                        prev.etag != re.etag
                            || prev.size != re.size
                            || prev.remote_mtime != re.remote_mtime
                            || prev.quickxorhash != re.quickxorhash
                    }
                };
                (changed, false, Some(re))
            }
            None => {
                if is_full_remote_scan && b.is_some() {
                    (true, true, None)
                } else {
                    (false, false, None)
                }
            }
        };

        let (local_changed, local_deleted) = match (b, l) {
            (None, Some(_)) => (true, false),
            (None, None) => (false, false),
            // Si el ítem era On-Cloud (`local_present == false`), su ausencia en disco NO es un borrado local
            (Some(prev), None) if !prev.local_present => (false, false),
            (Some(_), None) => (true, true),
            (Some(prev), Some(curr)) => {
                let changed = !prev.local_present
                    || prev.is_dir != curr.is_dir
                    || (!curr.is_dir && (prev.size != curr.size || prev.local_mtime != curr.mtime));
                (changed, false)
            }
        };

        match (b, l, remote_present, remote_deleted) {
            // 1. Nuevo solo en local (On-Prem) -> subir a la nube
            (None, Some(loc), None, _) => {
                if loc.is_dir {
                    actions.push(SyncAction::CreateRemoteDir {
                        rel_path: loc.rel_path.clone(),
                    });
                } else {
                    actions.push(SyncAction::Upload {
                        rel_path: loc.rel_path.clone(),
                    });
                }
            }

            // 2. Nuevo solo en remoto -> si auto_download = false, indexar como On-Cloud sin descargar
            (None, None, Some(rem), false) => {
                if !auto_download_new_remote {
                    actions.push(SyncAction::IndexCloudOnly {
                        rel_path: rem.rel_path.clone(),
                        remote_id: rem.remote_id.clone(),
                        is_dir: rem.is_dir,
                        size: rem.size,
                        remote_mtime: rem.remote_mtime,
                        etag: rem.etag.clone(),
                        ctag: rem.ctag.clone(),
                        quickxorhash: rem.quickxorhash.clone(),
                    });
                } else if rem.is_dir {
                    actions.push(SyncAction::CreateLocalDir {
                        rel_path: rem.rel_path.clone(),
                        remote_id: rem.remote_id.clone(),
                        remote_mtime: rem.remote_mtime,
                        etag: rem.etag.clone(),
                        ctag: rem.ctag.clone(),
                    });
                } else {
                    actions.push(SyncAction::Download {
                        rel_path: rem.rel_path.clone(),
                        remote_id: rem.remote_id.clone(),
                        size: rem.size,
                        remote_mtime: rem.remote_mtime,
                        etag: rem.etag.clone(),
                        ctag: rem.ctag.clone(),
                        quickxorhash: rem.quickxorhash.clone(),
                    });
                }
            }

            // 3. Ya existe tanto en local como en remoto (primera indexación de carpeta OneDrive existente)
            (None, Some(loc), Some(rem), false) => {
                if loc.is_dir || rem.is_dir {
                    actions.push(SyncAction::MarkOnPrem {
                        rel_path: rem.rel_path.clone(),
                        remote_id: rem.remote_id.clone(),
                        is_dir: true,
                        size: 0,
                        local_mtime: loc.mtime,
                        remote_mtime: rem.remote_mtime,
                        etag: rem.etag.clone(),
                        ctag: rem.ctag.clone(),
                        quickxorhash: None,
                    });
                } else {
                    // El ejecutor verifica tamaño/fecha y QuickXorHash primero: si coincide, solo lo indexa On-Prem sin transferir
                    actions.push(SyncAction::Conflict {
                        rel_path: rem.rel_path.clone(),
                        remote_id: rem.remote_id.clone(),
                        size: rem.size,
                        remote_mtime: rem.remote_mtime,
                        etag: rem.etag.clone(),
                        ctag: rem.ctag.clone(),
                        quickxorhash: rem.quickxorhash.clone(),
                        policy,
                    });
                }
            }

            // 4. Era On-Cloud y cambió en remoto -> actualizar metadatos On-Cloud sin descargar
            (Some(prev), None, Some(rem), false) if !prev.local_present && remote_changed => {
                actions.push(SyncAction::IndexCloudOnly {
                    rel_path: rem.rel_path.clone(),
                    remote_id: rem.remote_id.clone(),
                    is_dir: rem.is_dir,
                    size: rem.size,
                    remote_mtime: rem.remote_mtime,
                    etag: rem.etag.clone(),
                    ctag: rem.ctag.clone(),
                    quickxorhash: rem.quickxorhash.clone(),
                });
            }

            // 5. Era On-Cloud y se borró en remoto -> limpiar de SQLite (DeleteLocal lo elimina de DB sin error)
            (Some(prev), None, None, true) if !prev.local_present => {
                actions.push(SyncAction::DeleteLocal {
                    rel_path: prev.rel_path.clone(),
                    is_dir: prev.is_dir,
                });
            }

            // 6. Existía On-Prem, borrado en local y sin cambios en remoto -> borrar remoto
            (Some(prev), None, _, false) if local_deleted && !remote_changed => {
                actions.push(SyncAction::DeleteRemote {
                    rel_path: prev.rel_path.clone(),
                    remote_id: prev.remote_id.clone(),
                });
            }

            // 7. Existía On-Prem, borrado en remoto y sin cambios en local -> borrar local
            (Some(_), Some(loc), None, true) if !local_changed => {
                actions.push(SyncAction::DeleteLocal {
                    rel_path: loc.rel_path.clone(),
                    is_dir: loc.is_dir,
                });
            }

            // 8. Existía en base, borrado en remoto pero modificado en local -> subir de nuevo
            (Some(_), Some(loc), None, true) if local_changed => {
                if loc.is_dir {
                    actions.push(SyncAction::CreateRemoteDir {
                        rel_path: loc.rel_path.clone(),
                    });
                } else {
                    actions.push(SyncAction::Upload {
                        rel_path: loc.rel_path.clone(),
                    });
                }
            }

            // 9. Existía On-Prem, borrado en local pero modificado en remoto -> descargar o indexar
            (Some(prev), None, Some(rem), false) if prev.local_present && remote_changed => {
                if !auto_download_new_remote {
                    actions.push(SyncAction::IndexCloudOnly {
                        rel_path: rem.rel_path.clone(),
                        remote_id: rem.remote_id.clone(),
                        is_dir: rem.is_dir,
                        size: rem.size,
                        remote_mtime: rem.remote_mtime,
                        etag: rem.etag.clone(),
                        ctag: rem.ctag.clone(),
                        quickxorhash: rem.quickxorhash.clone(),
                    });
                } else if rem.is_dir {
                    actions.push(SyncAction::CreateLocalDir {
                        rel_path: rem.rel_path.clone(),
                        remote_id: rem.remote_id.clone(),
                        remote_mtime: rem.remote_mtime,
                        etag: rem.etag.clone(),
                        ctag: rem.ctag.clone(),
                    });
                } else {
                    actions.push(SyncAction::Download {
                        rel_path: rem.rel_path.clone(),
                        remote_id: rem.remote_id.clone(),
                        size: rem.size,
                        remote_mtime: rem.remote_mtime,
                        etag: rem.etag.clone(),
                        ctag: rem.ctag.clone(),
                        quickxorhash: rem.quickxorhash.clone(),
                    });
                }
            }

            // 10. Era On-Cloud en el índice pero ahora existe localmente en disco (ej. al cambiar a carpeta OneDrive existente)
            (Some(prev), Some(loc), _, false) if !prev.local_present && !remote_changed => {
                if loc.is_dir && prev.is_dir {
                    actions.push(SyncAction::MarkOnPrem {
                        rel_path: prev.rel_path.clone(),
                        remote_id: prev.remote_id.clone(),
                        is_dir: true,
                        size: 0,
                        local_mtime: loc.mtime,
                        remote_mtime: prev.remote_mtime,
                        etag: prev.etag.clone(),
                        ctag: prev.ctag.clone(),
                        quickxorhash: None,
                    });
                } else if !loc.is_dir && loc.size == prev.size {
                    // Mismo tamaño que el índice remoto: reconciliar como On-Prem sin re-subir masivamente
                    actions.push(SyncAction::MarkOnPrem {
                        rel_path: prev.rel_path.clone(),
                        remote_id: prev.remote_id.clone(),
                        is_dir: false,
                        size: prev.size,
                        local_mtime: loc.mtime,
                        remote_mtime: prev.remote_mtime,
                        etag: prev.etag.clone(),
                        ctag: prev.ctag.clone(),
                        quickxorhash: prev.quickxorhash.clone(),
                    });
                } else if !loc.is_dir {
                    actions.push(SyncAction::Upload {
                        rel_path: loc.rel_path.clone(),
                    });
                }
            }

            // 10b. Modificado solo en local (ya era On-Prem) -> subir
            (Some(prev), Some(loc), _, false) if prev.local_present && local_changed && !remote_changed => {
                if !loc.is_dir {
                    actions.push(SyncAction::Upload {
                        rel_path: loc.rel_path.clone(),
                    });
                }
            }

            // 11. Modificado solo en remoto (y existe On-Prem) -> actualizar copia local
            (Some(_), Some(_), Some(rem), false) if remote_changed && !local_changed => {
                if !rem.is_dir {
                    actions.push(SyncAction::Download {
                        rel_path: rem.rel_path.clone(),
                        remote_id: rem.remote_id.clone(),
                        size: rem.size,
                        remote_mtime: rem.remote_mtime,
                        etag: rem.etag.clone(),
                        ctag: rem.ctag.clone(),
                        quickxorhash: rem.quickxorhash.clone(),
                    });
                }
            }

            // 12. Modificado en ambos lados -> conflicto (el ejecutor verificará hashes antes)
            (Some(_), Some(loc), Some(rem), false) if local_changed && remote_changed => {
                if !loc.is_dir && !rem.is_dir {
                    actions.push(SyncAction::Conflict {
                        rel_path: rem.rel_path.clone(),
                        remote_id: rem.remote_id.clone(),
                        size: rem.size,
                        remote_mtime: rem.remote_mtime,
                        etag: rem.etag.clone(),
                        ctag: rem.ctag.clone(),
                        quickxorhash: rem.quickxorhash.clone(),
                        policy,
                    });
                }
            }

            _ => {}
        }
    }

    actions.sort_by(|a, b| {
        action_priority(a)
            .cmp(&action_priority(b))
            .then_with(|| match (a, b) {
                (SyncAction::DeleteLocal { rel_path: pa, .. }, SyncAction::DeleteLocal { rel_path: pb, .. })
                | (SyncAction::DeleteRemote { rel_path: pa, .. }, SyncAction::DeleteRemote { rel_path: pb, .. }) => {
                    pb.matches('/').count().cmp(&pa.matches('/').count())
                }
                _ => action_path(a)
                    .matches('/')
                    .count()
                    .cmp(&action_path(b).matches('/').count()),
            })
    });

    actions
}

fn action_priority(a: &SyncAction) -> u8 {
    match a {
        SyncAction::MarkOnPrem { .. }
        | SyncAction::IndexCloudOnly { .. }
        | SyncAction::CreateRemoteDir { .. }
        | SyncAction::CreateLocalDir { .. } => 0,
        SyncAction::Upload { .. }
        | SyncAction::Download { .. }
        | SyncAction::Conflict { .. } => 1,
        SyncAction::DeleteLocal { .. } | SyncAction::DeleteRemote { .. } => 2,
    }
}

fn action_path(a: &SyncAction) -> &str {
    match a {
        SyncAction::MarkOnPrem { rel_path, .. }
        | SyncAction::IndexCloudOnly { rel_path, .. }
        | SyncAction::CreateRemoteDir { rel_path }
        | SyncAction::CreateLocalDir { rel_path, .. }
        | SyncAction::Upload { rel_path }
        | SyncAction::Download { rel_path, .. }
        | SyncAction::DeleteLocal { rel_path, .. }
        | SyncAction::DeleteRemote { rel_path, .. }
        | SyncAction::Conflict { rel_path, .. } => rel_path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_item(path: &str, mtime: i64, size: u64, etag: &str, local_present: bool) -> SyncItem {
        SyncItem {
            account: "acc".into(),
            rel_path: path.into(),
            remote_id: format!("id_{path}"),
            is_dir: false,
            size,
            local_mtime: mtime,
            remote_mtime: mtime,
            etag: Some(etag.into()),
            ctag: None,
            quickxorhash: Some("hash_base".into()),
            local_present,
        }
    }

    #[test]
    fn plans_new_local_upload_and_new_remote_download_when_auto_download_on() {
        let base = HashMap::new();
        let mut local = HashMap::new();
        local.insert(
            "local.txt".into(),
            LocalEntry {
                rel_path: "local.txt".into(),
                is_dir: false,
                size: 10,
                mtime: 100,
            },
        );
        let mut remote = HashMap::new();
        remote.insert(
            "remote.txt".into(),
            RemoteEntry {
                rel_path: "remote.txt".into(),
                remote_id: "r1".into(),
                is_dir: false,
                is_deleted: false,
                size: 20,
                remote_mtime: 200,
                etag: Some("e1".into()),
                ctag: None,
                quickxorhash: None,
            },
        );

        let plan = build_plan(&base, &local, &remote, true, ConflictPolicy::RenameLocal, true);
        assert_eq!(plan.len(), 2);
        assert!(plan.iter().any(|a| matches!(a, SyncAction::Upload { rel_path } if rel_path == "local.txt")));
        assert!(plan.iter().any(|a| matches!(a, SyncAction::Download { rel_path, .. } if rel_path == "remote.txt")));
    }

    #[test]
    fn indexes_cloud_only_without_downloading_when_auto_download_off() {
        let mut base = HashMap::new();
        base.insert(
            "already_cloud.pdf".into(),
            base_item("already_cloud.pdf", 0, 500, "e_old", false),
        );
        let local = HashMap::new();
        let mut remote = HashMap::new();
        remote.insert(
            "new_cloud.pdf".into(),
            RemoteEntry {
                rel_path: "new_cloud.pdf".into(),
                remote_id: "r_new".into(),
                is_dir: false,
                is_deleted: false,
                size: 1024,
                remote_mtime: 200,
                etag: Some("e2".into()),
                ctag: None,
                quickxorhash: None,
            },
        );

        let plan = build_plan(&base, &local, &remote, false, ConflictPolicy::RenameLocal, false);
        assert!(plan.iter().any(|a| matches!(a, SyncAction::IndexCloudOnly { rel_path, .. } if rel_path == "new_cloud.pdf")));
        assert!(!plan.iter().any(|a| matches!(a, SyncAction::Download { .. })));
        assert!(!plan.iter().any(|a| matches!(a, SyncAction::DeleteRemote { .. })));
    }

    #[test]
    fn plans_deletes_and_conflicts() {
        let mut base = HashMap::new();
        base.insert("del_local.txt".into(), base_item("del_local.txt", 100, 10, "e1", true));
        base.insert("del_remote.txt".into(), base_item("del_remote.txt", 100, 10, "e2", true));
        base.insert("both.txt".into(), base_item("both.txt", 100, 10, "e3", true));

        let mut local = HashMap::new();
        local.insert(
            "del_remote.txt".into(),
            LocalEntry {
                rel_path: "del_remote.txt".into(),
                is_dir: false,
                size: 10,
                mtime: 100,
            },
        );
        local.insert(
            "both.txt".into(),
            LocalEntry {
                rel_path: "both.txt".into(),
                is_dir: false,
                size: 15,
                mtime: 150,
            },
        );

        let mut remote = HashMap::new();
        remote.insert(
            "del_remote.txt".into(),
            RemoteEntry {
                rel_path: "del_remote.txt".into(),
                remote_id: "id_del_remote.txt".into(),
                is_dir: false,
                is_deleted: true,
                size: 0,
                remote_mtime: 200,
                etag: None,
                ctag: None,
                quickxorhash: None,
            },
        );
        remote.insert(
            "both.txt".into(),
            RemoteEntry {
                rel_path: "both.txt".into(),
                remote_id: "id_both.txt".into(),
                is_dir: false,
                is_deleted: false,
                size: 25,
                remote_mtime: 200,
                etag: Some("e3_new".into()),
                ctag: None,
                quickxorhash: Some("hash_new".into()),
            },
        );

        let plan = build_plan(&base, &local, &remote, false, ConflictPolicy::RenameLocal, false);
        assert!(plan.iter().any(|a| matches!(a, SyncAction::DeleteRemote { rel_path, .. } if rel_path == "del_local.txt")));
        assert!(plan.iter().any(|a| matches!(a, SyncAction::DeleteLocal { rel_path, .. } if rel_path == "del_remote.txt")));
        assert!(plan.iter().any(|a| matches!(a, SyncAction::Conflict { rel_path, .. } if rel_path == "both.txt")));
    }
}
