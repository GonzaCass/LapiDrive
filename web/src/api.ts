import { toast } from "./kit/feedback";

export type Account = { name: string; enabled: boolean; client_id: string; tenant: string; local_dir: string; remote_root?: string; selective_folders: string[]; extra_exclude_patterns?: string[] };
export type Config = {
  general: { poll_interval_secs: number; debounce_ms: number; max_concurrent_transfers: number; max_upload_kbps?: number; max_download_kbps?: number; verify_hashes: boolean; pause_on_battery: boolean; auto_check_updates?: boolean };
  sync: { use_recycle_bin: boolean; auto_download_new_remote: boolean; conflict_policy: string };
  filters: { exclude_patterns: string[]; exclude_extensions: string[]; include_extensions: string[]; max_file_size_mb: number; ignore_hidden: boolean; respect_ignore_files: boolean };
  accounts: Account[];
};
export type Runtime = { name: string; enabled: boolean; authenticated: boolean; on_prem_items?: number; on_cloud_items?: number };
export type Conflict = { id: number; rel_path: string; account: string; detected_at: number; conflict_copy: string | null; policy: string };
export type SyncProgress = { phase?: string; current_file?: string | null; active: boolean; total: number; completed: number; uploaded?: number; downloaded?: number };
export type Activity = { level: string; timestamp: number; account: string; message: string };
export type OfficialOneDrive = { installed: boolean; running: boolean; autostart_enabled: boolean; accounts: { email?: string; display_name?: string; key_name: string; is_business: boolean; user_folder?: string }[] };
export type State = {
  status: { kind: string; detail?: string }; status_label: string; config: Config; accounts_runtime: Runtime[]; on_battery: boolean; lapidrive_autostart: boolean; context_menu_enabled: boolean;
  cloud_filter_active: boolean; official_onedrive: OfficialOneDrive | null; conflicts: Conflict[]; progress: SyncProgress | null; recent_activity: Activity[];
};
export type Entry = { name: string; path: string; is_dir: boolean; size: number; location: "on_prem" | "on_cloud" | "local_only"; excluded: boolean; local_exists: boolean; remote_id?: string | null };
export type Indexed = { rel_path: string; is_dir?: boolean; size: number; local_present: boolean };
export type Version = { id: string; lastModifiedDateTime?: string; size?: number };
export type UpdateInfo = { current_version: string; latest_version?: string | null; update_available: boolean; asset_size?: number; release_notes?: string | null; checked_at?: number | null; error?: string | null };
export type Reply = { ok?: boolean; message?: string; url?: string };

export async function get<T>(url: string): Promise<T> {
  const res = await fetch(url);
  const body = await res.json();
  if (!res.ok) throw new Error(body.error || "No se pudo completar.");
  return body as T;
}
/** Todas las acciones del servidor contestan { ok, message }: el mensaje se muestra solo. */
export async function post<T = Reply>(url: string, payload: unknown = {}, quiet = false): Promise<T & Reply> {
  const res = await fetch(url, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(payload) });
  const body = (await res.json()) as T & Reply;
  if (body.message && !quiet) toast(body.message, body.ok === false || !res.ok ? "err" : "ok");
  return body;
}
export const baseName = (path: string) => path.replaceAll("\\", "/").split("/").pop() ?? path;
export const time = (secs?: number | null) => (secs ? new Date(secs * 1000).toLocaleTimeString("es-AR", { hour: "2-digit", minute: "2-digit", second: "2-digit" }) : "nunca");
export const csv = (text: string) => text.split(",").map(s => s.trim()).filter(Boolean);
