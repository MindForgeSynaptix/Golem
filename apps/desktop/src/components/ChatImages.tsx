import { useEffect, useState } from "react";
import { imageUrl, phone } from "../connection";
import { Dialog } from "./Dialog";
import { Icon } from "./Icon";
import { tr } from "../i18n";

/** Adresa obrázku; telefon si uložený obrázek nejdřív vyžádá od počítače. */
function useImage(src: string, onGone: () => void): string {
  const remote = phone !== null && src.startsWith("b3:");
  const [url, setUrl] = useState(() => (remote ? "" : imageUrl(src)));
  useEffect(() => {
    if (!remote) return setUrl(imageUrl(src));
    let alive = true;
    phone!.image(src).then((u) => alive && setUrl(u), () => alive && onGone());
    return () => void (alive = false);
  }, [src, remote]); // eslint-disable-line react-hooks/exhaustive-deps
  return url;
}

function Thumb({ src, size, onRemove }: { src: string; size: number; onRemove?: () => void }) {
  const [open, setOpen] = useState(false);
  const [gone, setGone] = useState(false);
  const url = useImage(src, () => setGone(true));
  if (gone) return <span className="text-[13px] text-rock-400">{tr("Obrázek už není uložený")}</span>;
  return (
    <span className="relative">
      <button type="button" onClick={() => setOpen(true)} title={tr("Zvětšit")} className="block overflow-hidden rounded-lg border border-rock-600 hover:border-rock-500">
        {url ? <img src={url} alt={tr("Přiložený obrázek")} onError={() => setGone(true)} style={{ height: size, maxWidth: size * 2 }} className="block object-cover" /> : <span className="block bg-rock-800" style={{ height: size, width: size }} />}
      </button>
      {onRemove && (
        <button type="button" onClick={onRemove} aria-label={tr("Odebrat obrázek")} title={tr("Odebrat")} className="remove absolute -top-1.5 -right-1.5 rounded-full border border-rock-600 bg-rock-800 p-0.5 text-chalk-dim hover:text-chalk">
          <Icon name="close" size={13} />
        </button>
      )}
      {open && (
        <Dialog title={tr("Obrázek")} onClose={() => setOpen(false)} wide>
          <div className="min-h-0 overflow-auto px-5 pb-5">
            <img src={url} alt={tr("Přiložený obrázek")} className="mx-auto max-h-[72vh] rounded-lg object-contain" />
          </div>
        </Dialog>
      )}
    </span>
  );
}

/** Náhledy obrázků ze zprávy, z výsledku nástroje nebo připravených k odeslání. */
export function ChatImages({ images, size = 120, onRemove }: { images: string[]; size?: number; onRemove?: (index: number) => void }) {
  return (
    <span className="flex flex-wrap gap-2">
      {images.map((src, i) => (
        <Thumb key={src.slice(-80) + i} src={src} size={size} onRemove={onRemove && (() => onRemove(i))} />
      ))}
    </span>
  );
}
