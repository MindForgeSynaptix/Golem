import { useState } from "react";
import { imageUrl } from "../connection";
import { Dialog } from "./Dialog";
import { Icon } from "./Icon";
import { tr } from "../i18n";

function Thumb({ src, size, onRemove }: { src: string; size: number; onRemove?: () => void }) {
  const [open, setOpen] = useState(false);
  const [gone, setGone] = useState(false);
  if (gone) return <span className="text-[13px] text-rock-400">{tr("Obrázek už není uložený")}</span>;
  return (
    <span className="relative">
      <button type="button" onClick={() => setOpen(true)} title={tr("Zvětšit")} className="block overflow-hidden rounded-lg border border-rock-600 hover:border-rock-500">
        <img src={imageUrl(src)} alt={tr("Přiložený obrázek")} onError={() => setGone(true)} style={{ height: size, maxWidth: size * 2 }} className="block object-cover" />
      </button>
      {onRemove && (
        <button type="button" onClick={onRemove} aria-label={tr("Odebrat obrázek")} title={tr("Odebrat")} className="absolute -top-1.5 -right-1.5 rounded-full border border-rock-600 bg-rock-800 p-0.5 text-chalk-dim hover:text-chalk">
          <Icon name="close" size={13} />
        </button>
      )}
      {open && (
        <Dialog title={tr("Obrázek")} onClose={() => setOpen(false)} wide>
          <div className="min-h-0 overflow-auto px-5 pb-5">
            <img src={imageUrl(src)} alt={tr("Přiložený obrázek")} className="mx-auto max-h-[72vh] rounded-lg object-contain" />
          </div>
        </Dialog>
      )}
    </span>
  );
}

/** Náhledy obrázků ze zprávy, z výsledku nástroje nebo připravených k odeslání. */
export function ChatImages({ images, size = 120, onRemove }: { images: string[]; size?: number; onRemove?: (index: number) => void }) {
  return (
    <div className="flex flex-wrap gap-2">
      {images.map((src, i) => (
        <Thumb key={src.slice(-80) + i} src={src} size={size} onRemove={onRemove && (() => onRemove(i))} />
      ))}
    </div>
  );
}
