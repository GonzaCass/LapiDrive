import { ArrowDownToLine, File, Folder, Search } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { baseName, get, post, type Indexed } from "./api";
import { toastError } from "./kit/feedback";
import { Button, Empty } from "./kit/ui";
import { useBusy, Where } from "./shared";

export function SearchPalette({ open, onClose, refresh }: { open: boolean; onClose: () => void; refresh: () => void }) {
  const ref = useRef<HTMLDialogElement>(null);
  const [q, setQ] = useState("");
  const [items, setItems] = useState<Indexed[] | null>(null);
  const [round, setRound] = useState(0);
  const { busy, run } = useBusy();
  useEffect(() => { if (open && !ref.current?.open) { setQ(""); setItems(null); ref.current?.showModal(); } else if (!open) ref.current?.close(); }, [open]);
  useEffect(() => {
    if (!q.trim()) return setItems(null);
    let stale = false;
    const t = setTimeout(() => get<Indexed[]>(`/api/search?q=${encodeURIComponent(q)}`).then(r => { if (!stale) setItems(r); }).catch(toastError), 120);
    return () => { stale = true; clearTimeout(t); };
  }, [q, round]);
  return (
    <dialog ref={ref} onClose={onClose} onClick={e => e.target === ref.current && onClose()} className="mx-auto mt-[12vh] w-[min(680px,calc(100%-32px))] overflow-hidden rounded-2xl border border-line-strong bg-surface text-fg shadow-2xl backdrop:bg-black/60 open:animate-enter">
      <div className="flex items-center gap-3 border-b px-4"><Search className="size-4.5 text-subtle" /><input autoFocus aria-label="Buscar" placeholder="Nombre del archivo o carpeta" value={q} onChange={e => setQ(e.target.value)} className="h-13 flex-1 bg-transparent text-[15px] outline-none select-text placeholder:text-subtle" /></div>
      <div className="max-h-[52vh] overflow-y-auto px-4 py-2">
        {!items ? <Empty>Busca en el índice de tu PC, no usa internet.</Empty> : !items.length ? <Empty>No hay nada con ese nombre.</Empty> : items.map(f => (
          <div key={f.rel_path} className="flex items-center gap-3 border-b py-2.5 last:border-0">
            {f.is_dir ? <Folder className="size-4 shrink-0 text-accent" /> : <File className="size-4 shrink-0 text-subtle" />}
            <div className="min-w-0 flex-1" title={f.rel_path}><div className="truncate text-[13.5px]">{baseName(f.rel_path)}</div><div className="truncate text-[12px] text-subtle">{f.rel_path}</div></div><Where local={f.local_present} />
            {f.local_present ? <Button size="sm" onClick={() => run("o", () => post("/api/explorer/open", { path: f.rel_path }))}>Abrir</Button> : !f.is_dir && <Button size="sm" busy={busy === f.rel_path} icon={<ArrowDownToLine />} onClick={() => run(f.rel_path, async () => { await post("/api/explorer/download", { path: f.rel_path }); setRound(n => n + 1); refresh(); })}>Descargar</Button>}
          </div>
        ))}
      </div>
    </dialog>
  );
}
