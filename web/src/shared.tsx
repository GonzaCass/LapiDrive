import { Cloud, HardDrive } from "lucide-react";
import { useEffect, useRef, useState, type ComponentProps, type ReactNode } from "react";
import { toastError } from "./kit/feedback";
import { cn } from "./kit/lib";
import { Tag } from "./kit/ui";

export const Where = ({ local }: { local: boolean }) => (local ? <Tag tone="ok"><HardDrive />En tu PC</Tag> : <Tag tone="accent"><Cloud />En la nube</Tag>);

export function Head({ title, detail, children }: { title: string; detail: ReactNode; children?: ReactNode }) {
  return <div className="flex flex-wrap items-end justify-between gap-3"><div><h1 className="text-xl font-semibold">{title}</h1><p className="mt-0.5 text-[13px] text-muted">{detail}</p></div><div className="flex flex-wrap gap-2">{children}</div></div>;
}
const FIELD = "w-full rounded-lg border border-line-strong bg-rail px-3 text-[13.5px] outline-none focus:border-primary/60 focus:ring-3 focus:ring-primary/20";
export const Area = ({ className, ...props }: ComponentProps<"textarea">) => <textarea spellCheck={false} className={cn(FIELD, "py-2 font-mono text-[12.5px] select-text", className)} {...props} />;
export const Select = ({ className, ...props }: ComponentProps<"select">) => <select className={cn(FIELD, "h-9", className)} {...props} />;
export const Check = ({ label, checked, onChange }: { label: ReactNode; checked: boolean; onChange: (v: boolean) => void }) => <label className="flex cursor-pointer items-center gap-2.5 py-1.5 text-[13.5px]"><input type="checkbox" className="size-4 shrink-0" checked={checked} onChange={e => onChange(e.target.checked)} />{label}</label>;

export function useBusy() {
  const [busy, setBusy] = useState<string | null>(null);
  const run = async (key: string, action: () => Promise<unknown>) => { setBusy(key); try { await action(); } catch (e) { toastError(e); } finally { setBusy(null); } };
  return { busy, run };
}
/** Copia editable de la configuración. Los avisos en vivo no pisan lo que estás escribiendo. */
export function useDraft<T>(source: T) {
  const [draft, setDraft] = useState(() => structuredClone(source));
  const key = JSON.stringify(source);
  const base = useRef(key);
  useEffect(() => {
    if (key === base.current) return;
    base.current = key;
    setDraft(JSON.parse(key));
  }, [key]);
  return [draft, setDraft, JSON.stringify(draft) !== key] as const;
}
