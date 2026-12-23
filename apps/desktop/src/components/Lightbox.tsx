import { useState } from "react";
import { mediaUrl } from "../connection";
import { panel, type MediaItem } from "../panels";
import { useGolem } from "../store";
import { Dialog } from "./Dialog";

/** Obrázek přes celé okno s tím, z čeho vznikl. */
export function Lightbox({ item, onClose, onDeleted }: { item: Partial<MediaItem> & { file: string }; onClose: () => void; onDeleted?: () => void }) {
  const setInsert = useGolem((s) => s.setInsert);
  const [sure, setSure] = useState(false);
  const [error, setError] = useState<string | null>(null);
  return (
    <Dialog title={item.prompt || "Obrázek"} onClose={onClose} wide>
      <div className="min-h-0 overflow-auto px-5">
        <img src={mediaUrl(item.file)} alt={item.prompt ?? "Obrázek"} className="mx-auto max-h-[62vh] rounded-lg object-contain" />
        {item.model && (
          <p className="mt-3 text-[13px] text-rock-400">
            {item.width} × {item.height}, model {item.model}, seed {item.seed}, hotovo za {Math.round(item.elapsed_s ?? 0)} s
          </p>
        )}
        {error && <p className="mt-2 text-cinnabar">{error}</p>}
      </div>
      <div className="flex flex-wrap gap-2 px-5 py-4">
        <button
          type="button"
          onClick={() => {
            setInsert(`Uprav obrázek golem-media:${item.file} takto: `);
            onClose();
          }}
          className="rounded-lg bg-glow px-4 py-1.5 font-medium text-rock-950 hover:brightness-110"
        >
          Upravit s Golemem
        </button>
        <a href={mediaUrl(item.file)} download={item.file.split("/").pop()} target="_blank" rel="noreferrer" className="rounded-lg border border-rock-600 px-4 py-1.5 hover:bg-rock-800">
          Uložit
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
            {sure ? "Opravdu smazat?" : "Smazat"}
          </button>
        )}
      </div>
    </Dialog>
  );
}
