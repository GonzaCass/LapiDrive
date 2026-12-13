use crate::config::{default_data_dir, AccountConfig};
use crate::error::{LapiError, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectedOneDriveAccount {
    pub key_name: String,
    pub email: Option<String>,
    pub display_name: Option<String>,
    pub user_folder: Option<String>,
    pub is_business: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfficialOneDriveInfo {
    pub installed: bool,
    pub exe_path: Option<String>,
    pub running: bool,
    pub autostart_enabled: bool,
    pub accounts: Vec<DetectedOneDriveAccount>,
}

const BACKUP_RUN_FILE: &str = "onedrive_run_backup.txt";

/// Inspecciona el OneDrive oficial instalado en Windows en modo solo lectura.
pub fn detect_official_onedrive() -> OfficialOneDriveInfo {
    #[cfg(target_os = "windows")]
    {
        detect_windows()
    }
    #[cfg(not(target_os = "windows"))]
    {
        OfficialOneDriveInfo {
            installed: false,
            exe_path: None,
            running: false,
            autostart_enabled: false,
            accounts: Vec::new(),
        }
    }
}

/// Convierte una cuenta oficial detectada en una `AccountConfig` de LapiDrive sin tocar el OneDrive oficial.
pub fn to_lapidrive_account(
    detected: &DetectedOneDriveAccount,
    existing_client_id: Option<&str>,
) -> AccountConfig {
    let base_name = if detected.is_business {
        detected.key_name.to_ascii_lowercase()
    } else {
        "personal".to_string()
    };

    let tenant = if detected.is_business {
        "organizations".to_string()
    } else {
        "consumers".to_string()
    };

    let local_dir = detected
        .user_folder
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::config::default_sync_dir().join(&base_name));

    let client_id = existing_client_id
        .filter(|s| !s.trim().is_empty() && *s != "TU_CLIENT_ID_AQUI")
        .unwrap_or(crate::config::DEFAULT_PUBLIC_CLIENT_ID)
        .to_string();

    AccountConfig {
        name: base_name,
        enabled: true,
        client_id,
        tenant,
        local_dir,
        remote_root: String::new(),
        selective_folders: Vec::new(),
        extra_exclude_patterns: Vec::new(),
    }
}

/// Detiene OneDrive.exe y desactiva su inicio automático en Windows (guardando respaldo para poder reactivarlo).
pub fn disable_official_onedrive() -> Result<String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        use winreg::enums::*;
        use winreg::RegKey;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let info = detect_windows();

        // 1. Apagado limpio de OneDrive si existe el ejecutable
        if let Some(ref exe) = info.exe_path {
            let _ = Command::new(exe)
                .arg("/shutdown")
                .creation_flags(CREATE_NO_WINDOW)
                .status();
            std::thread::sleep(std::time::Duration::from_millis(800));
        }

        // 2. Si todavía está corriendo, forzar cierre
        if is_onedrive_running() {
            let _ = Command::new("taskkill")
                .args(["/IM", "OneDrive.exe", "/F"])
                .creation_flags(CREATE_NO_WINDOW)
                .status();
        }

        // 3. Respaldar y quitar entrada de inicio automático HKCU\...\Run\OneDrive
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        if let Ok(run_key) = hkcu.open_subkey_with_flags(
            r"Software\Microsoft\Windows\CurrentVersion\Run",
            KEY_READ | KEY_WRITE,
        ) {
            if let Ok(cmd) = run_key.get_value::<String, _>("OneDrive") {
                let backup_path = default_data_dir().join(BACKUP_RUN_FILE);
                if let Some(parent) = backup_path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::write(&backup_path, &cmd);
                let _ = run_key.delete_value("OneDrive");
            }
        }

        Ok("OneDrive oficial detenido y desactivado del inicio automático de Windows.".into())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err(LapiError::Sync(
            "Desactivar OneDrive oficial solo está disponible en Windows.".into(),
        ))
    }
}

/// Restaura el inicio automático de OneDrive oficial y lo vuelve a iniciar en segundo plano.
pub fn enable_official_onedrive() -> Result<String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        use winreg::enums::*;
        use winreg::RegKey;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let info = detect_windows();
        let backup_path = default_data_dir().join(BACKUP_RUN_FILE);
        let run_cmd = std::fs::read_to_string(&backup_path).ok().or_else(|| {
            info.exe_path
                .as_ref()
                .map(|p| format!("\"{p}\" /background"))
        });

        let Some(cmd) = run_cmd else {
            return Err(LapiError::Sync(
                "No se encontró el ejecutable de Microsoft OneDrive para reactivarlo.".into(),
            ));
        };

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (run_key, _) = hkcu
            .create_subkey(r"Software\Microsoft\Windows\CurrentVersion\Run")
            .map_err(|e| LapiError::Sync(format!("No se pudo escribir el registro Run: {e}")))?;
        run_key
            .set_value("OneDrive", &cmd)
            .map_err(|e| LapiError::Sync(format!("No se pudo restaurar valor OneDrive: {e}")))?;

        if let Some(ref exe) = info.exe_path {
            let _ = Command::new(exe)
                .arg("/background")
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
        }

        Ok("OneDrive oficial reactivado en el inicio automático de Windows.".into())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err(LapiError::Sync(
            "Reactivar OneDrive oficial solo está disponible en Windows.".into(),
        ))
    }
}

#[cfg(target_os = "windows")]
fn detect_windows() -> OfficialOneDriveInfo {
    use winreg::enums::*;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);

    let exe_path = find_onedrive_exe(&hkcu);
    let autostart_enabled = hkcu
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Run")
        .ok()
        .and_then(|k| k.get_value::<String, _>("OneDrive").ok())
        .is_some();

    let mut accounts = Vec::new();
    if let Ok(accounts_key) = hkcu.open_subkey(r"Software\Microsoft\OneDrive\Accounts") {
        for sub_name in accounts_key.enum_keys().flatten() {
            if let Ok(sub) = accounts_key.open_subkey(&sub_name) {
                let user_folder = sub.get_value::<String, _>("UserFolder").ok();
                let email = sub.get_value::<String, _>("UserEmail").ok();
                let display_name = sub.get_value::<String, _>("DisplayName").ok();
                let business_flag = sub.get_value::<u32, _>("Business").unwrap_or(0);
                let is_business =
                    business_flag != 0 || sub_name.to_ascii_lowercase().starts_with("business");

                if user_folder.is_some() || email.is_some() {
                    accounts.push(DetectedOneDriveAccount {
                        key_name: sub_name,
                        email,
                        display_name,
                        user_folder,
                        is_business,
                    });
                }
            }
        }
    }

    let running = is_onedrive_running();
    let installed = exe_path.is_some() || !accounts.is_empty();

    OfficialOneDriveInfo {
        installed,
        exe_path,
        running,
        autostart_enabled,
        accounts,
    }
}

#[cfg(target_os = "windows")]
fn find_onedrive_exe(hkcu: &winreg::RegKey) -> Option<String> {
    if let Ok(od) = hkcu.open_subkey(r"Software\Microsoft\OneDrive") {
        if let Ok(p) = od.get_value::<String, _>("OneDriveTrigger") {
            if std::path::Path::new(&p).exists() {
                return Some(p);
            }
        }
    }

    let mut candidates = Vec::new();
    if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
        candidates.push(format!(r"{local_app}\Microsoft\OneDrive\OneDrive.exe"));
    }
    candidates.push(r"C:\Program Files\Microsoft OneDrive\OneDrive.exe".to_string());
    candidates.push(r"C:\Program Files (x86)\Microsoft OneDrive\OneDrive.exe".to_string());

    candidates
        .into_iter()
        .find(|p| std::path::Path::new(p).exists())
}

#[cfg(target_os = "windows")]
fn is_onedrive_running() -> bool {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    Command::new("tasklist")
        .args(["/FI", "IMAGENAME eq OneDrive.exe", "/NH"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .to_ascii_lowercase()
                .contains("onedrive.exe")
        })
        .unwrap_or(false)
}

/// Comprueba si LapiDrive está configurado para iniciar automáticamente con Windows.
pub fn is_lapidrive_autostart_enabled() -> bool {
    #[cfg(target_os = "windows")]
    {
        use winreg::enums::*;
        use winreg::RegKey;

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        hkcu.open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Run")
            .ok()
            .and_then(|k| k.get_value::<String, _>("LapiDrive").ok())
            .is_some()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Activa o desactiva el inicio automático de LapiDrive con Windows (iniciando minimizado en bandeja).
pub fn set_lapidrive_autostart(enabled: bool) -> Result<String> {
    #[cfg(target_os = "windows")]
    {
        use winreg::enums::*;
        use winreg::RegKey;

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (run_key, _) = hkcu
            .create_subkey(r"Software\Microsoft\Windows\CurrentVersion\Run")
            .map_err(|e| LapiError::Sync(format!("No se pudo abrir registro Run: {e}")))?;

        if enabled {
            let exe = std::env::current_exe()
                .map_err(|e| LapiError::Sync(format!("No se pudo obtener ruta del ejecutable: {e}")))?;
            let cmd = format!("\"{}\" --minimized", exe.display());
            run_key
                .set_value("LapiDrive", &cmd)
                .map_err(|e| LapiError::Sync(format!("No se pudo guardar inicio automático: {e}")))?;
            Ok("LapiDrive configurado para iniciar automáticamente con Windows (en la bandeja del sistema).".into())
        } else {
            let _ = run_key.delete_value("LapiDrive");
            Ok("Inicio automático con Windows desactivado.".into())
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = enabled;
        Err(LapiError::Sync(
            "El inicio automático solo está disponible en Windows.".into(),
        ))
    }
}

/// Detecta si el equipo está funcionando actualmente con batería (sin corriente AC).
pub fn is_running_on_battery() -> bool {
    #[cfg(target_os = "windows")]
    {
        #[repr(C)]
        struct SystemPowerStatus {
            ac_line_status: u8,
            battery_flag: u8,
            battery_life_percent: u8,
            system_status_flag: u8,
            battery_life_time: u32,
            battery_full_life_time: u32,
        }
        extern "system" {
            fn GetSystemPowerStatus(lp_system_power_status: *mut SystemPowerStatus) -> i32;
        }
        let mut status = SystemPowerStatus {
            ac_line_status: 255,
            battery_flag: 0,
            battery_life_percent: 255,
            system_status_flag: 0,
            battery_life_time: 0,
            battery_full_life_time: 0,
        };
        let ok = unsafe { GetSystemPowerStatus(&mut status as *mut SystemPowerStatus) };
        // ac_line_status == 0 significa desconectado de corriente AC (en batería)
        ok != 0 && status.ac_line_status == 0
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Comprueba si las opciones de menú contextual de LapiDrive están instaladas en el Explorador de Windows.
pub fn is_explorer_context_menu_enabled() -> bool {
    #[cfg(target_os = "windows")]
    {
        use winreg::enums::*;
        use winreg::RegKey;

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        hkcu.open_subkey(r"Software\Classes\*\shell\LapiDriveExclude")
            .is_ok()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Instala o quita las entradas de clic derecho en el Explorador de Windows (HKCU, sin requerir admin).
pub fn set_explorer_context_menu(enabled: bool) -> Result<String> {
    #[cfg(target_os = "windows")]
    {
        use winreg::enums::*;
        use winreg::RegKey;

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let keys = [
            r"Software\Classes\*\shell\LapiDriveExclude",
            r"Software\Classes\*\shell\LapiDriveFreeSpace",
            r"Software\Classes\Directory\shell\LapiDriveExclude",
        ];

        if !enabled {
            for k in keys {
                let _ = hkcu.delete_subkey_all(k);
            }
            return Ok("Menú contextual de LapiDrive eliminado del Explorador de Windows.".into());
        }

        let exe = std::env::current_exe()
            .map_err(|e| LapiError::Sync(format!("No se pudo obtener ruta del ejecutable: {e}")))?;
        let exe_str = exe.display().to_string();

        let entries = [
            (
                r"Software\Classes\*\shell\LapiDriveExclude",
                "LapiDrive: Excluir de sincronización",
                format!("\"{exe_str}\" --exclude \"%1\""),
            ),
            (
                r"Software\Classes\*\shell\LapiDriveFreeSpace",
                "LapiDrive: Liberar espacio (Solo nube)",
                format!("\"{exe_str}\" --free-space \"%1\""),
            ),
            (
                r"Software\Classes\Directory\shell\LapiDriveExclude",
                "LapiDrive: Excluir carpeta de sincronización",
                format!("\"{exe_str}\" --exclude \"%1\""),
            ),
        ];

        for (subkey, label, cmd) in entries {
            let (k, _) = hkcu
                .create_subkey(subkey)
                .map_err(|e| LapiError::Sync(format!("Error registrando menú contextual: {e}")))?;
            let _ = k.set_value("", &label);
            let _ = k.set_value("Icon", &exe_str);
            let (cmd_key, _) = k
                .create_subkey("command")
                .map_err(|e| LapiError::Sync(format!("Error registrando comando contextual: {e}")))?;
            let _ = cmd_key.set_value("", &cmd);
        }

        Ok("Menú contextual instalado en el Explorador de Windows (clic derecho en archivos y carpetas).".into())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = enabled;
        Err(LapiError::Sync(
            "El menú contextual solo está disponible en Windows.".into(),
        ))
    }
}
