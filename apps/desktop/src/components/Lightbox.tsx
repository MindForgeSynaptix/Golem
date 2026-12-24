import { useState } from "react";
import { mediaUrl } from "../connection";
import { panel, type MediaItem } from "../panels";
import { useGolem } from "../store";
import { Dialog } from "./Dialog";
import { tr } from "../i18n";

/** Obrázek přes celé okno s tím, z čeho vznikl. */
export function Lightbox({ item, onClose, onDeleted }: { item: Partial<MediaItem> & { file: string }; onClose: () => void; onDeleted?: () => void }) {
  const setInsert = useGolem((s) => s.setInsert);
  const [sure, setSure] = useState(false);
  const [error, setError] = useState<string | null>(null);
  return (
    <Dialog title={item.prompt || tr("Obrázek")} onClose={onClose} wide>
      <div className="min-h-0 overflow-auto px-5">
        <img src={mediaUrl(item.file)} alt={item.prompt ?? tr("Obrázek")} className="mx-auto max-h-[62vh] rounded-lg object-contain" />
        {item.model && (
          <p className="mt-3 text-[13px] text-rock-400">
            {item.width} × {item.height}{tr(", model")} {item.model}{tr(", seed")} {item.seed}{tr(", hotovo za")} {Math.round(item.elapsed_s ?? 0)} {tr("s")}
          </p>
        )}
        {error && <p className="mt-2 text-cinnabar">{error}</p>}
      </div>
      <div className="flex flex-wrap gap-2 px-5 py-4">
        <button
          type="button"
          onClick={() => {
            setInsert(tr("Uprav obrázek golem-media:{0} takto: ", item.file));
            onClose();
          }}
          className="rounded-lg bg-glow px-4 py-1.5 font-medium text-rock-950 hover:brightness-110"
        >
          {tr("Upravit s Golemem")}
        </button>
        <a href={mediaUrl(item.file)} download={item.file.split("/").pop()} target="_blank" rel="noreferrer" className="rounded-lg border border-rock-600 px-4 py-1.5 hover:bg-rock-800">
          {tr("Uložit")}
        </a>
        {onDeleted && (
          <button
            type="button"
            onClick={() => {
              if (!sure) return setSure(true);
              panel({ op: "media_delete", file: item.file })
                .then(onDeleted)
                .catch((e: Error) => setError(e.message));
            }}
            onBlur={() => setSure(false)}
            className="ml-auto rounded-lg px-4 py-1.5 text-cinnabar hover:bg-rock-800"
          >
            {sure ? tr("Opravdu smazat?") : tr("Smazat")}
          </button>
        )}
      </div>
    </Dialog>
  );
}
