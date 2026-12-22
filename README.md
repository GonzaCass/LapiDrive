# LapiDrive

Cliente ligero, nativo y altamente personalizable de **Microsoft OneDrive** para Windows escrito en **Rust**.

Diseñado como reemplazo directo del cliente oficial de Microsoft: bajo consumo de CPU/RAM, modo **On-Prem vs On-Cloud** sin descargas masivas, integración nativa con **Windows Cloud Filter API (`cfapi`)**, reglas estilo `.gitignore`, búsqueda instantánea global y configuración transparente en `config.toml`.

![Inicio de LapiDrive](assets/screenshot.png)

![Archivos: qué está en la PC y qué queda en la nube](assets/screenshot-files.png)

## Características principales

- **App de escritorio nativa y portable (`LapiDrive-UI.exe`)**: ventana nativa de Windows (WebView2) + icono **retro-bit 24×24** en la bandeja del sistema, barra de tareas y barra lateral del Explorador.
- **Modo On-Prem vs On-Cloud (sin llenar el disco)**:
  - Indexa todo tu catálogo de OneDrive en SQLite (WAL) sin descargar archivos automáticamente (`auto_download_new_remote = false` por defecto).
  - Empareja archivos ya existentes en disco mediante tamaño/fecha y verificación nativa de **QuickXorHash**.
  - Descarga bajo demanda archivos o carpetas enteras, o libera espacio local pasándolos a **On-Cloud** sin borrarlos de la nube.
- **Integración nativa con Windows**:
  - **Windows Cloud Filter API (`cfapi`)**: muestra **☁ nube azul** (`On-Cloud`) y **✓ tilde verde** (`On-Prem`) en la columna *Estado* del Explorador de Windows, con hidratación bajo demanda al abrir cualquier archivo.
  - **Inicio automático con Windows** (arranca minimizado en la bandeja del sistema).
  - **Menú contextual en Windows Explorer** (clic derecho → *Excluir de sincronización* / *Liberar espacio*).
  - **Papelera de reciclaje de Windows** para eliminaciones seguras.
- **Control total y personalización**:
  - **Búsqueda global instantánea (`Ctrl+K`)** en todo tu OneDrive (On-Prem y On-Cloud) sin usar internet.
  - **Explorador unificado** con exclusión en 1 clic por archivo o carpeta, enlaces compartidos e historial de versiones.
  - Reglas de exclusión estilo `.gitignore`, soporte para `.lapidriveignore`, filtros por extensión y tamaño máximo, y probador de rutas en vivo.
  - **Límite de velocidad** de subida/bajada (KB/s), **pausa automática en batería** y políticas configurables de resolución de conflictos.
  - **Multi-cuenta** (OneDrive Personal y Microsoft 365 / Empresarial) con login OAuth2 PKCE en 1 clic y tokens guardados en **Windows Credential Manager**.
  - Detección en solo lectura del OneDrive oficial de Microsoft para importar carpetas y desactivarlo/reactivarlo cuando decidas migrar.

---

## Descarga rápida (Windows)

Descarga **`LapiDrive-UI.exe`** desde la sección [Releases](../../releases) y ábrelo con doble clic (no requiere instalación).

1. Haz clic en **Iniciar sesión** para conectar tu cuenta de Microsoft (OAuth2 PKCE, no necesitas cuenta de Azure).
2. En **OneDrive PC** (si ya tenías OneDrive instalado) puedes importar tu carpeta actual y desactivar el cliente original cuando quieras.
3. En **Ajustes → Integración con Windows** puedes activar el **Inicio con Windows**, el **Menú contextual** y **Cloud Filter (`cfapi`)** para ver los íconos nativos en el Explorador de Windows.

---

## Compilación desde el código fuente

Requisitos: Rust 1.80+ (`x86_64-pc-windows-msvc`).

```powershell
# Ejecutar pruebas unitarias
cargo test --lib

# Compilar ejecutable portable de escritorio (sin consola, con icono retro-bit)
cargo build --release --bin lapidrive-ui

# O compilar el cliente CLI + daemon
cargo build --release --bin lapidrive
```

La interfaz está hecha con React y Tailwind en `web/`. El resultado ya viene en `src/ui/dist`, así que Node solo hace falta para cambiarla: `npm install` y `npm run build` dentro de `web/`, y después `cargo build`.

Los binarios compilados quedan en `target\release\lapidrive-ui.exe` y `target\release\lapidrive.exe`.

---

## Estructura del proyecto

- `src/bin/lapidrive-ui.rs` — Ejecutable de escritorio sin consola (`windows_subsystem = "windows"`).
- `src/main.rs` — Interfaz CLI (`sync`, `daemon`, `tray`, `ui`, `auth`, `config`, `ls`, `status`, `reset`).
- `src/sync/` — Escáner local (con detección de placeholders NTFS), planificador 3-vías (`MarkOnPrem`, `IndexCloudOnly`) y ejecutor concurrente.
- `src/cloud_filter.rs` — Integración nativa con Windows Cloud Filter API (`cfapi` / `StorageProviderSyncRootManager`).
- `src/graph/` — Cliente Microsoft Graph API con reintentos `429`/`5xx`, subidas resumibles por chunks, throttling KB/s, enlaces compartidos e historial de versiones.
- `src/auth/` — OAuth2 PKCE + Device Code Flow + Windows Credential Manager.
- `src/state/mod.rs` — Persistencia SQLite (WAL) con transacciones batch, búsqueda global y tabla de conflictos.
- `src/filter.rs` — Motor de exclusiones estilo `.gitignore`.
- `src/hash.rs` — Implementación nativa de `QuickXorHash` y `SHA-256`.
- `src/icon.rs` & `build.rs` — Generador pixel-art retro-bit 24×24 (SVG, RGBA y `.ico` de Windows).
- `src/ui/` — Panel web local (`axum` + SSE) con la interfaz React ya compilada en `src/ui/dist`.
