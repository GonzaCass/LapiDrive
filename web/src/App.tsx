import { Activity as ActivityIcon, BatteryLow, Cloud, Filter, FolderOpen, FolderTree, Home, Pause, Play, RefreshCw, Search, Settings, TriangleAlert, type LucideIcon } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { get, post, type Indexed, type State, type SyncProgress, type UpdateInfo } from "./api";
import { Explorer } from "./Explorer";
import { Feedback, toast, toastError } from "./kit/feedback";
import { cn, fmtBytes, num } from "./kit/lib";
import { Button, Loading, Progress, Tabs, Tag } from "./kit/ui";
import { ActivityView, ConflictsView, Overview, Welcome } from "./Overview";
import { SearchPalette } from "./Search";
import { Filters, LoginDialog, OfficialView, SettingsView } from "./Settings";

type Tab = "overview" | "explorer" | "activity" | "conflicts" | "filters" | "onedrive" | "settings";
const NAV: [Tab, string, LucideIcon][] = [
  ["overview", "Inicio", Home], ["explorer", "Archivos", FolderTree], ["activity", "Actividad", ActivityIcon], ["conflicts", "Conflictos", TriangleAlert],
  ["filters", "Exclusiones", Filter], ["onedrive", "OneDrive de Windows", Cloud], ["settings", "Ajustes", Settings],
];
type Theme = "system" | "dark" | "light";
const light = window.matchMedia("(prefers-color-scheme: light)");
const applyTheme = (t: Theme) => { document.documentElement.dataset.theme = t === "system" ? (light.matches ? "light" : "dark") : t; };

export function App() {
  const [tab, setTab] = useState<Tab>("overview");
  const [theme, setTheme] = useState<Theme>(() => (localStorage.getItem("lapidrive-theme") as Theme) || "dark");
  const [state, setState] = useState<State | null>(null);
  const [progress, setProgress] = useState<SyncProgress | null>(null);
  const [recent, setRecent] = useState<Indexed[] | null>(null);
  const [quota, setQuota] = useState<{ used: number; total: number } | null>(null);
  const [update, setUpdate] = useState<UpdateInfo | null>(null);
  const [dismissed, setDismissed] = useState(false);
  const [installing, setInstalling] = useState(false);
  const [searching, setSearching] = useState(false);
  const [login, setLogin] = useState<string | null>(null);
  const refreshTimer = useRef<ReturnType<typeof setTimeout>>(undefined);

  const refresh = useCallback(async () => { const next = await get<State>("/api/state"); setState(next); setProgress(next.progress); }, []);
  const loadRecent = useCallback(() => get<Indexed[]>("/api/sync/recent-files").then(setRecent).catch(() => setRecent(r => r ?? [])), []);

  useEffect(() => {
    applyTheme(theme);
    localStorage.setItem("lapidrive-theme", theme);
    const follow = () => applyTheme(theme);
    light.addEventListener("change", follow);
    return () => light.removeEventListener("change", follow);
  }, [theme]);
  useEffect(() => {
    const updates = () => { get<UpdateInfo>("/api/update/status").then(setUpdate).catch(() => {}); };
    refresh().catch(toastError);
    loadRecent();
    updates();
    get<{ used: number; total: number }>("/api/onedrive/quota").then(q => q.total > 0 && setQuota(q)).catch(() => {});
    const later = setTimeout(updates, 8500);
    const events = new EventSource("/api/events");
    events.addEventListener("progress", m => { try { setProgress(JSON.parse(m.data)); } catch { /* mensaje incompleto */ } });
    events.addEventListener("activity", () => { clearTimeout(refreshTimer.current); refreshTimer.current = setTimeout(() => { refresh().catch(() => {}); loadRecent(); }, 400); });
    return () => { events.close(); clearTimeout(later); clearTimeout(refreshTimer.current); };
  }, [refresh, loadRecent]);
  useEffect(() => {
    const key = (e: KeyboardEvent) => { if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") { e.preventDefault(); setSearching(true); } };
    document.addEventListener("keydown", key);
    return () => document.removeEventListener("keydown", key);
  }, []);
  const kind = state?.status.kind ?? "idle";
  useEffect(() => { document.querySelector<HTMLLinkElement>("#favicon")!.href = `/favicon.svg?s=${kind}`; }, [kind]);

  if (!state) return <><Loading /><Feedback /></>;
  const paused = kind === "paused";
  const act = (url: string, payload?: unknown) => post(url, payload).then(refresh).catch(toastError);
  const percent = progress?.active && progress.total > 0 ? Math.min(100, Math.round((progress.completed / progress.total) * 100)) : null;
  const enabled = state.accounts_runtime.filter(a => a.enabled);
  // Nunca inició sesión, la cerró (falta el token) o le venció (lo avisa el motor).
  const loginAccount = enabled.find(a => !a.authenticated)?.name ?? (kind === "needs_login" ? state.status.detail : undefined);
  const sum = (k: "on_prem_items" | "on_cloud_items") => state.accounts_runtime.reduce((a, r) => a + (r[k] ?? 0), 0);
  // Primer uso: todavía no hay sesión ni archivos, así que solo se muestra cómo empezar.
  const firstUse = (!state.config.accounts.length || !!loginAccount) && !enabled.some(a => a.authenticated) && sum("on_prem_items") + sum("on_cloud_items") === 0;
  const start = () => (state.config.accounts.length ? setLogin(loginAccount ?? "") : setTab("settings"));
  const checkUpdate = async () => {
    try {
      const info = await post<UpdateInfo>("/api/update/check");
      setUpdate(info); setDismissed(false);
      if (info.error) toast(info.error, "err"); else toast(info.update_available ? `Hay una versión nueva: ${info.latest_version}.` : `Ya tenés la última versión (${info.current_version}).`);
    } catch (e) { toastError(e); }
  };
  const installUpdate = async () => {
    setInstalling(true);
    try { const r = await post("/api/update/install"); if (!r.ok) setInstalling(false); } catch { toast("Actualizando y reiniciando LapiDrive…"); }
  };
  const nav = NAV.filter(([id]) => id !== "onedrive" || state.official_onedrive?.installed);

  return (
    <div className="grid h-full grid-cols-[236px_minmax(0,1fr)]">
      <aside className="flex min-h-0 flex-col gap-4 overflow-y-auto border-r bg-rail p-3">
        <div className="flex items-center gap-3 px-1.5 pt-1.5"><img src={`/favicon.svg?s=${kind}`} alt="" className="size-8.5 [image-rendering:pixelated]" /><div><div className="font-display text-[15px] font-semibold">LapiDrive</div><div className="text-[11.5px] text-subtle">{update ? `v${update.current_version}` : ""}</div></div></div>
        <nav className="grid gap-0.5">
          {nav.map(([id, label, Icon]) => (
            <button key={id} type="button" aria-current={tab === id ? "page" : undefined} onClick={() => setTab(id)} className={cn("flex h-9 items-center gap-2.5 rounded-lg px-2.5 text-left text-[13.5px] text-muted transition-colors hover:bg-hover hover:text-fg", tab === id && "bg-primary/14 font-medium text-fg hover:bg-primary/18 [&_svg]:text-accent")}>
              <Icon className="size-4 shrink-0" /><span className="flex-1">{label}</span>{id === "conflicts" && state.conflicts.length > 0 && <Tag tone="warn">{num(state.conflicts.length)}</Tag>}
            </button>
          ))}
        </nav>
        <div className="mt-auto grid gap-3">
          {quota && <div className="rounded-xl border bg-surface p-3 text-[12.5px]"><div className="mb-2 flex justify-between"><span className="text-muted">Espacio</span><strong className="font-medium">{fmtBytes(quota.used)} de {fmtBytes(quota.total)}</strong></div><Progress value={(quota.used / quota.total) * 100} /></div>}
          <Button icon={<FolderOpen />} onClick={() => act("/api/action/open-folder")}>Abrir mi carpeta</Button>
          <Tabs value={theme} onChange={setTheme} options={[{ value: "system", label: "Auto" }, { value: "dark", label: "Oscuro" }, { value: "light", label: "Claro" }]} />
        </div>
      </aside>
      <main className="flex min-w-0 flex-col">
        <header className="flex h-15 shrink-0 items-center gap-2.5 border-b px-5">
          {!firstUse && <button type="button" onClick={() => setSearching(true)} className="flex h-9 max-w-md min-w-0 flex-1 items-center gap-2.5 rounded-lg border bg-surface px-3 text-[13px] text-subtle transition-colors hover:bg-hover"><Search className="size-4 shrink-0" /><span className="truncate">Buscar en tu OneDrive</span><kbd className="ml-auto rounded border px-1.5 font-sans text-[11px]">Ctrl K</kbd></button>}
          <div className="ml-auto flex items-center gap-2.5">
            {state.on_battery && <Tag tone="warn"><BatteryLow />Con batería</Tag>}
            <span role="status" className="flex items-center gap-2 text-[13px] text-muted"><i className={cn("size-2 rounded-full bg-ok", progress?.active && "animate-pulse bg-primary", (paused || kind === "needs_login" || firstUse) && "bg-warn", kind === "error" && "bg-bad")} />{percent !== null ? `Sincronizando ${percent}%` : kind === "error" ? "No se pudo sincronizar" : firstUse ? "Falta iniciar sesión" : state.status_label || "Sincronizado"}</span>
            {!firstUse && <><Button icon={paused ? <Play /> : <Pause />} onClick={() => act(paused ? "/api/action/resume" : "/api/action/pause")}>{paused ? "Reanudar" : "Pausar"}</Button>
            <Button variant="primary" icon={<RefreshCw />} onClick={() => act("/api/action/sync")}>Sincronizar</Button></>}
          </div>
        </header>
        <div className="min-h-0 flex-1 overflow-y-auto px-6 pt-5 pb-10">
          <div key={tab} className="mx-auto grid max-w-6xl animate-enter gap-4">
            {update?.update_available && !dismissed && (
              <div className="flex items-center gap-3 rounded-xl border border-primary/35 bg-primary/8 px-4 py-3"><div className="min-w-0 flex-1 text-[13px]"><strong className="font-semibold">LapiDrive {update.latest_version} está disponible</strong><p className="truncate text-muted">{update.release_notes?.split("\n")[0] || "Se instala sin perder tu configuración."}</p></div><Button size="sm" variant="ghost" onClick={() => setDismissed(true)}>Más tarde</Button><Button size="sm" variant="primary" busy={installing} onClick={installUpdate}>Actualizar</Button></div>
            )}
            {firstUse && (tab === "overview" || tab === "explorer") && <Welcome hasAccount={!!state.config.accounts.length} onStart={start} />}
            {tab === "overview" && !firstUse && <Overview state={state} progress={progress} recent={recent} local={sum("on_prem_items")} cloud={sum("on_cloud_items")} reload={() => { loadRecent(); refresh().catch(toastError); }} loginAccount={loginAccount} onLogin={start} />}
            {tab === "explorer" && !firstUse && <Explorer refresh={() => refresh().catch(toastError)} />}
            {tab === "activity" && <ActivityView events={state.recent_activity} />}
            {tab === "conflicts" && <ConflictsView conflicts={state.conflicts} refresh={refresh} />}
            {tab === "filters" && <Filters config={state.config} refresh={refresh} />}
            {tab === "onedrive" && state.official_onedrive && <OfficialView od={state.official_onedrive} refresh={refresh} />}
            {tab === "settings" && <SettingsView state={state} refresh={refresh} onLogin={setLogin} update={update} installing={installing} checkUpdate={checkUpdate} installUpdate={installUpdate} />}
          </div>
        </div>
      </main>
      <SearchPalette open={searching} onClose={() => setSearching(false)} refresh={() => refresh().catch(() => {})} />
      <LoginDialog key={login ?? "cerrado"} account={login} accounts={state.config.accounts} onClose={() => setLogin(null)} />
      <Feedback />
    </div>
  );
}
