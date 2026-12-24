import { useEffect, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { Icon } from "./Icon";
import { tr } from "../i18n";

/** Okno nad aplikací: Esc a klik mimo zavře, fokus zůstane uvnitř (nativní <dialog>). */
export function Dialog({ title, onClose, children, wide = false }: { title: string; onClose: () => void; children: ReactNode; wide?: boolean }) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const d = ref.current;
    if (d && !d.open) d.showModal();
  }, []);
  return createPortal(
    <dialog
      ref={ref}
      aria-label={title}
      onCancel={(e) => {
        e.preventDefault();
        onClose();
      }}
      onPointerDown={(e) => {
        if (e.target === ref.current) onClose();
      }}
      className={`m-auto w-[calc(100vw-2rem)] ${wide ? "max-w-[960px]" : "max-w-[560px]"} rounded-2xl border border-rock-600 bg-rock-850 p-0 text-chalk shadow-2xl shadow-black/60 backdrop:bg-rock-950/70`}
    >
      <div className="unfold flex max-h-[85vh] flex-col">
        <div className="flex items-center gap-3 px-5 pt-4 pb-2">
          <h2 className="min-w-0 flex-1 truncate font-display text-lg font-semibold">{title}</h2>
          <button type="button" onClick={onClose} aria-label={tr("Zavřít")} className="-mr-1.5 rounded-lg p-1.5 text-rock-400 hover:bg-rock-800 hover:text-chalk">
            <Icon name="close" />
          </button>
        </div>
        {children}
      </div>
    </dialog>,
    document.body,
  );
}
