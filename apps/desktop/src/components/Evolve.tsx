import { useState } from "react";
import { panel, usePanel, type EvolveData, type EvolveVariant } from "../panels";
import { Icon } from "./Icon";
import { JobCard } from "./JobCard";

const pct = (v: number) => `${Math.round(v * 100)} %`;
const pp = (v: number) => `${v >= 0 ? "+" : "\u2212"}${Math.abs(v).toLocaleString("cs-CZ", { maximumFractionDigits: 1 })}`;
const at = (iso: string) => new Date(iso).toLocaleString("cs-CZ", { day: "numeric", month: "numeric", hour: "2-digit", minute: "2-digit" });

const TARGET: Record<string, string> = {
  "prompts/system/golem.md": "Základní pokyny",
  "prompts/context/compaction.md": "Zkracování dlouhého chatu",
  "agent.guards.stall_nudges": "Pobídky při slibování",
  "agent.guards.verify_nudges": "Výzvy k ověření",
  "agent.guards.plan_min_items": "Délka plánu před kódem",
  "agent.guards.same_call_warn": "Varování při opakování",
  "agent.guards.same_error_warn": "Varování při stejné chybě",
  "context.tool_result_inline_max_tokens": "Délka výstupu nástroje",
  "context.compact_at_ratio": "Kdy se zkrátí kontext",
  "llm.profiles.think.temperature": "Náhodnost modelu",
};
const STATE: Record<EvolveVariant["state"], [string, string]> = {
  testing: ["měří se", "text-glow"],
  rejected: ["neprošla", "text-rock-400"],
  proposed: ["čeká na tebe", "text-brass"],
  canary: ["zkouší se v části chatů", "text-glow"],
  active: ["nasazená", "text-glow"],
  rolled_back: ["vrácená", "text-rock-400"],
};

function Outcome({ o }: { o: NonNullable<EvolveVariant["outcome"]> }) {
  const row = (label: string, v: number, fill: string) => (
    <>
      <span className="text-chalk-dim">{label}</span>
      <span className="h-2 overflow-hidden rounded-full bg-rock-700">
        <span className={`block h-full rounded-full ${fill}`} style={{ width: `${v * 100}%` }} />
      </span>
      <span className="text-right tabular-nums">{pct(v)}</span>
    </>
  );
  return (
    <div className="mt-2 max-w-[440px] text-[13px]">
      <div className="grid grid-cols-[auto_1fr_3rem] items-center gap-x-3 gap-y-1">
        {row("Se změnou", o.after, "bg-glow")}
        {row("Bez ní", o.before, "bg-rock-500")}
      </div>
      <p className="mt-1 text-rock-400">
        Splněné úlohy z {o.tasks}. Rozdíl {pp(o.delta_pp)} p. b., s jistotou 95 % mezi {pp(o.ci_pp[0])} a {pp(o.ci_pp[1])}. Spotřeba tokenů {pp((o.cost_ratio - 1) * 100)} %.
      </p>
    </div>
  );
}

function Diff({ text }: { text: string }) {
  return (
    <pre className="unfold mt-2 overflow-x-auto rounded-xl border border-rock-700 bg-rock-850 p-3 font-mono text-[12.5px] leading-relaxed whitespace-pre-wrap">
      {text.split("\n").map((l, i) => (
        <span key={i} className={`block ${l.startsWith("+") ? "text-glow" : l.startsWith("-") ? "text-cinnabar" : "text-rock-400"}`}>
          {l || " "}
        </span>
      ))}
    </pre>
  );
}

function Row({ v, onData }: { v: EvolveVariant; onData: (d: EvolveData) => void }) {
  const [open, setOpen] = useState(v.state === "proposed");
  const [sure, setSure] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [text, color] = STATE[v.state];
  const act = (a: "approve" | "canary" | "rollback" | "dismiss") => {
    setSure(false);
    panel<EvolveData>({ op: "evolve_act", id: v.id, act: a }).then(onData).catch((e: Error) => setError(e.message));
  };
  return (
    <li className="py-4">
      <h3 className="flex flex-wrap items-baseline gap-x-3">
        <span className="font-medium">{TARGET[v.target] ?? v.target}</span>
        <span className={`text-[13px] ${color}`}>{text}</span>
        <span className="text-[13px] text-rock-400">{at(v.created_at)}</span>
      </h3>
      <p className="text-[13.5px] text-chalk-dim">{v.hypothesis}</p>
      {v.outcome && <Outcome o={v.outcome} />}
      {v.reason && <p className="mt-1 text-[13px] text-rock-400">{v.reason.charAt(0).toUpperCase() + v.reason.slice(1)}.</p>}
      {v.state === "canary" && (
        <p className="mt-1 text-[13px] text-rock-400">
          Dobře skončilo {v.canary.with[0]} z {v.canary.with[1]} úloh s ní a {v.canary.without[0]} z {v.canary.without[1]} bez ní. Rozhodne se po 30 úlohách.
        </p>
      )}
      {v.state === "active" && v.diff.includes("=") && !v.target.startsWith("prompts/") && <p className="mt-1 text-[13px] text-rock-400">Nastavení se načte po restartu Golema.</p>}
      {error && <p className="mt-1 text-[13px] text-cinnabar">{error}</p>}
      <div className="mt-2 flex flex-wrap items-center gap-1 text-[13.5px] text-chalk-dim *:rounded-md *:px-2 *:py-0.5">
        {(v.state === "proposed" || v.state === "canary") && (
          <button type="button" onClick={() => act("approve")} className="mr-1 bg-glow font-medium text-rock-950 hover:brightness-110">
            Nasadit
          </button>
        )}
        {v.state === "proposed" && (
          <button type="button" onClick={() => act("canary")} title="Použije ji každý desátý nový chat a po 30 úlohách se rozhodne" className="hover:bg-rock-800 hover:text-chalk">
            Zkusit v části chatů
          </button>
        )}
        <button type="button" aria-expanded={open} onClick={() => setOpen(!open)} className={`hover:bg-rock-800 hover:text-chalk ${v.state === "proposed" || v.state === "canary" ? "" : "-ml-2"}`}>
          {open ? "Skrýt změnu" : "Co se mění"}
        </button>
        {v.state === "active" && (
          <button type="button" onClick={() => (sure ? act("rollback") : setSure(true))} onBlur={() => setSure(false)} className={`hover:bg-rock-800 ${sure ? "text-cinnabar" : "hover:text-cinnabar"}`}>
            {sure ? "Opravdu vrátit?" : "Vrátit"}
          </button>
        )}
        {(v.state === "proposed" || v.state === "canary") && (
          <button type="button" onClick={() => act("dismiss")} className="hover:bg-rock-800 hover:text-cinnabar">
            Odmítnout
          </button>
        )}
      </div>
      {open && (
        <>
          <Diff text={v.diff} />
          {v.risk && <p className="mt-2 text-[13px] text-rock-400">Riziko: {v.risk}</p>}
        </>
      )}
    </li>
  );
}

export function Evolve() {
  const { data, error, setData } = usePanel<EvolveData>({ op: "evolve" }, 5000);
  const [note, setNote] = useState<string | null>(null);
  const round = data?.round;
  const running = round?.state === "running";
  const send = (request: { op: string; [k: string]: unknown }) =>
    panel<EvolveData>(request)
      .then((d) => {
        setData(d);
        setNote(null);
      })
      .catch((e: Error) => setNote(e.message));
  const first = data?.variants.filter((v) => v.state === "proposed" || v.state === "canary") ?? [];
  const rest = data?.variants.filter((v) => !first.includes(v)) ?? [];
  const hour = data?.cron?.match(/^(\d+) (\d+) \* \* \*$/);
  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <div className="mx-auto max-w-[760px] px-4 pt-6 pb-12 min-[760px]:px-6">
        <div className="mb-5 flex items-end gap-4">
          <div className="min-w-0 flex-1">
            <h1 className="font-display text-2xl font-semibold">Zlepšování</h1>
            <p className="mt-1 text-chalk-dim">Golem zkouší malé změny vlastních pokynů a nastavení. Navrhne jen tu, se kterou prokazatelně splní víc úloh.</p>
          </div>
          {data && !running && (
            <button type="button" onClick={() => send({ op: "evolve_start" })} className="flex shrink-0 items-center gap-1.5 rounded-lg bg-glow px-3.5 py-1.5 font-medium text-rock-950 hover:brightness-110">
              <Icon name="play" size={16} /> Spustit kolo
            </button>
          )}
        </div>
        {(error || note) && <p className="mb-4 text-cinnabar">{error ?? note}</p>}
        {round && (
          <JobCard
            job={round}
            title={running ? `Kolo běží od ${at(round.started)}` : round.state === "failed" ? "Kolo se nepovedlo" : round.state === "stopped" ? "Kolo je přerušené, další naváže" : "Kolo skončilo"}
            onStop={() => send({ op: "evolve_stop" })}
          />
        )}
        {data && (
          <p className="text-[13.5px] text-rock-400">
            {data.nightly ? `Každou noc${hour ? ` od ${hour[2]}.${hour[1].padStart(2, "0")}` : ""}, když zrovna nepracuješ.` : "Noční kola jsou vypnutá ([evolve] enabled v config/golem.toml)."}{" "}
            {data.holdout ? "" : "Dokud nepřidáš skryté úlohy do eval/holdout, nasazuješ každou změnu sám."}
          </p>
        )}
        {data && !data.variants.length && <p className="mt-6 text-chalk-dim">Zatím žádný pokus. První kolo nejdřív změří, jak si Golem vede teď, a to trvá přes hodinu.</p>}
        {[
          ["Čekají na tebe", first],
          ["Dřívější pokusy", rest],
        ].map(([title, rows]) =>
          (rows as EvolveVariant[]).length ? (
            <section key={title as string} className="mt-7">
              <h2 className="text-[15px] font-medium text-chalk-dim">{title as string}</h2>
              <ul className="divide-y divide-rock-700">
                {(rows as EvolveVariant[]).map((v) => (
                  <Row key={v.id + v.state} v={v} onData={setData} />
                ))}
              </ul>
            </section>
          ) : null,
        )}
      </div>
    </div>
  );
}
