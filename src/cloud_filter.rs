use crate::error::{LapiError, Result};
use crate::graph::GraphClient;
use crate::state::SyncItem;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tracing::{debug, error, info};

pub fn sync_root_id(account: &str) -> String {
    format!("LapiDrive!{account}")
}

#[cfg(target_os = "windows")]
mod win_impl {
    use super::*;
    use crate::graph::GRAPH_BASE;
    use futures_util::StreamExt;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{Interface, HSTRING, PCWSTR};
    use windows::Storage::Provider::{
        StorageProviderHydrationPolicy, StorageProviderHydrationPolicyModifier,
        StorageProviderInSyncPolicy, StorageProviderPopulationPolicy,
        StorageProviderSyncRootInfo, StorageProviderSyncRootManager,
    };
    use windows::Storage::{IStorageFolder, StorageFolder};
    use windows::Storage::Streams::DataWriter;
    use windows::Win32::Foundation::{CloseHandle, HANDLE, NTSTATUS};
    use windows::Win32::Storage::CloudFilters::{
        CfConnectSyncRoot, CfConvertToPlaceholder, CfCreatePlaceholders, CfDisconnectSyncRoot,
        CfExecute, CfSetInSyncState, CF_CALLBACK_INFO, CF_CALLBACK_PARAMETERS,
        CF_CALLBACK_REGISTRATION, CF_CALLBACK_TYPE_FETCH_DATA, CF_CALLBACK_TYPE_FETCH_PLACEHOLDERS,
        CF_CALLBACK_TYPE_NONE, CF_CONNECTION_KEY, CF_CONNECT_FLAG_BLOCK_SELF_IMPLICIT_HYDRATION,
        CF_CONNECT_FLAG_REQUIRE_FULL_FILE_PATH, CF_CONNECT_FLAG_REQUIRE_PROCESS_INFO,
        CF_CONVERT_FLAG_MARK_IN_SYNC, CF_FS_METADATA, CF_IN_SYNC_STATE_IN_SYNC,
        CF_OPERATION_INFO, CF_OPERATION_PARAMETERS, CF_OPERATION_PARAMETERS_0,
        CF_OPERATION_PARAMETERS_0_6, CF_OPERATION_PARAMETERS_0_7,
        CF_OPERATION_TRANSFER_DATA_FLAG_NONE,
        CF_OPERATION_TRANSFER_PLACEHOLDERS_FLAG_DISABLE_ON_DEMAND_POPULATION,
        CF_OPERATION_TYPE_TRANSFER_DATA, CF_OPERATION_TYPE_TRANSFER_PLACEHOLDERS,
        CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC, CF_PLACEHOLDER_CREATE_INFO,
        CF_SET_IN_SYNC_FLAG_NONE,
    };
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_BASIC_INFO,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, OPEN_EXISTING,
    };
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

    fn to_wide_null(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn unix_to_filetime(unix_secs: i64) -> i64 {
        if unix_secs <= 0 {
            return 0;
        }
        (unix_secs + 11_644_473_600) * 10_000_000
    }

    fn init_com() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
    }

    pub fn is_registered(account: &str) -> bool {
        init_com();
        let id = HSTRING::from(sync_root_id(account));
        StorageProviderSyncRootManager::GetSyncRootInformationForId(&id).is_ok()
    }

    pub fn register(account: &str, local_dir: &Path) -> Result<String> {
        init_com();
        std::fs::create_dir_all(local_dir)?;
        let abs_dir = std::fs::canonicalize(local_dir).unwrap_or_else(|_| local_dir.to_path_buf());
        // Quitar prefijo verbatim `\\?\` que WinRT StorageFolder no acepta
        let clean_dir = abs_dir
            .to_string_lossy()
            .trim_start_matches(r"\\?\")
            .to_string();

        let folder = StorageFolder::GetFolderFromPathAsync(&HSTRING::from(&clean_dir))
            .map_err(|e| LapiError::Sync(format!("No se pudo abrir carpeta '{clean_dir}': {e}")))?
            .get()
            .map_err(|e| LapiError::Sync(format!("Error obteniendo StorageFolder: {e}")))?;

        let info = StorageProviderSyncRootInfo::new()
            .map_err(|e| LapiError::Sync(format!("Error creando SyncRootInfo: {e}")))?;

        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("LapiDrive-UI.exe"));
        let icon_res = format!("{},0", exe.display());

        info.SetId(&HSTRING::from(sync_root_id(account)))
            .map_err(|e| LapiError::Sync(e.to_string()))?;
        let ifolder: IStorageFolder = folder
            .cast()
            .map_err(|e| LapiError::Sync(format!("Error convirtiendo a IStorageFolder: {e}")))?;
        info.SetPath(&ifolder)
            .map_err(|e| LapiError::Sync(e.to_string()))?;
        info.SetDisplayNameResource(&HSTRING::from(format!("LapiDrive ({account})")))
            .map_err(|e| LapiError::Sync(e.to_string()))?;
        info.SetIconResource(&HSTRING::from(icon_res))
            .map_err(|e| LapiError::Sync(e.to_string()))?;
        info.SetHydrationPolicy(StorageProviderHydrationPolicy::Full)
            .map_err(|e| LapiError::Sync(e.to_string()))?;
        info.SetHydrationPolicyModifier(
            StorageProviderHydrationPolicyModifier::AutoDehydrationAllowed,
        )
        .map_err(|e| LapiError::Sync(e.to_string()))?;
        info.SetPopulationPolicy(StorageProviderPopulationPolicy::Full)
            .map_err(|e| LapiError::Sync(e.to_string()))?;
        info.SetInSyncPolicy(
            StorageProviderInSyncPolicy::FileLastWriteTime
                | StorageProviderInSyncPolicy::DirectoryLastWriteTime,
        )
        .map_err(|e| LapiError::Sync(e.to_string()))?;
        info.SetVersion(&HSTRING::from("0.1.0"))
            .map_err(|e| LapiError::Sync(e.to_string()))?;
        info.SetShowSiblingsAsGroup(false)
            .map_err(|e| LapiError::Sync(e.to_string()))?;

        if let Ok(writer) = DataWriter::new() {
            let _ = writer.WriteString(&HSTRING::from(account));
            if let Ok(buf) = writer.DetachBuffer() {
                let _ = info.SetContext(&buf);
            }
        }

        StorageProviderSyncRootManager::Register(&info).map_err(|e| {
            LapiError::Sync(format!(
                "No se pudo registrar el SyncRoot de Windows en '{clean_dir}' ({e}). \
                 Si esa carpeta todavía está vinculada al OneDrive oficial de Microsoft, \
                 cambia la carpeta local de LapiDrive en Ajustes (ej. C:\\Users\\TuUsuario\\LapiDrive) \
                 o desvincula primero OneDrive oficial."
            ))
        })?;

        info!("Cloud Filter SyncRoot registrado para '{account}' en '{clean_dir}'.");
        Ok(format!(
            "Cloud Filter activado en '{clean_dir}'. Ahora el Explorador de Windows mostrará LapiDrive y los íconos de estado."
        ))
    }

    pub fn unregister(account: &str) -> Result<String> {
        init_com();
        let id = HSTRING::from(sync_root_id(account));
        if StorageProviderSyncRootManager::GetSyncRootInformationForId(&id).is_ok() {
            StorageProviderSyncRootManager::Unregister(&id)
                .map_err(|e| LapiError::Sync(format!("Error desregistrando SyncRoot: {e}")))?;
        }
        Ok(format!("Cloud Filter desactivado para '{account}'."))
    }

    struct CallbackContext {
        account_name: String,
        graph: GraphClient,
        rt_handle: tokio::runtime::Handle,
        db_path: PathBuf,
    }

    /// Responde de inmediato cuando Windows pide poblar una carpeta heredada de OneDrive,
    /// marcándola como poblada para evitar bloqueos de `cldflt.sys` al listar directorios.
    unsafe extern "system" fn on_fetch_placeholders(
        callback_info: *const CF_CALLBACK_INFO,
        _callback_params: *const CF_CALLBACK_PARAMETERS,
    ) {
        if callback_info.is_null() {
            return;
        }
        let info = &*callback_info;
        let op_info = CF_OPERATION_INFO {
            StructSize: std::mem::size_of::<CF_OPERATION_INFO>() as u32,
            Type: CF_OPERATION_TYPE_TRANSFER_PLACEHOLDERS,
            ConnectionKey: info.ConnectionKey,
            TransferKey: info.TransferKey,
            ..Default::default()
        };
        let mut op_params = CF_OPERATION_PARAMETERS {
            ParamSize: std::mem::size_of::<CF_OPERATION_PARAMETERS>() as u32,
            Anonymous: CF_OPERATION_PARAMETERS_0 {
                TransferPlaceholders: CF_OPERATION_PARAMETERS_0_7 {
                    Flags: CF_OPERATION_TRANSFER_PLACEHOLDERS_FLAG_DISABLE_ON_DEMAND_POPULATION,
                    CompletionStatus: NTSTATUS(0),
                    PlaceholderTotalCount: 0,
                    PlaceholderArray: std::ptr::null_mut(),
                    PlaceholderCount: 0,
                    EntriesProcessed: 0,
                },
            },
        };
        let _ = CfExecute(&op_info, &mut op_params);
    }

    unsafe extern "system" fn on_fetch_data(
        callback_info: *const CF_CALLBACK_INFO,
        callback_params: *const CF_CALLBACK_PARAMETERS,
    ) {
        if callback_info.is_null() || callback_params.is_null() {
            return;
        }
        let info = &*callback_info;
        let params = &*callback_params;

        if info.CallbackContext.is_null()
            || info.FileIdentity.is_null()
            || info.FileIdentityLength == 0
        {
            return;
        }

        let ctx = &*(info.CallbackContext as *const CallbackContext);
        let id_slice = std::slice::from_raw_parts(
            info.FileIdentity as *const u8,
            info.FileIdentityLength as usize,
        );
        let remote_id = match std::str::from_utf8(id_slice) {
            Ok(s) => s.to_string(),
            Err(_) => return,
        };

        let fetch = params.Anonymous.FetchData;
        let req_offset = fetch.RequiredFileOffset;
        let req_len = fetch.RequiredLength;

        debug!(
            "[cfapi] Hidratando bajo demanda remote_id={remote_id} offset={req_offset} len={req_len}"
        );

        let conn_key = info.ConnectionKey;
        let transfer_key = info.TransferKey;
        let graph = ctx.graph.clone();

        let remote_id_for_dl = remote_id.clone();
        let res: Result<()> = ctx.rt_handle.block_on(async move {
            let url = format!("{GRAPH_BASE}/me/drive/items/{remote_id_for_dl}/content");
            let resp = graph
                .send_with_retry(|c, tok| {
                    let mut req = c.get(&url).bearer_auth(tok);
                    if req_offset > 0 || req_len > 0 {
                        let end = req_offset.saturating_add(req_len).saturating_sub(1);
                        req = req.header("Range", format!("bytes={req_offset}-{end}"));
                    }
                    req
                })
                .await?;

            let mut stream = resp.bytes_stream();
            let mut current_offset = req_offset;

            while let Some(chunk) = stream.next().await {
                let bytes = chunk?;
                if bytes.is_empty() {
                    continue;
                }
                let op_info = CF_OPERATION_INFO {
                    StructSize: std::mem::size_of::<CF_OPERATION_INFO>() as u32,
                    Type: CF_OPERATION_TYPE_TRANSFER_DATA,
                    ConnectionKey: conn_key,
                    TransferKey: transfer_key,
                    ..Default::default()
                };
                let mut op_params = CF_OPERATION_PARAMETERS {
                    ParamSize: std::mem::size_of::<CF_OPERATION_PARAMETERS>() as u32,
                    Anonymous: CF_OPERATION_PARAMETERS_0 {
                        TransferData: CF_OPERATION_PARAMETERS_0_6 {
                            Flags: CF_OPERATION_TRANSFER_DATA_FLAG_NONE,
                            CompletionStatus: NTSTATUS(0),
                            Buffer: bytes.as_ptr() as *const c_void,
                            Offset: current_offset,
                            Length: bytes.len() as i64,
                        },
                    },
                };
                CfExecute(&op_info, &mut op_params)
                    .map_err(|e| LapiError::Sync(format!("CfExecute error: {e}")))?;
                current_offset += bytes.len() as i64;
            }
            Ok(())
        });

        if let Err(e) = res {
            error!("[cfapi] Error hidratando '{remote_id}': {e}");
            let op_info = CF_OPERATION_INFO {
                StructSize: std::mem::size_of::<CF_OPERATION_INFO>() as u32,
                Type: CF_OPERATION_TYPE_TRANSFER_DATA,
                ConnectionKey: conn_key,
                TransferKey: transfer_key,
                ..Default::default()
            };
            let mut op_params = CF_OPERATION_PARAMETERS {
                ParamSize: std::mem::size_of::<CF_OPERATION_PARAMETERS>() as u32,
                Anonymous: CF_OPERATION_PARAMETERS_0 {
                    TransferData: CF_OPERATION_PARAMETERS_0_6 {
                        Flags: CF_OPERATION_TRANSFER_DATA_FLAG_NONE,
                        // STATUS_CLOUD_FILE_UNSUCCESSFUL = 0xC000CF0C
                        CompletionStatus: NTSTATUS(0xC000_CF0Cu32 as i32),
                        Buffer: std::ptr::null(),
                        Offset: req_offset,
                        Length: req_len,
                    },
                },
            };
            let _ = CfExecute(&op_info, &mut op_params);
        } else if let Ok(db) = crate::state::StateDb::open(&ctx.db_path) {
            if let Ok(items) = db.list_items(&ctx.account_name) {
                if let Some(mut found) = items.into_values().find(|i| i.remote_id == remote_id) {
                    found.local_present = true;
                    let _ = db.upsert_item(&found);
                }
            }
        }
    }

    pub struct CloudFilterProvider {
        connection_key: CF_CONNECTION_KEY,
        ctx_ptr: *mut CallbackContext,
    }

    unsafe impl Send for CloudFilterProvider {}
    unsafe impl Sync for CloudFilterProvider {}

    impl CloudFilterProvider {
        pub fn connect(
            account_name: String,
            local_dir: &Path,
            graph: GraphClient,
            rt_handle: tokio::runtime::Handle,
            db_path: PathBuf,
        ) -> Result<Self> {
            let clean_dir = std::fs::canonicalize(local_dir)
                .unwrap_or_else(|_| local_dir.to_path_buf());
            let clean_str = clean_dir
                .to_string_lossy()
                .trim_start_matches(r"\\?\")
                .to_string();
            let wide_dir = to_wide_null(std::ffi::OsStr::new(&clean_str));

            let ctx = Box::new(CallbackContext {
                account_name: account_name.clone(),
                graph,
                rt_handle,
                db_path,
            });
            let ctx_ptr = Box::into_raw(ctx);

            let callbacks = [
                CF_CALLBACK_REGISTRATION {
                    Type: CF_CALLBACK_TYPE_FETCH_DATA,
                    Callback: Some(on_fetch_data),
                },
                CF_CALLBACK_REGISTRATION {
                    Type: CF_CALLBACK_TYPE_FETCH_PLACEHOLDERS,
                    Callback: Some(on_fetch_placeholders),
                },
                CF_CALLBACK_REGISTRATION {
                    Type: CF_CALLBACK_TYPE_NONE,
                    Callback: None,
                },
            ];

            let conn_key = unsafe {
                CfConnectSyncRoot(
                    PCWSTR(wide_dir.as_ptr()),
                    callbacks.as_ptr(),
                    Some(ctx_ptr as *const c_void),
                    CF_CONNECT_FLAG_REQUIRE_PROCESS_INFO
                        | CF_CONNECT_FLAG_REQUIRE_FULL_FILE_PATH
                        | CF_CONNECT_FLAG_BLOCK_SELF_IMPLICIT_HYDRATION,
                )
            };

            match conn_key {
                Ok(key) => {
                    info!("[cfapi] Conectado SyncRoot para '{account_name}' en '{clean_str}'.");
                    Ok(Self {
                        connection_key: key,
                        ctx_ptr,
                    })
                }
                Err(e) => {
                    unsafe {
                        let _ = Box::from_raw(ctx_ptr);
                    }
                    Err(LapiError::Sync(format!(
                        "No se pudo conectar CfConnectSyncRoot en '{clean_str}': {e}"
                    )))
                }
            }
        }
    }

    impl Drop for CloudFilterProvider {
        fn drop(&mut self) {
            unsafe {
                let _ = CfDisconnectSyncRoot(self.connection_key);
                let _ = Box::from_raw(self.ctx_ptr);
            }
        }
    }

    /// Crea placeholders ☁ On-Cloud y marca ✓ In-Sync los archivos On-Prem para que
    /// el Explorador de Windows muestre los íconos en la columna "Estado".
    pub fn sync_placeholders(local_dir: &Path, items: &HashMap<String, SyncItem>) -> usize {
        let mut updated = 0usize;

        // Ordenar por profundidad ascendente para crear carpetas antes que sus archivos
        let mut sorted: Vec<&SyncItem> = items.values().collect();
        sorted.sort_by_key(|i| i.rel_path.matches('/').count());

        for (idx, item) in sorted.into_iter().enumerate() {
            // Ceder brevemente cada 100 elementos para no saturar NTFS/Explorador en carpetas enormes
            if idx > 0 && idx % 100 == 0 {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            let full_path = local_dir.join(&item.rel_path);

            if !item.local_present {
                // Crear placeholder ☁ On-Cloud (ocupa 0 bytes en disco)
                if full_path.exists() {
                    continue;
                }
                let Some(parent) = full_path.parent() else {
                    continue;
                };
                let Some(file_name) = full_path.file_name() else {
                    continue;
                };
                let _ = std::fs::create_dir_all(parent);

                let parent_w = to_wide_null(parent.as_os_str());
                let name_w = to_wide_null(file_name);
                let id_bytes = item.remote_id.as_bytes();
                let ft = unix_to_filetime(item.remote_mtime);

                let mut create_info = [CF_PLACEHOLDER_CREATE_INFO {
                    RelativeFileName: PCWSTR(name_w.as_ptr()),
                    FsMetadata: CF_FS_METADATA {
                        BasicInfo: FILE_BASIC_INFO {
                            CreationTime: ft,
                            LastAccessTime: ft,
                            LastWriteTime: ft,
                            ChangeTime: ft,
                            FileAttributes: if item.is_dir {
                                FILE_ATTRIBUTE_DIRECTORY.0
                            } else {
                                FILE_ATTRIBUTE_NORMAL.0
                            },
                        },
                        FileSize: if item.is_dir { 0 } else { item.size as i64 },
                    },
                    FileIdentity: id_bytes.as_ptr() as *const c_void,
                    FileIdentityLength: id_bytes.len() as u32,
                    Flags: CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC,
                    Result: windows::core::HRESULT(0),
                    CreateUsn: 0,
                }];

                let res = unsafe {
                    CfCreatePlaceholders(
                        PCWSTR(parent_w.as_ptr()),
                        &mut create_info,
                        windows::Win32::Storage::CloudFilters::CF_CREATE_FLAG_NONE,
                        None,
                    )
                };
                if res.is_ok() {
                    updated += 1;
                }
            } else if full_path.exists() {
                // Marcar archivo/carpeta On-Prem como ✓ In-Sync para mostrar tilde verde en Explorer
                let wide_path = to_wide_null(full_path.as_os_str());
                let flags = if item.is_dir {
                    FILE_FLAG_BACKUP_SEMANTICS
                } else {
                    FILE_ATTRIBUTE_NORMAL
                };
                let handle_res = unsafe {
                    CreateFileW(
                        PCWSTR(wide_path.as_ptr()),
                        (FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES).0,
                        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                        None,
                        OPEN_EXISTING,
                        flags,
                        HANDLE::default(),
                    )
                };
                if let Ok(handle) = handle_res {
                    let id_bytes = item.remote_id.as_bytes();
                    let conv = unsafe {
                        CfConvertToPlaceholder(
                            handle,
                            Some(id_bytes.as_ptr() as *const c_void),
                            id_bytes.len() as u32,
                            CF_CONVERT_FLAG_MARK_IN_SYNC,
                            None,
                            None,
                        )
                    };
                    if conv.is_err() {
                        let _ = unsafe {
                            CfSetInSyncState(
                                handle,
                                CF_IN_SYNC_STATE_IN_SYNC,
                                CF_SET_IN_SYNC_FLAG_NONE,
                                None,
                            )
                        };
                    }
                    unsafe {
                        let _ = CloseHandle(handle);
                    }
                    updated += 1;
                }
            }
        }

        if updated > 0 {
            debug!("[cfapi] Sincronizados {updated} placeholders/estados en Explorador de Windows.");
        }
        updated
    }
}

#[cfg(target_os = "windows")]
pub use win_impl::{
    is_registered as is_cloud_filter_registered, register as register_cloud_filter,
    sync_placeholders as sync_explorer_placeholders, unregister as unregister_cloud_filter,
    CloudFilterProvider,
};

#[cfg(not(target_os = "windows"))]
pub struct CloudFilterProvider;

#[cfg(not(target_os = "windows"))]
pub fn is_cloud_filter_registered(_account: &str) -> bool {
    false
}

#[cfg(not(target_os = "windows"))]
pub fn register_cloud_filter(_account: &str, _local_dir: &Path) -> Result<String> {
    Err(LapiError::Sync("Cloud Filter solo está disponible en Windows.".into()))
}

#[cfg(not(target_os = "windows"))]
pub fn unregister_cloud_filter(_account: &str) -> Result<String> {
    Ok("No disponible fuera de Windows.".into())
}

#[cfg(not(target_os = "windows"))]
pub fn sync_explorer_placeholders(_local_dir: &Path, _items: &HashMap<String, SyncItem>) -> usize {
    0
}
