import { ArrowDownToLine, ArrowDownUp, Cloud, File, FolderOpen, HardDrive, LogIn, Plus, RefreshCw, ShieldCheck, TriangleAlert, type LucideIcon } from "lucide-react";
import { useState } from "react";
import { baseName, post, time, type Activity, type Conflict, type Indexed, type State, type SyncProgress } from "./api";
import { confirm } from "./kit/feedback";
import { cn, fmtBytes, num } from "./kit/lib";
import { Button, Card, Empty, Loading, Progress, Tabs, Tag } from "./kit/ui";
import { Head, useBusy, Where } from "./shared";

const STEPS: [LucideIcon, string, string][] = [
  [ShieldCheck, "La contraseña va a Microsoft", "Iniciás sesión en su página. LapiDrive no la ve, y la sesión queda cifrada en Windows."],
  [Cloud, "Elegís qué bajar", "Cada archivo puede estar en tu PC o quedar solo en la nube, sin ocupar espacio."],
  [ArrowDownUp, "Se sincroniza solo", "Lo que cambies en la carpeta se sube, y lo que cambie en la nube se baja."],
];
export function Welcome({ hasAccount, onStart }: { hasAccount: boolean; onStart: () => void }) {
  return (
    <section className="rounded-xl border bg-surface px-8 py-10">
      <div className="flex flex-col items-center text-center">
        <img src="/favicon.svg?s=bienvenida" alt="" className="size-20 [image-rendering:pixelated]" />
        <h1 className="mt-4 text-2xl font-semibold">Conectá tu OneDrive</h1>
        <p className="mt-1.5 max-w-md text-[14px] text-muted">{hasAccount ? "Iniciá sesión con tu cuenta de Microsoft para ver tus archivos y empezar a sincronizar." : "Agregá una cuenta en Ajustes para empezar a sincronizar."}</p>
        <Button variant="primary" className="mt-5 h-11 px-6 text-[14.5px]" icon={hasAccount ? <LogIn /> : <Plus />} onClick={onStart}>{hasAccount ? "Iniciar sesión con Microsoft" : "Agregar una cuenta"}</Button>
      </div>
      <ul className="mt-9 grid gap-6 border-t pt-7 lg:grid-cols-3">{STEPS.map(([Icon, title, detail]) => <li key={title}><Icon className="size-5 text-accent" /><strong className="mt-2 block text-[14px] font-semibold">{title}</strong><p className="mt-1 text-[13px] text-muted">{detail}</p></li>)}</ul>
    </section>
  );
}

export function Overview({ state, progress: p, recent, local, cloud, reload, loginAccount, onLogin }: { state: State; progress: SyncProgress | null; recent: Indexed[] | null; local: number; cloud: number; reload: () => void; loginAccount?: string; onLogin: () => void }) {
  const { busy, run } = useBusy();
  const expired = !!state.accounts_runtime.find(a => a.name === loginAccount)?.authenticated;
  const failed = state.status.kind === "error" && !p?.active;
  const stats: [LucideIcon, string, string][] = [[HardDrive, "En tu PC", num(local)], [Cloud, "Solo en la nube", num(cloud)], [ArrowDownUp, "Subidos y bajados hoy", `${num(p?.uploaded ?? 0)} / ${num(p?.downloaded ?? 0)}`], [TriangleAlert, "Conflictos", num(state.conflicts.length)]];
  return (
    <>
      {loginAccount && <div className="flex items-center gap-4 rounded-xl border border-primary/35 bg-primary/8 px-4.5 py-3.5"><div className="flex-1"><strong className="font-semibold">{expired ? "Tu sesión venció" : `Falta iniciar sesión en «${loginAccount}»`}</strong><p className="mt-0.5 text-[13px] text-muted">{expired ? `Volvé a entrar en «${loginAccount}» para seguir sincronizando.` : "Esa cuenta no se sincroniza hasta que entres."} Tus archivos siguen en tu PC.</p></div><Button variant="primary" icon={<LogIn />} onClick={onLogin}>Iniciar sesión</Button></div>}
      <section className="rounded-xl border bg-surface p-5.5">
        <div className="flex items-center gap-5">
          <img src={`/favicon.svg?s=${state.status.kind}`} alt="" className="size-16 [image-rendering:pixelated]" />
          <div className="min-w-0 flex-1">
            <h1 className="text-2xl font-semibold">{p?.phase || "Todo al día"}</h1>
            <p className={cn("mt-1 text-[13.5px] text-muted", failed ? "selectable break-words" : "truncate")}>{failed ? `${(state.status.detail ?? "").replace(/\.$/, "")}. Se reintenta solo.` : p?.current_file || (p?.active ? "Sincronizando con OneDrive…" : loginAccount ? "Los cambios nuevos esperan hasta que inicies sesión." : "Los cambios se suben y se bajan solos.")}</p>
            {p?.active && <div className="mt-3 flex items-center gap-3"><Progress className="h-2 flex-1" value={p.total ? (p.completed / p.total) * 100 : 8} /><span className="text-[12.5px] text-muted tabular-nums">{p.total ? `${num(p.completed)} de ${num(p.total)}` : "Analizando…"}</span></div>}
          </div>
        </div>
        <dl className="mt-5 grid grid-cols-2 gap-4 border-t pt-4 lg:grid-cols-4">{stats.map(([Icon, label, value]) => <div key={label}><dt className="flex items-center gap-1.5 text-[12.5px] text-muted"><Icon className="size-3.5" />{label}</dt><dd className="mt-0.5 text-xl font-semibold tabular-nums">{value}</dd></div>)}</dl>
      </section>
      <Card title="Últimos archivos" action={<Button size="icon" variant="ghost" aria-label="Actualizar" onClick={reload}><RefreshCw /></Button>}>
        {!recent ? <Loading /> : !recent.length ? <Empty>Todavía no hay archivos sincronizados.</Empty> : (
          <ul className="divide-y">{recent.slice(0, 30).map(f => (
            <li key={f.rel_path} className="flex items-center gap-3 py-2"><File className="size-4 shrink-0 text-subtle" /><div className="min-w-0 flex-1" title={f.rel_path}><div className="truncate text-[13.5px]">{baseName(f.rel_path)}</div><div className="truncate text-[12px] text-subtle">{f.rel_path}</div></div><Where local={f.local_present} /><span className="w-20 text-right text-[12.5px] text-muted tabular-nums">{fmtBytes(f.size)}</span>
              {f.local_present ? <Button size="sm" variant="ghost" className="w-26" onClick={() => run(f.rel_path, () => post("/api/explorer/open", { path: f.rel_path }))}>Abrir</Button> : <Button size="sm" className="w-26" busy={busy === f.rel_path} icon={<ArrowDownToLine />} onClick={() => run(f.rel_path, async () => { await post("/api/explorer/download", { path: f.rel_path }); reload(); })}>Descargar</Button>}
            </li>
          ))}</ul>
        )}
      </Card>
    </>
  );
}

export function ActivityView({ events }: { events: Activity[] }) {
  const [filter, setFilter] = useState<"all" | "ok" | "error">("all");
  const list = [...events].reverse().filter(e => filter === "all" || e.level === filter).slice(0, 60);
  return (
    <>
      <Head title="Actividad" detail="Transferencias, cambios, conflictos y errores."><Tabs value={filter} onChange={setFilter} options={[{ value: "all", label: "Todo" }, { value: "ok", label: "Sincronizado" }, { value: "error", label: "Errores" }]} /></Head>
      <Card>{!list.length ? <Empty>Sin actividad reciente.</Empty> : <ul className="divide-y" aria-live="polite">{list.map((e, i) => <li key={i} className="flex items-baseline gap-3 py-2 text-[13px]"><i className={cn("size-2 shrink-0 self-center rounded-full bg-subtle", e.level === "ok" && "bg-ok", e.level === "error" && "bg-bad", e.level.startsWith("warn") && "bg-warn")} /><span className="shrink-0 text-subtle tabular-nums">{time(e.timestamp)}</span><strong className="shrink-0 font-medium">{e.account}</strong><span className="selectable min-w-0 break-words text-muted">{e.message}</span></li>)}</ul>}</Card>
    </>
  );
}

export function ConflictsView({ conflicts, refresh }: { conflicts: Conflict[]; refresh: () => Promise<void> }) {
  const { busy, run } = useBusy();
  const resolve = (c: Conflict, action: "keep_local" | "keep_remote" | "dismiss") => run(`${c.id}`, async () => {
    if (action !== "dismiss" && !(await confirm({ title: action === "keep_local" ? "Quedarte con la de tu PC" : "Quedarte con la de la nube", ok: action === "keep_local" ? "Subir la de mi PC" : "Bajar la de la nube", danger: true, body: <><span className="break-all text-fg">{c.rel_path}</span><p className="mt-2">{action === "keep_local" ? "Reemplaza la versión que está en OneDrive." : "Reemplaza la versión que está en tu PC."}</p></> }))) return;
    await post("/api/conflicts/resolve", { id: c.id, action });
    await refresh();
  });
  return (
    <>
      <Head title="Conflictos" detail="Archivos que cambiaron en tu PC y en la nube al mismo tiempo."><Button icon={<RefreshCw />} busy={busy === "all"} onClick={() => run("all", refresh)}>Actualizar</Button></Head>
      {!conflicts.length && <Card><Empty>No hay conflictos. Tus archivos están en orden.</Empty></Card>}
      {conflicts.map(c => (
        <Card key={c.id} title={<span className="truncate" title={c.rel_path}>{c.rel_path}</span>} action={<Tag tone="warn">{c.account}, {time(c.detected_at)}</Tag>}>
          <p className="mb-3 truncate text-[13px] text-muted">{c.conflict_copy ? `Copia local: ${c.conflict_copy}` : `Política: ${c.policy}`}</p>
          <div className="flex flex-wrap gap-2"><Button size="sm" icon={<FolderOpen />} onClick={() => run("open", () => post("/api/conflicts/open", { id: c.id }))}>Abrir</Button><Button size="sm" disabled={!!busy} onClick={() => resolve(c, "keep_local")}>Usar la de mi PC</Button><Button size="sm" disabled={!!busy} onClick={() => resolve(c, "keep_remote")}>Usar la de la nube</Button><Button size="sm" variant="ghost" disabled={!!busy} onClick={() => resolve(c, "dismiss")}>Descartar aviso</Button></div>
        </Card>
      ))}
    </>
  );
}
