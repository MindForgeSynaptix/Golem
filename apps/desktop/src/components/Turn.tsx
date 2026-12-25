import { memo, useEffect, useRef, useState } from "react";
import type { Item, Step } from "../items";
import { phone } from "../connection";
import { useGolem } from "../store";
import { relPath, toolLabel } from "../tools";
import { ChatImages } from "./ChatImages";
import { Diff } from "./Diff";
import { Icon } from "./Icon";
import { Markdown } from "./Markdown";
import { SubagentLinks } from "./Subagent";
import { ReadAloud } from "./Voice";
import { SetupCard } from "./SetupCard";
import { LOCALE, tr } from "../i18n";

function argSummary(args: unknown, root?: string, preview?: string): string {
  const a = (args ?? {}) as Record<string, unknown>;
  if (typeof a.path === "string" && !a.command) return relPath(a.path, root);
  const v = a.command ?? a.pattern ?? a.query ?? a.url ?? a.description ?? a.prompt ?? a.style ?? a.title ?? a.name;
  if (typeof v === "string") return v;
  if (Array.isArray(a.items)) return `${a.items.filter((i) => (i as { status?: string }).status === "done").length} / ${a.items.length}`;
  if (Array.isArray(a.apps)) return a.apps.join(", ");
  if (typeof a.window === "string") {
    // ovládání okna: odkazy prvků (e12) nic neříkají, cíl je na prvním řádku výsledku
    const target = preview?.match(/^Hotovo \([^:)]*: ([^\n]*?)(?:, otevřelo se nové okno)?\)\. /)?.[1];
    return [a.text ?? a.keys ?? a.find, target].filter((v) => typeof v === "string").join(" → ");
  }
  if (a.topic === "telegram") return "Telegram";
  if (a.topic === "discord") return "Discord";
  if (a.topic === "modules") return tr("moduly");
  if (a.topic === "computer") return tr("podle počítače");
  const s = JSON.stringify(a);
  return s === "{}" ? "" : s;
}

const nodeColor: Record<string, string> = {
  running: "bg-glow",
  ok: "bg-rock-400",
  failed: "bg-cinnabar",
  denied: "bg-brass",
};

/** Jak dlouho už nástroj běží (od třetí vteřiny, ať krátké kroky neblikají). */
function Running() {
  const [s, setS] = useState(0);
  useEffect(() => {
    const start = Date.now();
    const t = setInterval(() => setS(Math.floor((Date.now() - start) / 1000)), 1000);
    return () => clearInterval(t);
  }, []);
  return <span className="tabular-nums">{s < 3 ? tr("běží") : tr("běží {0} s", s)}</span>;
}

function ToolStep({ step }: { step: Extract<Step, { kind: "tool" }> }) {
  const [open, setOpen] = useState(false);
  // žádost o povolení nenese id volání → poznat podle nástroje a argumentů
  const asks = useGolem((s) => step.status === "running" && s.approvals.some((a) => a.tool === step.tool && JSON.stringify(a.args) === JSON.stringify(step.args)));
  const root = useGolem((s) => s.session?.project);
  const summary = argSummary(step.args, root, step.preview);
  const label =
    step.status === "denied" ? tr("zamítnuto") : step.status === "failed" ? tr("chyba") : asks ? tr("čeká na tebe") : step.ms != null && step.ms >= 1000 ? `${(step.ms / 1000).toLocaleString(LOCALE, { maximumFractionDigits: 1 })} s` : "";
  const args = (step.args ?? {}) as Record<string, unknown>;
  const changes = (step.tool === "edit" || step.tool === "write") && typeof args.path === "string";
  return (
    <div className="relative py-1">
      <span className={`node ${asks ? "bg-brass" : nodeColor[step.status]} ${step.status === "running" && !asks ? "running" : ""}`} />
      <button
        onClick={() => setOpen(!open)}
        aria-expanded={open}
        title={step.tool}
        className="group flex w-full items-baseline gap-2 rounded text-left"
      >
        <span className="shrink-0 text-[13.5px] text-chalk-dim group-hover:text-chalk">
          {step.agent && <span className="text-rock-400">{step.agent}: </span>}
          {toolLabel(step.tool)}
        </span>
        <span className="min-w-0 flex-1 truncate font-mono text-[12.5px] text-rock-400">{summary}</span>
        <span className={`shrink-0 text-[12px] ${step.status === "failed" ? "text-cinnabar" : step.status === "denied" || asks ? "text-brass" : "text-rock-400"}`}>
          {step.status === "running" && !asks ? <Running /> : label}
        </span>
      </button>
      {!!step.images?.length && (
        <div className="mt-1.5 mb-1">
          <ChatImages images={step.images} />
        </div>
      )}
      {step.tool === "golem_setup" && step.status === "ok" && !phone && <SetupCard topic={args.topic} />}
      {!!step.subs?.length && <SubagentLinks sessions={step.subs} />}
      {open && (
        <div className="unfold mt-1.5 mb-1 space-y-1.5">
          <div className="max-h-72 overflow-auto rounded-lg bg-rock-950 font-mono text-[12px] text-chalk-dim">
            {changes ? <Diff args={args} /> : <pre className="p-2.5 whitespace-pre-wrap">{typeof args.command === "string" ? args.command : JSON.stringify(step.args, null, 2)}</pre>}
          </div>
          {step.preview && (
            <pre className="max-h-64 overflow-auto rounded-lg border border-rock-700 p-2.5 font-mono text-[12px] whitespace-pre-wrap">
              {step.preview}
            </pre>
          )}
        </div>
      )}
    </div>
  );
}

function Reasoning({ text, live }: { text: string; live: boolean }) {
  const [open, setOpen] = useState(false);
  return (
    <div className="relative py-1">
      <span className={`node bg-rock-700 ${live ? "running" : ""}`} />
      <button onClick={() => setOpen(!open)} aria-expanded={open} className="text-[13px] text-rock-400 hover:text-chalk-dim">
        {live ? tr("Přemýšlí…") : tr("Přemýšlení")}
        <Icon name="chevron" size={13} className={`ml-1 inline transition-transform ${open ? "rotate-90" : ""}`} />
      </button>
      {open && <div className="unfold mt-1 max-w-[76ch] text-[13px] whitespace-pre-wrap text-chalk-dim">{text}</div>}
    </div>
  );
}

function CopyText({ text }: { text: string }) {
  const [done, setDone] = useState(false);
  const copy = () =>
    navigator.clipboard.writeText(text).then(() => {
      setDone(true);
      setTimeout(() => setDone(false), 1500);
    });
  return (
    <button type="button" onClick={copy} title={done ? tr("Zkopírováno") : tr("Kopírovat odpověď")} aria-label={done ? tr("Zkopírováno") : tr("Kopírovat odpověď")} className="rounded p-1 text-rock-400 hover:bg-rock-800 hover:text-chalk">
      <Icon name={done ? "check" : "copy"} size={16} />
    </button>
  );
}

const action = "rounded p-1 text-rock-400 hover:bg-rock-800 hover:text-chalk disabled:opacity-40";

/** Úprava odeslané zprávy: pošle se v nové větvi, původní chat zůstane. */
function EditMessage({ item, onClose }: { item: Extract<Item, { kind: "user" }>; onClose: () => void }) {
  const [text, setText] = useState(item.text);
  const [files, setFiles] = useState(false);
  const branch = useGolem((s) => s.branch);
  const busy = useGolem((s) => s.branching);
  const ref = useRef<HTMLTextAreaElement>(null);
  useEffect(() => {
    const el = ref.current;
    el?.focus();
    el?.setSelectionRange(el.value.length, el.value.length);
  }, []);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = Math.min(el.scrollHeight, 320) + "px";
  }, [text]);
  const submit = () => {
    if (item.at !== undefined && (text.trim() || item.images?.length) && !busy) branch(item.at, { text: text.trim(), images: item.images }, files);
  };
  return (
    <div className="unfold ml-auto w-full max-w-[70ch] rounded-2xl rounded-br-md bg-rock-800 px-4 py-3">
      {!!item.images?.length && (
        <div className="mb-2">
          <ChatImages images={item.images} size={64} />
        </div>
      )}
      <textarea
        ref={ref}
        value={text}
        aria-label={tr("Upravit zprávu")}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if (e.nativeEvent.isComposing) return;
          if (e.key === "Escape") onClose();
          else if (e.key === "Enter" && !e.shiftKey) {
            e.preventDefault();
            submit();
          }
        }}
        className="block w-full resize-none bg-transparent outline-none"
      />
      <div className="mt-2.5 flex flex-wrap items-center gap-x-3 gap-y-2 text-[13px]">
        <label className="mr-auto flex items-center gap-2 text-chalk-dim">
          <input type="checkbox" checked={files} onChange={(e) => setFiles(e.target.checked)} className="accent-glow" />
          {tr("Vrátit i soubory do stavu před touto zprávou")}
        </label>
        <button type="button" onClick={onClose} className="rounded-lg px-2.5 py-1 text-chalk-dim hover:bg-rock-700 hover:text-chalk">
          {tr("Zrušit")}
        </button>
        <button type="button" onClick={submit} disabled={busy || (!text.trim() && !item.images?.length)} className="rounded-lg bg-glow px-3 py-1 font-medium text-rock-950 disabled:opacity-40">
          {tr("Odeslat")}
        </button>
      </div>
    </div>
  );
}

function UserMessage({ item }: { item: Extract<Item, { kind: "user" }> }) {
  const [edit, setEdit] = useState(false);
  const branch = useGolem((s) => s.branch);
  const blocked = useGolem((s) => s.branching || s.starting !== null || (s.running !== null && s.running === s.session?.id));
  if (edit) return <EditMessage item={item} onClose={() => setEdit(false)} />;
  const at = item.at;
  return (
    <div className="row flex flex-col items-end">
      <div className={`max-w-[70ch] w-fit rounded-2xl rounded-br-md bg-rock-800 px-4 py-2.5 ${item.pending ? "opacity-70" : ""}`}>
        {!!item.images?.length && (
          <div className={item.text ? "mb-2 pt-1" : "py-1"}>
            <ChatImages images={item.images} />
          </div>
        )}
        {item.text && <div className="whitespace-pre-wrap">{item.text}</div>}
      </div>
      {at !== undefined && !item.text.startsWith("✓") && (
        <div className="row-actions mt-0.5 flex h-6 items-center gap-0.5 transition-opacity">
          <button type="button" disabled={blocked} onClick={() => branch(at, { text: item.text, images: item.images })} title={tr("Zkusit znovu v nové větvi")} aria-label={tr("Zkusit znovu")} className={action}>
            <Icon name="redo" size={16} />
          </button>
          <button type="button" disabled={blocked} onClick={() => setEdit(true)} title={tr("Upravit a poslat v nové větvi")} aria-label={tr("Upravit zprávu")} className={action}>
            <Icon name="pencil" size={16} />
          </button>
        </div>
      )}
    </div>
  );
}

function BranchHere({ at }: { at: number }) {
  const branch = useGolem((s) => s.branch);
  const blocked = useGolem((s) => s.branching || s.starting !== null || (s.running !== null && s.running === s.session?.id));
  return (
    <button type="button" disabled={blocked} onClick={() => branch(at, null)} title={tr("Pokračovat odsud v nové větvi")} aria-label={tr("Pokračovat odsud v nové větvi")} className={action}>
      <Icon name="branch" size={16} />
    </button>
  );
}

export const ItemView = memo(
  function ItemView({ item, nextAt }: { item: Item; nextAt?: number }) {
    if (item.kind === "user") return <UserMessage item={item} />;
    const last = item.steps.length - 1;
    const answer = item.live ? "" : item.steps.map((s) => (s.kind === "text" ? s.text : "")).join("\n\n").trim();
    return (
      <div className={`row trace ${item.live ? "live" : ""}`}>
        {item.steps.map((s, i) =>
          s.kind === "reasoning" ? (
            <Reasoning key={i} text={s.text} live={item.live && i === last} />
          ) : s.kind === "tool" ? (
            <ToolStep key={s.id} step={s} />
          ) : (
            <div key={i} className="relative py-1.5">
              <span className="node bg-glow" />
              <Markdown text={s.text} />
            </div>
          ),
        )}
        {item.live && item.steps.length === 0 && (
          <div className="relative py-1 text-[13px] text-rock-400">
            <span className="node running bg-glow" />
            {tr("Golem se probouzí…")}
          </div>
        )}
        {answer && (
          <div className="row-actions -mt-0.5 flex h-6 items-center gap-0.5 transition-opacity">
            {!phone && <ReadAloud text={answer} />}
            <CopyText text={answer} />
            {nextAt !== undefined && <BranchHere at={nextAt} />}
          </div>
        )}
      </div>
    );
  },
  (a, b) => a.item === b.item && a.nextAt === b.nextAt,
);
