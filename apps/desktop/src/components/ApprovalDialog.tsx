import { useEffect, useRef } from "react";
import { useGolem } from "../store";

const riskText: Record<string, string> = { low: "nízké", medium: "střední", high: "vysoké", critical: "kritické" };

/** Žádost agenta o povolení akce. Klávesy: A jednou, S v této relaci, N zamítnout. */
export function ApprovalDialog() {
  const approval = useGolem((s) => s.approvals[0]);
  const answer = useGolem((s) => s.answer);
  const first = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!approval) return;
    first.current?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      const k = e.key.toLowerCase();
      const pick = (k === "a" ? "once" : k === "s" ? "session" : k === "n" || k === "escape" ? "deny" : null) as "once" | "session" | "deny" | null;
      if (!pick) return;
      // klávesa patří dialogu, ne poli zprávy pod ním
      e.preventDefault();
      e.stopPropagation();
      answer(approval.request_id, pick);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [approval, answer]);

  if (!approval) return null;
  const a = approval.args ?? {};
  const detail =
    typeof a.command === "string"
      ? a.command
      : typeof a.content === "string" && typeof a.path === "string"
        ? `${a.path}\n\n${a.content}`
        : JSON.stringify(a, null, 2);

  return (
    <div className="fixed inset-0 z-20 flex items-end justify-center bg-clay-950/60 p-6" role="dialog" aria-modal="true" aria-labelledby="approval-title">
      <div className="w-full max-w-[720px] rounded-xl border border-brass/60 bg-clay-850 p-5 shadow-2xl">
        <h2 id="approval-title" className="font-display text-lg font-semibold text-brass">
          Agent žádá o povolení
        </h2>
        <p className="mt-1 text-parchment-dim">
          Nástroj <span className="font-mono text-parchment">{approval.tool}</span>, riziko {riskText[approval.risk] ?? approval.risk}.
          Pravidlo: {approval.reason}
        </p>
        <pre className="mt-3 max-h-72 overflow-auto rounded-lg bg-clay-950 p-3 font-mono text-[12.5px] whitespace-pre-wrap">{detail}</pre>
        <div className="mt-4 flex flex-wrap gap-2">
          <button ref={first} onClick={() => answer(approval.request_id, "once")} className="rounded-lg bg-brass px-4 py-2 font-medium text-clay-950">
            Povolit jednou <kbd className="ml-1 opacity-60">A</kbd>
          </button>
          <button onClick={() => answer(approval.request_id, "session")} className="rounded-lg border border-brass/70 px-4 py-2 text-brass hover:bg-clay-800">
            Povolit v této relaci <kbd className="ml-1 opacity-60">S</kbd>
          </button>
          <button onClick={() => answer(approval.request_id, "deny")} className="ml-auto rounded-lg border border-clay-500 px-4 py-2 text-parchment-dim hover:bg-clay-800">
            Zamítnout <kbd className="ml-1 opacity-60">N</kbd>
          </button>
        </div>
      </div>
    </div>
  );
}
