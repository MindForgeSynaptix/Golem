import { useState, type MouseEvent } from "react";
import { panel, usePanel, type TrainData, type TrainRun, type TrainScore } from "../panels";
import { Icon } from "./Icon";
import { JobCard } from "./JobCard";
import { LOCALE, td, tr } from "../i18n";

const num = (v: number, digits = 0) => v.toLocaleString(LOCALE, { maximumFractionDigits: digits });
const pp = (v: number) => `${v >= 0 ? "+" : "\u2212"}${num(Math.abs(v * 100))}`;
const at = (iso: string) => new Date(iso).toLocaleString(LOCALE, { day: "numeric", month: "numeric", hour: "2-digit", minute: "2-digit" });

const STATE: Record<TrainRun["state"], [string, string]> = {
  running: [tr("trénuje se"), "text-glow"],
  failed: [tr("nepovedl se"), "text-cinnabar"],
  stopped: [tr("zastavený"), "text-rock-400"],
  candidate: [tr("čeká na tebe"), "text-brass"],
  active: [tr("schválený"), "text-glow"],
  archived: [tr("vyřazený"), "text-rock-400"],
};

/** Křivka učení: trénovací loss čarou, odložená data body se spojnicí. */
function Curve({ curve }: { curve: TrainRun["curve"] }) {
  const [hover, setHover] = useState<number | null>(null);
  const { train, val } = curve;
  if (train.length < 2) return null;
  const [W, H, L, R, T, B] = [440, 130, 34, 8, 8, 20];
  const last = Math.max(train[train.length - 1][0], val[val.length - 1]?.[0] ?? 0);
  // první kroky bývají o řád výš a zbytek by splácly
  const all = [...train.slice(1), ...val].map((p) => p[1]);
  const top = Math.max(...all) * 1.05 || 1;
  const x = (s: number) => L + (s / last) * (W - L - R);
  const y = (v: number) => T + (1 - Math.min(v, top) / top) * (H - T - B);
  const line = (pts: [number, number][]) => pts.map((p, i) => `${i ? "L" : "M"}${x(p[0]).toFixed(1)} ${y(p[1]).toFixed(1)}`).join("");
  const near = (pts: [number, number][], s: number) => pts.reduce((a, b) => (Math.abs(b[0] - s) < Math.abs(a[0] - s) ? b : a));
  const move = (e: MouseEvent<SVGSVGElement>) => {
    const r = e.currentTarget.getBoundingClientRect();
    setHover(Math.max(0, Math.min(last, ((((e.clientX - r.left) / r.width) * W - L) / (W - L - R)) * last)));
  };
  const t = hover === null ? null : near(train, hover);
  const v = hover === null || !val.length ? null : near(val, hover);
  return (
    <figure className="mt-3 max-w-[440px] text-[12.5px] text-rock-400">
      <figcaption className="flex flex-wrap gap-x-4">
        <span className="flex items-center gap-1.5">
          <span aria-hidden className="h-0.5 w-3.5 rounded bg-rock-400" /> {tr("Chyba při tréninku")}{t ? ` ${num(t[1], 3)}` : ""}
        </span>
        {val.length > 0 && (
          <span className="flex items-center gap-1.5">
            <span aria-hidden className="h-2 w-2 rounded-full bg-glow" /> {tr("Na odložených příkladech")}{v ? ` ${num(v[1], 3)}` : ""}
          </span>
        )}
        {t && <span className="ml-auto tabular-nums">{tr("krok")} {t[0]}</span>}
      </figcaption>
      <svg viewBox={`0 0 ${W} ${H}`} onMouseMove={move} onMouseLeave={() => setHover(null)} className="mt-1 block h-auto w-full" role="img" aria-label={tr("Chyba klesla z {0} na {1}", num(train[0][1], 2), num(train[train.length - 1][1], 2))}>
        {[0, top / 2, top].map((g) => (
          <g key={g}>
            <line x1={L} x2={W - R} y1={y(g)} y2={y(g)} className="stroke-rock-700" />
            <text x={L - 6} y={y(g) + 4} textAnchor="end" className="fill-rock-400 text-[11px] tabular-nums">
              {num(g, top < 1 ? 2 : 1)}
            </text>
          </g>
        ))}
        <text x={W - R} y={H - 4} textAnchor="end" className="fill-rock-400 text-[11px]">
          {tr("krok")} {last}
        </text>
        <path d={line(train)} fill="none" strokeWidth={2} strokeLinejoin="round" className="stroke-rock-400" />
        {val.length > 0 && <path d={line(val)} fill="none" strokeWidth={2} strokeLinejoin="round" className="stroke-glow" />}
        {val.map((p) => (
          <circle key={p[0]} cx={x(p[0])} cy={y(p[1])} r={4} strokeWidth={2} className="fill-glow stroke-rock-900" />
        ))}
        {t && <line x1={x(t[0])} x2={x(t[0])} y1={T} y2={H - B} className="stroke-rock-500" />}
      </svg>
    </figure>
  );
}

function Scores({ m }: { m: NonNullable<TrainRun["measured"]> }) {
  const row = (label: string, s: TrainScore, fill: string) => (
    <>
      <span className="text-chalk-dim">{label}</span>
      <span className="h-2 overflow-hidden rounded-full bg-rock-700">
        <span className={`block h-full rounded-full ${fill}`} style={{ width: `${(s.correct / s.total) * 100}%` }} />
      </span>
      <span className="text-right tabular-nums">{Math.round((s.correct / s.total) * 100)} %</span>
      <span className="text-right text-rock-400 tabular-nums">{num(s.ms)} {tr("ms")}</span>
    </>
  );
  return (
    <div className="mt-2 max-w-[440px] text-[13px]">
      <div className="grid grid-cols-[auto_1fr_3rem_4.5rem] items-center gap-x-3 gap-y-1">
        {row(tr("Dotrénovaný"), m.tuned, "bg-glow")}
        {row(tr("Původní"), m.base, "bg-rock-500")}
        {m.main && row(tr("Hlavní model"), m.main, "bg-rock-500")}
      </div>
      <p className="mt-1 text-rock-400">
        {tr("Správně z")} {m.tuned.total} {tr("úloh a čas na jednu. Rozdíl")} {pp(m.delta)} {tr("p. b., s jistotou 95 % mezi")} {pp(m.ci[0])} {tr("a")} {pp(m.ci[1])}.
      </p>
    </div>
  );
}

type Send = (request: { op: string; [k: string]: unknown }) => void;

function Run({ r, busy, send }: { r: TrainRun; busy: boolean; send: Send }) {
  const [sure, setSure] = useState(false);
  const [text, color] = STATE[r.state];
  const helps = (r.measured?.ci[0] ?? 0) > 0;
  const facts = [r.vram_mib ? tr("{0} GB grafické paměti", num(r.vram_mib / 1024, 1)) : "", r.elapsed_s >= 30 ? `${num(Math.max(1, r.elapsed_s / 60))} min` : "", r.model_bytes ? tr("soubor {0} MB", num(r.model_bytes / 1e6)) : ""].filter(Boolean);
  const usable = r.state === "candidate" || r.state === "archived";
  return (
    <li className="py-4">
      <h3 className="flex flex-wrap items-baseline gap-x-3">
        <span className="font-medium">{tr("Model z")} {at(r.created_at)}</span>
        <span className={`text-[13px] ${color}`}>{text}</span>
      </h3>
      {r.measured ? <Scores m={r.measured} /> : r.state === "candidate" && <p className="text-[13.5px] text-chalk-dim">{tr("Zatím nezměřený.")}</p>}
      {r.error && <p className="mt-1 text-[13px] text-cinnabar">{r.error}</p>}
      <Curve curve={r.curve} />
      {facts.length > 0 && <p className="mt-1 text-[13px] text-rock-400">{tr("Trénink:")} {facts.join(", ")}.</p>}
      <div className="mt-2 flex flex-wrap items-center gap-1 text-[13.5px] text-chalk-dim *:rounded-md *:px-2 *:py-0.5">
        {usable && r.measured && (
          <button type="button" onClick={() => (helps || sure ? send({ op: "train_act", id: r.id, act: "approve" }) : setSure(true))} onBlur={() => setSure(false)} className={helps ? "mr-1 bg-glow font-medium text-rock-950 hover:brightness-110" : `-ml-2 hover:bg-rock-800 ${sure ? "text-cinnabar" : "hover:text-chalk"}`}>
            {sure ? tr("Přínos není doložený. Schválit?") : tr("Schválit")}
          </button>
        )}
        {(usable || r.state === "active") && !busy && (
          <button type="button" onClick={() => send({ op: "train_start", act: "eval", key: r.id })} className={`hover:bg-rock-800 hover:text-chalk ${usable && r.measured ? "" : "-ml-2"}`}>
            {r.measured ? tr("Změřit znovu") : tr("Změřit")}
          </button>
        )}
        {(r.state === "stopped" || r.state === "failed") && !busy && (
          <button type="button" onClick={() => send({ op: "train_start", act: "resume", key: r.id })} className="-ml-2 hover:bg-rock-800 hover:text-chalk">
            {tr("Pokračovat")}
          </button>
        )}
        {(r.state === "candidate" || r.state === "active") && (
          <button type="button" onClick={() => send({ op: "train_act", id: r.id, act: "archive" })} className="hover:bg-rock-800 hover:text-cinnabar">
            {tr("Vyřadit")}
          </button>
        )}
      </div>
    </li>
  );
}

export function Train() {
  const { data, error, setData } = usePanel<TrainData>({ op: "train" }, 3000);
  const [note, setNote] = useState<string | null>(null);
  const send: Send = (request) => {
    panel<TrainData>(request)
      .then((d) => {
        setData(d);
        setNote(null);
      })
      .catch((e: Error) => setNote(e.message));
  };
  const job = data?.job;
  const busy = job?.state === "running";
  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <div className="mx-auto max-w-[760px] px-4 pt-6 pb-12 min-[760px]:px-6">
        <h1 className="font-display text-2xl font-semibold">{tr("Trénink")}</h1>
        <p className="mt-1 mb-5 max-w-[62ch] text-chalk-dim">{tr("Malé modely dotrénované na jednu věc. Běží na procesoru vedle hlavního modelu a rozhodují za zlomek vteřiny. Hlavní model je na tuhle grafiku moc velký a zůstává, jaký je.")}</p>
        {(error || note) && <p className="mb-4 text-cinnabar">{error ?? note}</p>}
        {data?.ready && <p className="mb-4 rounded-xl border border-rock-700 bg-rock-850 px-4 py-3 text-[13.5px] text-chalk-dim">{tr("Trénovat zatím nejde:")} {td(data.ready)}</p>}
        {job && (
          <JobCard
            job={job}
            title={busy ? tr("{0}, běží od {1}", job.label, at(job.started)) : `${job.label}: ${job.state === "done" ? tr("hotovo") : job.state === "failed" ? tr("nepovedlo se") : tr("zastaveno")}`}
            onStop={() => send({ op: "train_stop" })}
          />
        )}
        {data?.specialists.map((s) =>
          s.error ? (
            <p key={s.name} className="text-cinnabar">
              {s.name}: {s.error}
            </p>
          ) : (
            <section key={s.name} className="mt-7">
              <div className="flex flex-wrap items-end gap-x-4 gap-y-2">
                <div className="min-w-0 flex-1 basis-72">
                  <h2 className="text-[17px] font-medium">{s.name}</h2>
                  <p className="text-[13.5px] text-chalk-dim">
                    {tr("Základ")} {s.base_model.split("/").pop()}{tr(". Rozlišuje")} {s.labels.length} {tr("druhů:")} {s.labels.join(", ")}.
                  </p>
                  <p className="text-[13px] text-rock-400">
                    {s.datasets[0] ? tr("Učí se z {0} příkladů, které napsal hlavní model.", num(s.datasets[0].train)) : tr("Příklady k učení zatím nejsou.")} {tr("Měří se na")} {s.test} {tr("ručně psaných, které při učení nevidí.")}
                  </p>
                </div>
                {!busy && (
                  <div className="flex gap-2 text-[14px]">
                    <button type="button" onClick={() => send({ op: "train_start", act: "data", key: s.name })} className={`rounded-lg px-3 py-1.5 ${s.datasets.length ? "text-chalk-dim hover:bg-rock-800 hover:text-chalk" : "bg-glow font-medium text-rock-950 hover:brightness-110"}`}>
                      {s.datasets.length ? tr("Nové příklady") : tr("Připravit příklady")}
                    </button>
                    {s.datasets.length > 0 && !data.ready && (
                      <button type="button" onClick={() => send({ op: "train_start", act: "run", key: s.name })} title={tr("Hlavní model na tu dobu uvolní grafiku")} className="flex items-center gap-1.5 rounded-lg bg-glow px-3.5 py-1.5 font-medium text-rock-950 hover:brightness-110">
                        <Icon name="play" size={16} /> {tr("Trénovat")}
                      </button>
                    )}
                  </div>
                )}
              </div>
              <ul className="mt-2 divide-y divide-rock-700">
                {s.runs.map((r) => (
                  <Run key={r.id + r.state} r={r} busy={busy} send={send} />
                ))}
              </ul>
            </section>
          ),
        )}
        {data && !data.specialists.length && <p className="mt-6 text-chalk-dim">{tr("Zatím žádný specialista. Popiš ho v config/trainer, vzor je router.toml.")}</p>}
      </div>
    </div>
  );
}
