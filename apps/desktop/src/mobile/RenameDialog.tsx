import { useState } from "react";
import { Dialog } from "../components/Dialog";
import { useGolem } from "../store";
import { tr } from "../i18n";
import { primary } from "./ui";

export function RenameDialog({ id, project, title, onClose }: { id: string; project: string; title: string; onClose: () => void }) {
  const [text, setText] = useState(title);
  return (
    <Dialog title={tr("Přejmenovat")} onClose={onClose}>
      <form
        className="px-5 pb-5"
        onSubmit={(e) => {
          e.preventDefault();
          if (text.trim() && text.trim() !== title) useGolem.getState().renameSession(id, project, text.trim());
          onClose();
        }}
      >
        <input autoFocus value={text} onChange={(e) => setText(e.target.value)} aria-label={tr("Nový název chatu")} className="h-12 w-full rounded-xl border border-rock-600 bg-rock-900 px-3.5" />
        <button type="submit" disabled={!text.trim()} className={`${primary} mt-3`}>
          {tr("Uložit")}
        </button>
      </form>
    </Dialog>
  );
}
