import { CircleCheck, CircleX, FolderInput, LogIn, LogOut, Plus, Save, UserPlus } from "lucide-react";
import { useEffect, useState, type FormEvent } from "react";
import { csv, get, post, time, type Account, type Config, type OfficialOneDrive, type State, type UpdateInfo } from "./api";
import { confirm, toastError } from "./kit/feedback";
import { fmtBytes } from "./kit/lib";
import { Button, Card, Field, Input, Modal, SettingRow, Switch, Tag } from "./kit/ui";
import { Area, Check, Head, Select, useBusy, useDraft } from "./shared";

type Refresh = () => Promise<void>;
const saveConfig = async (config: Config, refresh: Refresh) => { const r = await post("/api/config", config); if (r.ok) await refresh(); return r.ok; };
/** Lista separada por comas que se puede escribir con libertad: recién se parte al guardar. */
const useText = (list: string[], glue: string) => useDraft(list.join(glue));
const DEFAULT_CLIENT = ["TU_CLIENT_ID_AQUI", "14d82eec-204b-4c2f-b7e8-296a70dab67e"];

export function Filters({ config, refresh }: { config: Config; refresh: Refresh }) {
  const { busy, run } = useBusy();
  const f = config.filters;
  const [patterns, setPatterns] = useText(f.exclude_patterns, "\n");
  const [exclude, setExclude] = useText(f.exclude_extensions, ", ");
  const [include, setInclude] = useText(f.include_extensions, ", ");
  const [rest, setRest] = useDraft({ max_file_size_mb: f.max_file_size_mb ?? 0, ignore_hidden: !!f.ignore_hidden, respect_ignore_files: !!f.respect_ignore_files });
  const [test, setTest] = useState({ path: "proyecto/node_modules/pkg/index.js", is_dir: false, size_mb: 1.5 });
  const [result, setResult] = useState<{ allowed: boolean; reason: string } | null>(null);
  const save = () => run("save", () => saveConfig({ ...config, filters: { ...f, ...rest, exclude_patterns: patterns.split("\n").map(s => s.trim()).filter(Boolean), exclude_extensions: csv(exclude), include_extensions: csv(include) } }, refresh));
  return (
    <>
      <Head title="Exclusiones" detail="Qué archivos no querés sincronizar."><Button variant="primary" icon={<Save />} busy={busy === "save"} onClick={save}>Guardar</Button></Head>
      <div className="grid items-start gap-4 lg:grid-cols-2">
        <Card title="Reglas">
          <div className="grid gap-3.5">
            <Field label="Patrones, uno por línea (como en .gitignore)"><Area rows={9} value={patterns} onChange={e => setPatterns(e.target.value)} /></Field>
            <div className="grid grid-cols-2 gap-3"><Field label="Extensiones que no van"><Input placeholder="tmp, bak" value={exclude} onChange={e => setExclude(e.target.value)} /></Field><Field label="Sincronizar solo estas"><Input placeholder="Vacío: todas" value={include} onChange={e => setInclude(e.target.value)} /></Field></div>
            <Field label="Tamaño máximo en MB (0: sin límite)"><Input type="number" min={0} value={rest.max_file_size_mb} onChange={e => setRest({ ...rest, max_file_size_mb: e.target.valueAsNumber || 0 })} /></Field>
            <div><Check label="Ignorar archivos ocultos" checked={rest.ignore_hidden} onChange={v => setRest({ ...rest, ignore_hidden: v })} /><Check label="Leer los archivos .lapidriveignore" checked={rest.respect_ignore_files} onChange={v => setRest({ ...rest, respect_ignore_files: v })} /></div>
          </div>
        </Card>
        <Card title="Probar una ruta">
          <form className="grid gap-3.5" onSubmit={e => { e.preventDefault(); run("test", async () => setResult(await post<{ allowed: boolean; reason: string }>("/api/filter/test", test))); }}>
            <Field label="Ruta"><Input required value={test.path} onChange={e => setTest({ ...test, path: e.target.value })} /></Field>
            <div className="grid grid-cols-2 items-end gap-3"><Field label="Tamaño en MB"><Input type="number" min={0} step={0.1} value={test.size_mb} onChange={e => setTest({ ...test, size_mb: e.target.valueAsNumber || 0 })} /></Field><Check label="Es una carpeta" checked={test.is_dir} onChange={v => setTest({ ...test, is_dir: v })} /></div>
            <Button type="submit" busy={busy === "test"}>Probar</Button>
          </form>
          {result && <p role="status" className="mt-3.5 flex items-start gap-2 rounded-lg bg-raised p-3 text-[13px]">{result.allowed ? <CircleCheck className="size-4 shrink-0 text-ok" /> : <CircleX className="size-4 shrink-0 text-bad" />}<span><strong className="font-medium">{result.allowed ? "Se sincroniza." : "No se sincroniza."}</strong> {result.reason}</span></p>}
        </Card>
      </div>
    </>
  );
}

export function OfficialView({ od, refresh }: { od: OfficialOneDrive; refresh: Refresh }) {
  const { busy, run } = useBusy();
  const active = od.running || od.autostart_enabled;
  const toggle = async () => {
    if (active && !(await confirm({ title: "Desactivar el OneDrive de Windows", ok: "Desactivar", body: "Se cierra y deja de abrirse con Windows. Tus archivos no se tocan y lo podés reactivar desde acá." }))) return;
    run("toggle", async () => { await post(active ? "/api/onedrive/disable" : "/api/onedrive/enable"); await refresh(); });
  };
  return (
    <>
      <Head title="OneDrive de Windows" detail="Podés traer sus carpetas a LapiDrive y apagarlo cuando quieras."><Button icon={<FolderInput />} busy={busy === "import"} onClick={() => run("import", async () => { await post("/api/onedrive/import"); await refresh(); })}>Importar carpetas</Button><Button variant={active ? "dangerOutline" : "outline"} busy={busy === "toggle"} onClick={toggle}>{active ? "Desactivar" : "Reactivar"}</Button></Head>
      <Card title="Estado" action={<div className="flex gap-1.5"><Tag tone={od.running ? "warn" : "ok"}>{od.running ? "Abierto" : "Cerrado"}</Tag><Tag tone={od.autostart_enabled ? "warn" : "ok"}>{od.autostart_enabled ? "Se abre con Windows" : "No se abre con Windows"}</Tag></div>}>
        {od.accounts.map(a => <SettingRow key={a.key_name} title={a.email || a.display_name || a.key_name} detail={a.user_folder || "Sin carpeta"}><Tag>{a.is_business ? "Microsoft 365" : "Personal"}</Tag></SettingRow>)}
      </Card>
    </>
  );
}

export function SettingsView({ state, refresh, onLogin, update, installing, checkUpdate, installUpdate }: { state: State; refresh: Refresh; onLogin: (account: string) => void; update: UpdateInfo | null; installing: boolean; checkUpdate: () => Promise<void>; installUpdate: () => void }) {
  const { busy, run } = useBusy();
  const [cfg, setCfg, dirty] = useDraft(state.config);
  const [adding, setAdding] = useState(false);
  const [toml, setToml] = useState("");
  const loadToml = () => get<{ toml: string }>("/api/config/raw").then(r => setToml(r.toml ?? "")).catch(toastError);
  useEffect(() => { loadToml(); }, []);
  const g = cfg.general;
  const general = (patch: Partial<Config["general"]>) => setCfg({ ...cfg, general: { ...g, ...patch } });
  const sync = (patch: Partial<Config["sync"]>) => setCfg({ ...cfg, sync: { ...cfg.sync, ...patch } });
  const account = (i: number, patch: Partial<Account>) => setCfg({ ...cfg, accounts: cfg.accounts.map((a, k) => (k === i ? { ...a, ...patch } : a)) });
  const system = (what: string) => (enabled: boolean) => run(what, async () => { await post(`/api/system/${what}`, { enabled }); await refresh(); });
  const save = () => run("save", () => saveConfig({ ...cfg, accounts: cfg.accounts.map(a => ({ ...a, tenant: a.tenant.trim() || "common", client_id: a.client_id.trim(), local_dir: a.local_dir.trim(), selective_folders: a.selective_folders.map(s => s.trim()).filter(Boolean) })) }, refresh));
  const number = (label: string, key: "max_upload_kbps" | "max_download_kbps" | "max_concurrent_transfers" | "poll_interval_secs" | "debounce_ms", min: number, max?: number) => <Field label={label}><Input type="number" min={min} max={max} value={g[key] ?? 0} onChange={e => general({ [key]: Math.max(min, e.target.valueAsNumber || min) })} /></Field>;
  return (
    <>
      <Head title="Ajustes" detail={dirty ? "Tenés cambios sin guardar." : "Sistema, red y cuentas."}><Button icon={<UserPlus />} onClick={() => setAdding(true)}>Agregar cuenta</Button><Button variant="primary" icon={<Save />} disabled={!dirty} busy={busy === "save"} onClick={save}>Guardar</Button></Head>
      <div className="grid items-start gap-4 lg:grid-cols-2">
        <Card title="Windows">
          <SettingRow title="Abrir con Windows" detail="Arranca minimizado al lado del reloj."><Switch label="Abrir con Windows" disabled={!!busy} checked={state.lapidrive_autostart} onChange={system("autostart")} /></SettingRow>
          <SettingRow title="Opciones en el clic derecho" detail="Para excluir o liberar espacio desde el Explorador."><Switch label="Opciones en el clic derecho" disabled={!!busy} checked={state.context_menu_enabled} onChange={system("context-menu")} /></SettingRow>
          <SettingRow title="Archivos a pedido" detail="Muestra la nube o el tilde en el Explorador y baja el archivo cuando lo abrís."><Switch label="Archivos a pedido" disabled={!!busy} checked={state.cloud_filter_active} onChange={system("cloud-filter")} /></SettingRow>
        </Card>
        <Card title="Protección y energía">
          <Check label="Mandar a la papelera lo que se borra" checked={cfg.sync.use_recycle_bin} onChange={v => sync({ use_recycle_bin: v })} />
          <Check label="Pausar cuando la notebook está con batería" checked={g.pause_on_battery} onChange={v => general({ pause_on_battery: v })} />
          <Check label="Comparar contenido para no transferir dos veces" checked={g.verify_hashes} onChange={v => general({ verify_hashes: v })} />
          <Check label="Bajar siempre los archivos nuevos de la nube" checked={cfg.sync.auto_download_new_remote} onChange={v => sync({ auto_download_new_remote: v })} />
        </Card>
      </div>
      <Card title="Red">
        <div className="grid gap-3.5 md:grid-cols-3">
          {number("Límite de subida (KB/s, 0: sin límite)", "max_upload_kbps", 0)}{number("Límite de bajada (KB/s, 0: sin límite)", "max_download_kbps", 0)}{number("Transferencias a la vez", "max_concurrent_transfers", 1, 16)}
          {number("Revisar la nube cada (segundos)", "poll_interval_secs", 10)}{number("Esperar antes de subir (ms)", "debounce_ms", 200)}
          <Field label="Si un archivo cambió en los dos lados"><Select value={cfg.sync.conflict_policy} onChange={e => sync({ conflict_policy: e.target.value })}><option value="rename_local">Guardar las dos versiones</option><option value="local_wins">Gana la de tu PC</option><option value="remote_wins">Gana la de la nube</option><option value="skip">Solo avisar</option></Select></Field>
        </div>
      </Card>
      <Card title="Cuentas">
        <div className="grid gap-4">
          {cfg.accounts.map((a, i) => {
            const signedIn = state.accounts_runtime.find(r => r.name === a.name)?.authenticated;
            return (
              <div key={a.name} className="rounded-xl bg-rail p-4">
                <div className="mb-3 flex flex-wrap items-center gap-3"><strong className="font-semibold">{a.name}</strong><Tag tone={signedIn ? "ok" : "warn"}>{signedIn ? "Conectada" : "Sin sesión"}</Tag><div className="ml-auto flex items-center gap-3"><Check label="Usar" checked={a.enabled} onChange={v => account(i, { enabled: v })} />{signedIn ? <Button size="sm" variant="ghost" icon={<LogOut />} busy={busy === a.name} onClick={() => run(a.name, async () => { await post("/api/auth/logout", { account: a.name }); await refresh(); })}>Cerrar sesión</Button> : <Button size="sm" variant="primary" icon={<LogIn />} onClick={() => onLogin(a.name)}>Iniciar sesión</Button>}</div></div>
                <div className="grid gap-3 md:grid-cols-2">
                  <Field label="Carpeta en tu PC"><Input value={a.local_dir} onChange={e => account(i, { local_dir: e.target.value })} /></Field><Field label="Tipo de cuenta (tenant)"><Input value={a.tenant} onChange={e => account(i, { tenant: e.target.value })} /></Field>
                  <Field label="Sincronizar solo estas carpetas (vacío: todas)"><Input value={a.selective_folders.join(",")} onChange={e => account(i, { selective_folders: e.target.value ? e.target.value.split(",") : [] })} /></Field><Field label="Client ID"><Input value={a.client_id} onChange={e => account(i, { client_id: e.target.value })} /></Field>
                </div>
              </div>
            );
          })}
        </div>
      </Card>
      <Card title="Actualizaciones" action={<div className="flex gap-2"><Button size="sm" busy={busy === "check"} onClick={() => run("check", checkUpdate)}>Buscar</Button>{update?.update_available && <Button size="sm" variant="primary" busy={installing} onClick={installUpdate}>Instalar {update.latest_version}</Button>}</div>}>
        <p className="mb-1.5 text-[13px] text-muted">Tenés la {update?.current_version ?? "…"}. {update?.error || (update?.update_available ? `Está disponible la ${update.latest_version}${update.asset_size ? ` (${fmtBytes(update.asset_size)})` : ""}.` : update?.checked_at ? `Está al día, se revisó a las ${time(update.checked_at)}.` : "")}</p>
        <Check label="Buscar versiones nuevas automáticamente" checked={g.auto_check_updates !== false} onChange={v => general({ auto_check_updates: v })} />
      </Card>
      <Card><details><summary className="text-[14px] font-semibold">Editar config.toml a mano</summary><Area rows={16} className="mt-3" aria-label="config.toml" value={toml} onChange={e => setToml(e.target.value)} /><div className="mt-3 flex gap-2"><Button onClick={loadToml}>Deshacer cambios</Button><Button variant="primary" busy={busy === "toml"} onClick={() => run("toml", async () => { if ((await post("/api/config/raw", { toml })).ok) await refresh(); })}>Revisar y guardar</Button></div></details></Card>
      <AddAccount open={adding} onClose={() => setAdding(false)} onAdd={a => saveConfig({ ...state.config, accounts: [...state.config.accounts, a] }, refresh)} />
    </>
  );
}

const value = (data: FormData, key: string) => String(data.get(key) ?? "").trim();
function AddAccount({ open, onClose, onAdd }: { open: boolean; onClose: () => void; onAdd: (a: Account) => Promise<unknown> }) {
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const d = new FormData(e.currentTarget);
    onAdd({ name: value(d, "name"), enabled: true, client_id: value(d, "client_id"), tenant: value(d, "tenant"), local_dir: value(d, "local_dir"), remote_root: "", selective_folders: [], extra_exclude_patterns: [] }).then(onClose).catch(toastError);
  };
  return (
    <Modal open={open} onClose={onClose} title="Agregar cuenta">
      <form className="grid gap-3.5" onSubmit={submit}>
        <Field label="Nombre"><Input name="name" required placeholder="trabajo" /></Field>
        <Field label="Tipo de cuenta"><Select name="tenant"><option value="common">Personal o de empresa</option><option value="consumers">Solo personal</option><option value="organizations">Solo Microsoft 365</option></Select></Field>
        <Field label="Carpeta en tu PC"><Input name="local_dir" required placeholder="C:\Users\TuUsuario\LapiDrive\Trabajo" /></Field>
        <Field label="Client ID (opcional)"><Input name="client_id" /></Field>
        <Button type="submit" variant="primary" icon={<Plus />}>Agregar</Button>
      </form>
    </Modal>
  );
}

export function LoginDialog({ account, accounts, onClose }: { account: string | null; accounts: Account[]; onClose: () => void }) {
  const { busy, run } = useBusy();
  const [name, setName] = useState(account ?? "");
  const clientOf = (n: string) => { const id = accounts.find(a => a.name === n)?.client_id ?? ""; return DEFAULT_CLIENT.includes(id) ? "" : id; };
  const [client, setClient] = useState(() => clientOf(account ?? ""));
  return (
    <Modal open={account !== null} onClose={onClose} title="Iniciar sesión con Microsoft">
      {!accounts.length ? <p className="text-[13.5px] text-muted">Primero agregá una cuenta en Ajustes.</p> : (
        <form className="grid gap-3.5" onSubmit={e => { e.preventDefault(); run("login", async () => { if ((await post("/api/auth/login", { account: name, client_id: client.trim() })).ok) onClose(); }); }}>
          <p className="text-[13.5px] text-muted">La contraseña la escribís en la página de Microsoft. LapiDrive no la ve.</p>
          <Field label="Cuenta"><Select value={name} onChange={e => { setName(e.target.value); setClient(clientOf(e.target.value)); }}>{accounts.map(a => <option key={a.name} value={a.name}>{a.name} ({a.tenant})</option>)}</Select></Field>
          <details><summary className="text-[13px] text-muted">Usar mi propio Client ID</summary><Input className="mt-2" aria-label="Client ID" placeholder="Vacío: el de LapiDrive" value={client} onChange={e => setClient(e.target.value)} /></details>
          <Button type="submit" variant="primary" busy={busy === "login"} icon={<LogIn />}>Seguir en Microsoft</Button>
        </form>
      )}
    </Modal>
  );
}
