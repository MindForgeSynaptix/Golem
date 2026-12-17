import { useEffect, useRef, useState } from "react";
import { useGolem } from "../store";

export function Composer() {
  const { session, running, send, cancel } = useGolem();
  const [text, setText] = useState("");
  const ref = useRef<HTMLTextAreaElement>(null);
  const busy = running === session?.id;
  const otherBusy = running !== null && !busy;

  useEffect(() => {
    ref.current?.focus();
  }, [session?.id]);

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = Math.min(el.scrollHeight, 240) + "px";
    el.style.overflowY = el.scrollHeight > 240 ? "auto" : "hidden";
  }, [text]);

  const submit = () => {
    if (!text.trim() || busy || otherBusy) return;
    send(text);
    setText("");
  };

  return (
    <div className="border-t border-clay-700 bg-clay-900 px-6 py-3">
      <div className="mx-auto flex max-w-[860px] items-end gap-3">
        <textarea
          ref={ref}
          rows={1}
          value={text}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              submit();
            } else if (e.key === "Escape" && busy) {
              cancel();
            }
          }}
          placeholder={otherBusy ? "Agent pracuje v jiné relaci…" : "Úkol pro agenta (Enter odešle)"}
          title="Enter odešle, Shift+Enter nový řádek, Esc zastaví běh"
          aria-label="Zpráva pro agenta"
          className="min-h-[42px] flex-1 resize-none rounded-lg border border-clay-700 bg-clay-850 px-3.5 py-2.5 placeholder:text-clay-500 focus:border-verdigris-dim focus:outline-none"
        />
        {busy ? (
          <button onClick={cancel} className="h-[42px] rounded-lg border border-clay-500 px-4 text-parchment-dim hover:bg-clay-800">
            Zastavit
          </button>
        ) : (
          <button
            onClick={submit}
            disabled={!text.trim() || otherBusy}
            className="h-[42px] rounded-lg bg-verdigris px-4 font-medium text-clay-950 disabled:opacity-40"
          >
            Odeslat
          </button>
        )}
      </div>
    </div>
  );
}
