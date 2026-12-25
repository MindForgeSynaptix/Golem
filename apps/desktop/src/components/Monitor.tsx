import { useState } from "react";
import { panel } from "../panels";
import { useGolem, wsSend, type MonitorPoint, type MonitorSnapshot } from "../store";
import { LOCALE, td, tr } from "../i18n";
import { FolderPicker } from "./FolderPicker";

const nf = (v: number, digits = 0) => v.toLocaleString(LOCALE, { maximumFractionDigits: digits, minimumFractionDigits: digits });
const time = (t: number) => new Date(t).toLocaleTimeString(LOCALE);
const dash = "–";

/** Stav hodnoty proti limitu: barva výplně + slovo (barva nikdy sama). */
function level(pct: number, warn: number, crit: number): { fill: string; word: string | null } {
  if (pct >= crit) return { fill: "bg-cinnabar", word: tr("kritické") };
  if (pct >= warn) return { fill: "bg-brass", word: tr("vysoké") };
  return { fill: "bg-glow", word: null };
}

function Meter({ label, pct, text, warn = 85, crit = 95 }: { label: string; pct: number | null; text: string; warn?: number; crit?: number }) {
  const l = pct == null ? null : level(pct, warn, crit);
  return (
    <div className="grid grid-cols-[7.5rem_1fr_auto] items-center gap-3 py-1">
      <span className="text-chalk-dim">{label}</span>
      <span className="h-2 overflow-hidden rounded-full bg-rock-700" role="meter" aria-label={label} aria-valuemin={0} aria-valuemax={100} aria-valuenow={pct ?? undefined}>
        {pct != null && <span className={`block h-full rounded-full ${l!.fill}`} style={{ width: `${Math.min(100, pct)}%` }} />}
      </span>
      <span className="text-right tabular-nums">
        {text}
        {l?.word && <span className={`ml-2 ${l.fill === "bg-cinnabar" ? "text-cinnabar" : "text-brass"}`}>▲ {l.word}</span>}
      </span>
    </div>
  );
}

/** Průběh jedné veličiny (jedna řada, pevná osa, poslední bod zvýrazněný, hodnota při najetí). */
function Spark({ points, pick, min, max, unit, label }: { points: MonitorPoint[]; pick: (p: MonitorPoint) => number | null; min: number; max: number; unit: string; label: string }) {
  const [hover, setHover] = useState<number | null>(null);
  const W = 240;
  const H = 40;
  const data = points.map((p) => ({ t: p.t, v: pick(p) })).filter((d): d is { t: number; v: number } => d.v != null);
  if (data.length < 2) return <div className="h-10 text-[12.5px] text-rock-500">{tr("sbírám data…")}</div>;
  const x = (i: number) => (i / (data.length - 1)) * W;
  const y = (v: number) => H - 3 - ((Math.min(max, Math.max(min, v)) - min) / (max - min)) * (H - 6);
  const d = data.map((p, i) => `${i ? "L" : "M"}${x(i).toFixed(1)},${y(p.v).toFixed(1)}`).join("");
  const last = data[data.length - 1];
  const lo = Math.min(...data.map((p) => p.v));
  const hi = Math.max(...data.map((p) => p.v));
  const h = hover == null ? null : data[hover];
  return (
    <div className="relative">
      <svg
        viewBox={`0 0 ${W} ${H}`}
        preserveAspectRatio="none"
        className="block h-10 w-full overflow-visible outline-none focus-visible:ring-1 focus-visible:ring-glow"
        tabIndex={0}
        role="img"
        aria-label={tr("{0}: posledních {1} vzorků, {2}–{3} {4}, teď {5} {6}", label, data.length, nf(lo), nf(hi), unit, nf(last.v), unit)}
        onMouseMove={(e) => {
          const r = e.currentTarget.getBoundingClientRect();
          setHover(Math.round(((e.clientX - r.left) / r.width) * (data.length - 1)));
        }}
        onMouseLeave={() => setHover(null)}
      >
        <line x1={0} x2={W} y1={H - 3} y2={H - 3} className="stroke-rock-700" strokeWidth={1} vectorEffect="non-scaling-stroke" />
        <path d={d} fill="none" className="stroke-rock-400" strokeWidth={2} strokeLinejoin="round" vectorEffect="non-scaling-stroke" />
        {h && <line x1={x(hover!)} x2={x(hover!)} y1={0} y2={H} className="stroke-chalk-dim" strokeWidth={1} vectorEffect="non-scaling-stroke" />}
      </svg>
      {/* body jako HTML, ať se při roztažení SVG nedeformují */}
      <span className="pointer-events-none absolute h-2 w-2 -translate-x-1 -translate-y-1 rounded-full bg-glow" style={{ left: "100%", top: y(last.v) }} />
      {h && (
        <span
          className="pointer-events-none absolute -top-7 z-10 -translate-x-1/2 rounded border border-rock-700 bg-rock-950 px-1.5 py-0.5 text-[12px] whitespace-nowrap text-chalk"
          style={{ left: `${(hover! / (data.length - 1)) * 100}%` }}
        >
          {time(h.t)} · {nf(h.v)} {unit}
        </span>
      )}
    </div>
  );
}

function Tile({ label, value, children }: { label: string; value: string; children?: React.ReactNode }) {
  return (
    <div className="min-w-0 rounded-lg border border-rock-700 bg-rock-850 p-3">
      <div className="text-[13px] text-chalk-dim">{label}</div>
      <div className="mt-0.5 font-display text-2xl font-semibold tabular-nums">{value}</div>
      <div className="mt-2">{children}</div>
    </div>
  );
}

function Section({ title, children, aside }: { title: string; children: React.ReactNode; aside?: React.ReactNode }) {
  return (
    <section className="mt-7">
      <div className="mb-2 flex items-baseline gap-3">
        <h2 className="font-display text-[15px] font-semibold">{title}</h2>
        {aside && <span className="text-[13px] text-rock-400">{aside}</span>}
      </div>
      {children}
    </section>
  );
}

// eslint-disable-next-line @typescript-eslint/no-explicit-any
type Stats = any;
const int = (k: string) => (a: Stats) => (a?.[k] != null ? nf(a[k]) : dash);
const stat = (k: string, p: string, digits = 0) => (a: Stats) => (a?.[k]?.[p] != null ? nf(a[k][p], digits) : dash);

const agentRows: [string, (a: Stats) => string][] = [
  [tr("Volání modelu"), int("model_calls")],
  [tr("Tokeny promptu"), int("prompt_tokens")],
  [tr("– z toho z cache"), int("cached_tokens")],
  [tr("Vygenerované tokeny"), int("completion_tokens")],
  [tr("Generování, medián (tok/s)"), stat("gen_tok_s", "p50", 1)],
  [tr("Prefill, medián (tok/s)"), stat("prefill_tok_s", "p50")],
  [tr("První token, medián (ms)"), stat("first_token_ms", "p50")],
  [tr("První token, p95 (ms)"), stat("first_token_ms", "p95")],
  [tr("Běhy agenta"), int("runs")],
  [tr("Běh, medián (s)"), stat("run_s", "p50", 1)],
  [tr("Volání nástrojů"), int("tool_calls")],
  [tr("– selhalo"), int("tool_failed")],
  [tr("– zamítnuto"), int("tool_denied")],
  [tr("Chyby modelu"), int("model_errors")],
  [tr("Opakování po chybě spojení"), int("model_retries")],
];

function Backups({ b, kv }: { b: NonNullable<MonitorSnapshot["backup"]>; kv?: MonitorSnapshot["kv_slots"] }) {
  const { backupBusy, backupNote, backupNow } = useGolem();
  const when = (t: string) => new Date(t).toLocaleString(LOCALE, { day: "numeric", month: "numeric", hour: "2-digit", minute: "2-digit" });
  const mb = (n: number) => `${nf(n / 1048576, 1)} MB`;
  const [picking, setPicking] = useState(false);
  const [moved, setMoved] = useState<{ ok: boolean; text: string } | null>(null);
  const move = (path?: string) =>
    panel<{ dir: string; left: number; old: string }>({ op: "backup_dir", path })
      .then((r) => {
        setMoved(r.left > 0 ? { ok: true, text: tr("Hotovo. Dřívější zálohy zůstaly v {0}", r.old) } : null);
        useGolem.setState({ backupNote: null });
        wsSend({ type: "monitor" });
      })
      .catch((e: Error) => setMoved({ ok: false, text: td(e.message) }));
  const stale = b.last ? Date.now() - Date.parse(b.last.created_at) > 3 * 24 * 3600 * 1000 : true;
  return (
    <Section title={tr("Zálohy")}>
      <div className="flex flex-wrap items-center gap-x-6 gap-y-2 rounded-lg border border-rock-700 bg-rock-850 px-4 py-3 text-[14px]">
        <span>
          {b.last ? (
            <>
              {tr("Poslední")} <b className="font-medium">{when(b.last.created_at)}</b> · {b.last.files} {tr("souborů,")} {mb(b.last.bytes)}
              {!b.last.chain_ok && <span className="ml-2 text-cinnabar">{tr("▲ porušený řetěz eventů")}</span>}
            </>
          ) : (
            tr("Zatím žádná záloha")
          )}
          {stale && b.last && <span className="ml-2 text-brass">{tr("▲ starší než 3 dny")}</span>}
        </span>
        <span className="text-chalk-dim">
          {b.count} {b.count === 1 ? tr("záloha") : b.count >= 2 && b.count <= 4 ? tr("zálohy") : tr("záloh")}
          {b.enabled ? (b.next ? tr(" · další {0}", when(b.next)) : "") : tr(" · automatické vypnuté")}
        </span>
        <button
          onClick={backupNow}
          disabled={backupBusy}
          className="ml-auto rounded-lg border border-glow-dim px-3 py-1.5 text-glow hover:bg-rock-800 disabled:cursor-wait disabled:opacity-60"
        >
          {backupBusy ? tr("Zálohuji…") : tr("Zálohovat teď")}
        </button>
      </div>
      <div className="mt-2 flex flex-wrap items-center gap-x-3 gap-y-1 text-[13.5px]">
        <span className="min-w-0 break-all text-chalk-dim">
          {tr("Ukládají se do")} <span className="font-mono text-[13px] text-chalk">{b.dir}</span>
        </span>
        <button type="button" onClick={() => setPicking(true)} disabled={backupBusy} className="rounded-lg border border-rock-600 px-3 py-1 hover:bg-rock-800 disabled:opacity-45">
          {tr("Vybrat jiné místo")}
        </button>
        {b.own_dir && (
          <button type="button" onClick={() => void move()} disabled={backupBusy} className="rounded-lg px-2 py-1 text-chalk-dim hover:bg-rock-800 disabled:opacity-45">
            {tr("Vrátit do složky Golema")}
          </button>
        )}
      </div>
      {!b.reachable && <p className="mt-1 text-[13.5px] text-brass">{tr("Tahle složka teď není dostupná. Připoj disk, nebo vyber jiné místo. Do té doby se nezálohuje.")}</p>}
      {moved && <p className={`mt-1 text-[13.5px] break-all ${moved.ok ? "text-chalk-dim" : "text-cinnabar"}`}>{moved.text}</p>}
      {picking && (
        <FolderPicker
          onClose={() => setPicking(false)}
          choice={{
            title: tr("Kam ukládat zálohy"),
            hint: tr("Vyber disk nebo složku, třeba na externím disku. Golem si v ní založí vlastní složku Golem zálohy."),
            action: tr("Ukládat do"),
            onChoose: (path) => void move(path),
          }}
        />
      )}
      {backupNote && <p className={`mt-2 text-[13.5px] ${backupNote.ok ? "text-chalk-dim" : "text-cinnabar"}`}>{backupNote.text}</p>}
      <p className="mt-1 text-[12.5px] text-rock-400">{tr("Obnova jen z příkazové řádky se zastaveným démonem: golem backup restore latest")}</p>
      {kv && (
        <p className="mt-3 text-[13.5px] text-chalk-dim">
          {tr("KV sloty relací (nezálohují se):")} {kv.count} {tr("souborů,")} {nf(kv.bytes / 1073741824, 1)} {tr("GB z limitu")}{" "}
          {nf(kv.limit_bytes / 1073741824, 0)} {tr("GB")}
          {kv.bytes > kv.limit_bytes && (
            <span className="ml-2 text-brass">▲ {kv.gc ? tr("démon je brzy uklidí") : tr("úklid je vypnutý – golem kv gc")}</span>
          )}
        </p>
      )}
    </Section>
  );
}

function duration(s: number) {
  if (s < 60) return `${s} s`;
  if (s < 3600) return `${Math.floor(s / 60)} min`;
  return `${Math.floor(s / 3600)} h ${Math.floor((s % 3600) / 60)} min`;
}

function Body({ m, hist }: { m: MonitorSnapshot; hist: MonitorPoint[] }) {
  const g = m.gpus[0];
  const vramPct = g && g.vram_total_mib ? (g.vram_used_mib / g.vram_total_mib) * 100 : null;
  const ramPct = m.system.ram_total_mib ? (m.system.ram_used_mib / m.system.ram_total_mib) * 100 : null;
  const lm = m.llm.metrics;
  const tools: Stats[] = [...(m.agent["24h"]?.tools ?? [])].sort((a, b) => b.calls + b.denied - (a.calls + a.denied));
  const temp = g?.temp_c ?? null;
  const tempWord = temp == null ? null : temp >= 90 ? tr("kritická") : temp >= 83 ? tr("vysoká") : null;
  return (
    <>
      <Section title={tr("Grafická karta")} aside={g ? `${g.name}${g.power_w != null ? ` · ${nf(g.power_w)} W` : ""}` : "nvidia-smi nenalezen"}>
        {g && (
          <div className="grid grid-cols-1 gap-3 min-[900px]:grid-cols-3">
            <Tile label={tr("VRAM")} value={`${nf(g.vram_used_mib / 1024, 1)} / ${nf(g.vram_total_mib / 1024, 1)} GB`}>
              <Spark points={hist} pick={(p) => p.vram} min={0} max={100} unit="%" label={tr("Obsazení VRAM")} />
            </Tile>
            <Tile label={tr("Využití GPU")} value={g.util_pct != null ? `${nf(g.util_pct)} %` : dash}>
              <Spark points={hist} pick={(p) => p.gpu} min={0} max={100} unit="%" label={tr("Využití GPU")} />
            </Tile>
            <Tile label={tr("Teplota GPU")} value={temp != null ? `${nf(temp)} °C` : dash}>
              {tempWord && <div className={`-mt-1 mb-1 text-[13px] ${temp! >= 90 ? "text-cinnabar" : "text-brass"}`}>▲ {tempWord}</div>}
              <Spark points={hist} pick={(p) => p.temp} min={30} max={100} unit="°C" label={tr("Teplota GPU")} />
            </Tile>
          </div>
        )}
        {m.gpu_lease && (m.gpu_lease.lease || m.gpu_lease.restoring) && (
          <p className="mt-2 text-[13px] text-brass">{leaseText(m.gpu_lease)}</p>
        )}
        {m.gpu_processes.length > 0 && (
          <p className="mt-2 text-[13px] text-chalk-dim">{tr("Na GPU:")} {m.gpu_processes.map((p) => `${p.name} (${p.pid})`).join(", ")}</p>
        )}
      </Section>

      <Section title={tr("Počítač")}>
        <div className="grid grid-cols-1 gap-3 min-[900px]:grid-cols-2">
          <Tile label={tr("Paměť RAM")} value={`${nf(m.system.ram_used_mib / 1024, 1)} / ${nf(m.system.ram_total_mib / 1024, 1)} GB`}>
            <Spark points={hist} pick={(p) => p.ram} min={0} max={100} unit="%" label={tr("Obsazení RAM")} />
          </Tile>
          <Tile label={tr("Procesor")} value={m.system.cpu_pct != null ? `${nf(m.system.cpu_pct)} %` : dash}>
            <Spark points={hist} pick={(p) => p.cpu} min={0} max={100} unit="%" label={tr("Vytížení CPU")} />
          </Tile>
        </div>
      </Section>

      <Section title={tr("Model")} aside={m.llm.up ? m.llm.url : tr("{0} neodpovídá", m.llm.url)}>
        {m.llm.up ? (
          <div className="rounded-lg border border-rock-700 bg-rock-850 px-4 py-2">
            <Meter label={tr("VRAM")} pct={vramPct} text={vramPct != null ? `${nf(vramPct)} %` : dash} warn={92} crit={98} />
            <Meter label={tr("RAM")} pct={ramPct} text={ramPct != null ? `${nf(ramPct)} %` : dash} warn={88} crit={95} />
            {lm.kv_cache_usage_ratio != null && <Meter label={tr("KV cache")} pct={lm.kv_cache_usage_ratio * 100} text={`${nf(lm.kv_cache_usage_ratio * 100)} %`} />}
            <div className="mt-1 flex flex-wrap gap-x-6 gap-y-1 border-t border-rock-700 pt-2 text-[13.5px] text-chalk-dim">
              <span>
                {tr("Generování")} <b className="font-medium text-chalk tabular-nums">{m.llm.gen_tok_s != null ? tr("{0} tok/s", nf(m.llm.gen_tok_s, 1)) : dash}</b>
              </span>
              <span>
                {tr("Prefill")} <b className="font-medium text-chalk tabular-nums">{m.llm.prefill_tok_s != null ? tr("{0} tok/s", nf(m.llm.prefill_tok_s)) : dash}</b>
              </span>
              <span>
                {tr("Zpracovává")} <b className="font-medium text-chalk tabular-nums">{lm.requests_processing ?? dash}</b>{tr(", čeká")}{" "}
                <b className="font-medium text-chalk tabular-nums">{lm.requests_deferred ?? dash}</b>
              </span>
            </div>
            <p className="mt-1 pb-1 text-[12.5px] text-rock-400">{tr("Rychlosti jsou průměr od startu modelu. Rychlost jednotlivých běhů ukazuje tabulka Agent.")}</p>
          </div>
        ) : (
          <p className="text-chalk-dim">{m.gpu_lease?.evicted.includes("llama-main") ? tr("Model je odložený, grafiku má jiná úloha. Zprávy na něj počkají.") : tr("Model neběží. Démon ho spustí sám.")}</p>
        )}
      </Section>

      <Section title={tr("Agent")}>
        <table className="w-full max-w-[640px] text-[14px] tabular-nums">
          <thead>
            <tr className="text-[13px] text-chalk-dim">
              <th className="py-1 text-left font-normal">{tr("Za poslední")}</th>
              <th className="py-1 text-right font-normal">{tr("hodinu")}</th>
              <th className="py-1 text-right font-normal">{tr("den")}</th>
            </tr>
          </thead>
          <tbody>
            {agentRows.map(([label, get]) => (
              <tr key={label} className="border-t border-rock-800">
                <td className={`py-1 ${label.startsWith("–") ? "pl-4 text-chalk-dim" : ""}`}>{label.replace(/^– /, "")}</td>
                <td className="py-1 text-right">{get(m.agent["1h"])}</td>
                <td className="py-1 text-right">{get(m.agent["24h"])}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </Section>

      {tools.length > 0 && (
        <Section title={tr("Nástroje")} aside={tr("za poslední den")}>
          <table className="w-full max-w-[640px] text-[14px] tabular-nums">
            <thead>
              <tr className="text-[13px] text-chalk-dim">
                <th className="py-1 text-left font-normal">{tr("Nástroj")}</th>
                <th className="py-1 text-right font-normal">{tr("Volání")}</th>
                <th className="py-1 text-right font-normal">{tr("Selhalo")}</th>
                <th className="py-1 text-right font-normal">{tr("Zamítnuto")}</th>
                <th className="py-1 text-right font-normal">{tr("p95 (ms)")}</th>
              </tr>
            </thead>
            <tbody>
              {tools.map((t) => (
                <tr key={t.tool} className="border-t border-rock-800">
                  <td className="py-1 font-mono text-[13px]">{t.tool}</td>
                  <td className="py-1 text-right">{nf(t.calls)}</td>
                  <td className={`py-1 text-right ${t.failed ? "text-chalk" : "text-rock-500"}`}>{nf(t.failed)}</td>
                  <td className={`py-1 text-right ${t.denied ? "text-chalk" : "text-rock-500"}`}>{nf(t.denied)}</td>
                  <td className="py-1 text-right">{t.p95_ms != null ? nf(t.p95_ms) : dash}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </Section>
      )}

      {m.backup && <Backups b={m.backup} kv={m.kv_slots} />}

      {m.daemon && (
        <p className="mt-7 text-[13px] text-rock-400">
          {tr("Démon běží")} {duration(m.daemon.uptime_s)} {tr("· připojená okna")} {m.daemon.clients}
          {m.daemon.pending_approvals > 0 && tr(" · čeká na schválení {0}", m.daemon.pending_approvals)}
        </p>
      )}
    </>
  );
}

const LEASE: Record<string, string> = {
  diffusion: tr("generování obrázku"),
  music: tr("generování hudby"),
  sfx: tr("generování zvuku"),
  stt_gpu: tr("přepis řeči"),
  embed: tr("zpracování dokumentů"),
  train_local: tr("trénink"),
};

/** Kdo má grafiku půjčenou, jednou větou. */
function leaseText(g: NonNullable<MonitorSnapshot["gpu_lease"]>): string {
  if (!g.lease) return tr("Grafika je volná, modely se vracejí.");
  const what = LEASE[g.lease.kind] ?? g.lease.kind;
  const head = g.lease.ready ? tr("Grafiku má {0} ({1}) už {2} s.", what, g.lease.owner, g.lease.held_s) : tr("Uvolňuje se místo pro {0} ({1}).", what, g.lease.owner);
  return g.queue.length > 0 ? tr("{0} Ve frontě: {1}.", head, g.queue.length) : head;
}

export function Monitor() {
  const { monitor, monitorHistory } = useGolem();
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="min-h-0 flex-1 overflow-y-auto px-4 pt-6 pb-10 min-[760px]:px-6">
        <div className="mx-auto max-w-[1000px]">
          <h1 className="font-display text-2xl font-semibold">{tr("Monitoring")}</h1>
          <p className="mt-1 text-chalk-dim">{tr("Vytížení počítače a práce modelu.")}{monitor && tr(" Stav v {0}.", time(Date.parse(monitor.ts)))}</p>
          {monitor ? <Body m={monitor} hist={monitorHistory} /> : <p className="mt-6 text-chalk-dim">{tr("Načítám…")}</p>}
        </div>
      </div>
    </div>
  );
}
