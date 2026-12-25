import { useEffect, useRef } from "react";
import { useGolem } from "../store";
import { relPath, toolLabel } from "../tools";
import { Diff } from "./Diff";
import { Icon } from "./Icon";
import { td, tr } from "../i18n";

const riskText: Record<string, string> = { low: tr("nízké riziko"), medium: tr("střední riziko"), high: tr("vysoké riziko"), critical: tr("kritické riziko") };

/**
 * Žádost o povolení nad polem zprávy. Klávesy A/S/N platí, jen když má karta fokus: ten dostane
 * sama jen tehdy, když uživatel zrovna nic nepíše (písmeno z rozepsané věty nesmí nic povolit).
 */
export function ApprovalCard() {
  const approval = useGolem((s) => s.approvals[0]);
  const more = useGolem((s) => s.approvals.length - 1);
  const { answer, openSession } = useGolem.getState();
  const current = useGolem((s) => s.session?.id);
  const root = useGolem((s) => s.session?.project);
  const sessions = useGolem((s) => s.sessions);
  const card = useRef<HTMLDivElement>(null);
  const first = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!approval) return;
    const el = document.activeElement;
    const typing = (el instanceof HTMLTextAreaElement || el instanceof HTMLInputElement) && el.value.trim() !== "";
    if (!typing && !document.querySelector("dialog[open]")) first.current?.focus();
  }, [approval]);

  if (!approval) return null;
  const a = approval.args ?? {};
  const other = approval.session_id && approval.session_id !== current ? approval.session_id : null;
  const place = other ? Object.entries(sessions).find(([, l]) => l.some((s) => s.id === other)) : null;
  // u ovládání počítače jsou v argumentech jen čísla oken a prvků; co se stane, říká důvod
  const screen = approval.tool.startsWith("screen_") || approval.tool === "golem_setup";
  const plain = screen ? td(approval.reason) : typeof a.command === "string" ? a.command : typeof a.prompt === "string" ? a.prompt : JSON.stringify(a, null, 2);
  return (
    <div className="px-3 min-[760px]:px-6">
      <div
        ref={card}
        role="alertdialog"
        aria-labelledby="approval-title"
        onKeyDown={(e) => {
          if (e.ctrlKey || e.metaKey || e.altKey) return;
          const pick = ({ a: "once", s: "session", n: "deny", escape: "deny" } as const)[e.key.toLowerCase() as "a"];
          if (!pick) return;
          e.preventDefault();
          e.stopPropagation();
          answer(approval.request_id, pick);
        }}
        className="unfold mx-auto mb-2.5 max-w-[860px] rounded-2xl border border-brass/50 bg-rock-850 p-4"
      >
        <div className="flex items-start gap-3">
          <Icon name="shield" size={20} className="mt-0.5 text-brass" />
          <div className="min-w-0 flex-1">
            <h2 id="approval-title" className="font-medium">
              {tr("Golem se ptá:")} {toolLabel(approval.tool).toLocaleLowerCase("cs")}
              {typeof a.path === "string" && (
                <span className="ml-1.5 font-mono text-[13px] [overflow-wrap:anywhere] text-chalk-dim" title={a.path}>
                  {relPath(a.path, place?.[0] ?? root)}
                </span>
              )}
            </h2>
            <p className="text-[13px] text-rock-400">
              {riskText[approval.risk] ?? approval.risk}
              {approval.reason && !screen && `, ${td(approval.reason)}`}
              {more > 0 && tr(", čeká ještě {0}", more)}
            </p>
          </div>
          {other && place && (
            <button type="button" onClick={() => openSession(other, place[0])} className="shrink-0 rounded-md px-2 py-0.5 text-[13px] text-glow hover:bg-rock-800">
              {tr("Z jiného chatu, otevřít")}
            </button>
          )}
        </div>
        <div className={`mt-3 max-h-64 overflow-auto rounded-xl bg-rock-950 ${screen ? "font-sans text-[14px] [&_pre]:font-sans" : "font-mono text-[12.5px]"}`}>
          {typeof a.path === "string" && (typeof a.new_text === "string" || typeof a.content === "string") ? <Diff args={a} /> : <pre className="p-3 whitespace-pre-wrap">{plain}</pre>}
        </div>
        <div className="mt-3 flex flex-wrap gap-2">
          <button ref={first} type="button" onClick={() => answer(approval.request_id, "once")} className="rounded-lg bg-brass px-3.5 py-1.5 font-medium text-rock-950 hover:brightness-110">
            {tr("Povolit")} <kbd className="ml-1 font-sans text-[12px] opacity-60">{tr("A")}</kbd>
          </button>
          <button type="button" onClick={() => answer(approval.request_id, "session")} className="rounded-lg border border-rock-600 px-3.5 py-1.5 hover:bg-rock-800">
            {tr("Povolit v tomto chatu")} <kbd className="ml-1 font-sans text-[12px] opacity-60">{tr("S")}</kbd>
          </button>
          <button type="button" onClick={() => answer(approval.request_id, "deny")} className="ml-auto rounded-lg px-3.5 py-1.5 text-chalk-dim hover:bg-rock-800 hover:text-chalk">
            {tr("Zamítnout")} <kbd className="ml-1 font-sans text-[12px] opacity-60">{tr("N")}</kbd>
          </button>
        </div>
      </div>
    </div>
  );
}
