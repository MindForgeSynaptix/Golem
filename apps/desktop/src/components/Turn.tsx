import { memo, useState } from "react";
import type { Item, Step } from "../items";
import { Markdown } from "./Markdown";

function argSummary(args: unknown): string {
  const a = (args ?? {}) as Record<string, unknown>;
  const v = a.command ?? a.path ?? a.pattern ?? a.query ?? a.url ?? a.description;
  if (typeof v === "string") return v;
  const s = JSON.stringify(a);
  return s === "{}" ? "" : s;
}

const nodeColor: Record<string, string> = {
  running: "bg-verdigris",
  ok: "bg-clay-400",
  failed: "bg-cinnabar",
  denied: "bg-brass",
};

function ToolStep({ step }: { step: Extract<Step, { kind: "tool" }> }) {
  const [open, setOpen] = useState(false);
  const summary = argSummary(step.args);
  const label =
    step.status === "denied" ? "zamítnuto" : step.status === "failed" ? "chyba" : step.status === "running" ? "běží" : step.ms != null ? `${step.ms} ms` : "";
  return (
    <div className="relative py-1">
      <span className={`node ${nodeColor[step.status]} ${step.status === "running" ? "running" : ""}`} />
      <button
        onClick={() => setOpen(!open)}
        aria-expanded={open}
        className="flex w-full items-baseline gap-2 text-left"
      >
        <span className="font-mono text-[13px] text-parchment">
          {step.agent && <span className="text-clay-400">{step.agent} · </span>}
          {step.tool}
        </span>
        <span className="min-w-0 flex-1 truncate font-mono text-[12.5px] text-parchment-dim">{summary}</span>
        <span className={`shrink-0 text-[12px] ${step.status === "failed" ? "text-cinnabar" : step.status === "denied" ? "text-brass" : "text-clay-400"}`}>
          {label}
        </span>
      </button>
      {open && (
        <div className="mt-1 space-y-1">
          <pre className="max-h-48 overflow-auto rounded bg-clay-950 p-2 font-mono text-[12px] whitespace-pre-wrap text-parchment-dim">
            {JSON.stringify(step.args, null, 2)}
          </pre>
          {step.preview && (
            <pre className="max-h-64 overflow-auto rounded border border-clay-700 p-2 font-mono text-[12px] whitespace-pre-wrap">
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
      <span className={`node bg-clay-700 ${live ? "running" : ""}`} />
      <button onClick={() => setOpen(!open)} aria-expanded={open} className="text-[13px] text-clay-400 hover:text-parchment-dim">
        {live ? "Přemýšlí…" : "Přemýšlení"} <span className="text-clay-500">({text.length} znaků)</span>
      </button>
      {open && <div className="mt-1 text-[13px] whitespace-pre-wrap text-parchment-dim">{text}</div>}
    </div>
  );
}

export const ItemView = memo(
  function ItemView({ item }: { item: Item }) {
    if (item.kind === "user") {
      return (
        <div className={`ml-auto max-w-[70ch] rounded-lg bg-clay-800 px-4 py-2.5 ${item.pending ? "opacity-70" : ""}`}>
          <div className="whitespace-pre-wrap">{item.text}</div>
        </div>
      );
    }
    const last = item.steps.length - 1;
    return (
      <div className={`trace ${item.live ? "live" : ""}`}>
        {item.steps.map((s, i) =>
          s.kind === "reasoning" ? (
            <Reasoning key={i} text={s.text} live={item.live && i === last} />
          ) : s.kind === "tool" ? (
            <ToolStep key={s.id} step={s} />
          ) : (
            <div key={i} className="relative py-1.5">
              <span className="node bg-verdigris" />
              <Markdown text={s.text} />
            </div>
          ),
        )}
        {item.live && item.steps.length === 0 && (
          <div className="relative py-1 text-[13px] text-clay-400">
            <span className="node running bg-verdigris" />
            Agent začíná…
          </div>
        )}
      </div>
    );
  },
  (a, b) => a.item === b.item,
);
