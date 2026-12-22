import { ArrowDownToLine, ArrowUp, Ban, CloudUpload, ExternalLink, File, Folder, History, Link, RefreshCw, RotateCcw } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { get, post, type Entry, type Version } from "./api";
import { confirm, toast } from "./kit/feedback";
import { cn, errText, fmtBytes } from "./kit/lib";
import { Button, Card, Empty, Input, Loading, Modal, Table, Tabs, Tag } from "./kit/ui";
import { Head, useBusy, Where } from "./shared";

type Filter = "all" | "on_prem" | "on_cloud" | "excluded";
export function Explorer({ refresh }: { refresh: () => void }) {
  const { busy, run } = useBusy();
  const [source, setSource] = useState<"unified" | "remote">("unified");
  const [path, setPath] = useState("");
  const [items, setItems] = useState<Entry[] | string | null>(null);
  const [filter, setFilter] = useState<Filter>("all");
  const [q, setQ] = useState("");
  const [versions, setVersions] = useState<string | null>(null);
  const request = useRef(0);

  const load = useCallback(async () => {
    const mine = ++request.current;
    try { const r = await get<{ items: Entry[] }>(`/api/explorer/list?source=${source}&path=${encodeURIComponent(path)}`); if (mine === request.current) setItems(r.items ?? []); }
    catch (e) { if (mine === request.current) setItems(errText(e)); }
  }, [source, path]);
  useEffect(() => { setItems(null); load(); }, [load]);

  const act = (key: string, url: string, payload: unknown) => run(key, async () => { await post(url, payload); await load(); refresh(); });
  const freeFolder = async (e: Entry) => { if (await confirm({ title: "Liberar espacio", ok: "Liberar", body: <>Se quitan de tu PC las copias de <b className="text-fg">{e.name}</b>. Los archivos siguen en OneDrive y los podés volver a bajar.</> })) act(e.path, "/api/explorer/free-folder", { path: e.path }); };
  const share = (e: Entry) => run(e.path, async () => {
    const r = await post("/api/explorer/share", { path: e.path, edit: false }, true);
    if (!r.ok || !r.url) throw new Error(r.message || "No se pudo generar el enlace.");
    try { await navigator.clipboard.writeText(r.url); toast("Enlace copiado. Quien lo tenga puede ver el archivo."); } catch { toast(r.url); }
  });
  const parts = path.split("/").filter(Boolean);
  const shown = Array.isArray(items) ? items.filter(e => e.name.toLowerCase().includes(q.trim().toLowerCase()) && (filter === "all" || (filter === "excluded" ? e.excluded : filter === "on_cloud" ? e.location === "on_cloud" : e.location !== "on_cloud"))) : [];
  const icon = (e: Entry, label: string, Icon: typeof Link, onClick: () => void) => <Button size="icon" variant="ghost" aria-label={`${label}: ${e.name}`} title={label} disabled={busy === e.path} onClick={onClick}><Icon /></Button>;

  return (
    <>
      <Head title="Archivos" detail="Elegí qué tener en tu PC y qué dejar solo en la nube."><Tabs value={source} onChange={s => { setSource(s); setPath(""); }} options={[{ value: "unified", label: "Todo" }, { value: "remote", label: "Nube en vivo" }]} /><Button icon={<RefreshCw />} onClick={() => { setItems(null); load(); }}>Actualizar</Button></Head>
      <Card>
        <div className="mb-3 flex flex-wrap items-center gap-2.5">
          <Button size="icon" variant="outline" aria-label="Subir un nivel" title="Subir un nivel" disabled={!path} onClick={() => setPath(parts.slice(0, -1).join("/"))}><ArrowUp /></Button>
          <nav aria-label="Ruta" className="flex min-w-0 flex-1 flex-wrap items-center gap-1 text-[13.5px] text-subtle"><button type="button" className="rounded px-1 hover:text-fg" onClick={() => setPath("")}>OneDrive</button>{parts.map((p, i) => <span key={i}>/<button type="button" className="ml-1 rounded px-1 hover:text-fg" onClick={() => setPath(parts.slice(0, i + 1).join("/"))}>{p}</button></span>)}</nav>
          <Tabs value={filter} onChange={setFilter} options={[{ value: "all", label: "Todos" }, { value: "on_prem", label: "En tu PC" }, { value: "on_cloud", label: "En la nube" }, { value: "excluded", label: "Excluidos" }]} />
          <div className="w-44"><Input type="search" placeholder="Filtrar" aria-label="Filtrar esta carpeta" value={q} onChange={e => setQ(e.target.value)} /></div>
        </div>
        {items === null ? <Loading /> : typeof items === "string" ? <Empty>{items}</Empty> : !shown.length ? <Empty>No hay nada para mostrar acá.</Empty> : (
          <Table head={["Nombre", "Tamaño", "Estado", ""]}>
            {shown.map(e => (
              <tr key={e.path} className={cn(e.excluded && "opacity-60")}>
                <td className="max-w-90">{e.is_dir ? <button type="button" className="flex max-w-full items-center gap-2 font-medium hover:text-accent" onClick={() => setPath(e.path)}><Folder className="size-4 shrink-0 text-accent" /><span className="truncate">{e.name}</span></button> : <span className="flex items-center gap-2" title={e.path}><File className="size-4 shrink-0 text-subtle" /><span className="truncate">{e.name}</span></span>}</td>
                <td className="whitespace-nowrap text-muted tabular-nums">{e.is_dir ? "Carpeta" : fmtBytes(e.size)}</td>
                <td>{e.excluded ? <Tag tone="bad"><Ban />Excluido</Tag> : e.location === "local_only" ? <Tag tone="warn"><CloudUpload />Falta subir</Tag> : <Where local={e.location === "on_prem"} />}</td>
                <td><div className="flex justify-end gap-0.5">
                  {e.is_dir && !e.excluded && <>{icon(e, "Bajar toda la carpeta", ArrowDownToLine, () => run(e.path, () => post("/api/explorer/download-folder", { path: e.path })))}{icon(e, "Dejar solo en la nube", CloudUpload, () => freeFolder(e))}</>}
                  {!e.is_dir && <>
                    {e.location === "on_cloud" && !e.excluded && icon(e, "Descargar", ArrowDownToLine, () => act(e.path, "/api/explorer/download", { path: e.path }))}
                    {e.local_exists && icon(e, "Abrir", ExternalLink, () => run(e.path, () => post("/api/explorer/open", { path: e.path })))}
                    {e.location === "on_prem" && e.remote_id && icon(e, "Dejar solo en la nube", CloudUpload, () => act(e.path, "/api/explorer/free-space", { path: e.path }))}
                    {e.remote_id && <>{icon(e, "Copiar enlace para compartir", Link, () => share(e))}{icon(e, "Versiones anteriores", History, () => setVersions(e.path))}</>}
                  </>}
                  {icon(e, e.excluded ? "Volver a sincronizar" : "Dejar de sincronizar", e.excluded ? RotateCcw : Ban, () => act(e.path, "/api/explorer/toggle-exclude", { path: e.path, is_dir: e.is_dir, exclude: !e.excluded }))}
                </div></td>
              </tr>
            ))}
          </Table>
        )}
      </Card>
      <Versions path={versions} onClose={() => setVersions(null)} />
    </>
  );
}

function Versions({ path, onClose }: { path: string | null; onClose: () => void }) {
  const { busy, run } = useBusy();
  const [list, setList] = useState<Version[] | string | null>(null);
  useEffect(() => {
    if (!path) return;
    setList(null);
    get<{ versions: Version[] }>(`/api/explorer/versions?path=${encodeURIComponent(path)}`).then(r => setList(r.versions ?? [])).catch(e => setList(errText(e)));
  }, [path]);
  return (
    <Modal open={!!path} onClose={onClose} title="Versiones anteriores">
      <p className="mb-2 text-[13px] break-all text-muted">{path}</p>
      {list === null ? <Loading>Preguntándole a OneDrive…</Loading> : typeof list === "string" ? <Empty>{list}</Empty> : !list.length ? <Empty>No hay versiones anteriores.</Empty> : list.map(v => (
        <div key={v.id} className="flex items-center justify-between gap-3 border-b py-2.5 last:border-0"><div className="text-[13.5px]"><div className="font-medium">Versión {v.id}</div><div className="text-[12.5px] text-muted">{v.lastModifiedDateTime ? new Date(v.lastModifiedDateTime).toLocaleString("es-AR") : "Sin fecha"}, {fmtBytes(v.size)}</div></div><Button size="sm" busy={busy === v.id} onClick={() => run(v.id, async () => { await post("/api/explorer/restore-version", { path, version_id: v.id }); onClose(); })}>Restaurar</Button></div>
      ))}
    </Modal>
  );
}
