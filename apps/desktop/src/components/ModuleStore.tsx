import { useEffect, useState } from "react";
import atelier3d from "../assets/modules/atelier3d.webp";
import dabbidabb from "../assets/modules/dabbidabb.webp";
import transcripta from "../assets/modules/transcripta.webp";
import { panel, usePanel, type ModuleItem, type ModulesState } from "../panels";
import { useGolem } from "../store";
import { gb } from "../format";
import { Icon } from "./Icon";
import { td, tr } from "../i18n";

const quiet = "rounded-lg border border-rock-600 px-3 py-1 text-[13.5px] hover:bg-rock-800 disabled:opacity-45";
const plain = "rounded-lg px-2.5 py-1 text-[13.5px] text-chalk-dim hover:bg-rock-800 disabled:opacity-45";
const primary = "rounded-lg bg-glow px-3.5 py-1.5 font-medium text-rock-950 hover:brightness-110 disabled:opacity-45";

const LOGOS: Record<string, string> = { atelier3d, dabbidabb, transcripta };

type Progress = NonNullable<NonNullable<ModulesState["job"]>["progress"]>;

function Installing({ p, onStop }: { p: Progress; onStop: () => void }) {
  const pct = p.step === "check" ? 100 : p.total ? Math.min(100, (p.done / p.total) * 100) : 0;
  const text = p.step === "check" ? tr("Zkouší se, jestli všechno funguje") : p.step === "setup" ? td(p.file) : p.step === "unpack" ? tr("Rozbaluje se") : tr("Stahuje se");
  return (
    <section aria-live="polite" className="mt-4">
      <div className="flex items-center gap-3">
        <p className="min-w-0 flex-1 truncate">{text}</p>
        {p.step !== "check" && (
          <button type="button" onClick={onStop} className={quiet}>
            {tr("Zastavit")}
          </button>
        )}
      </div>
      <div role="progressbar" aria-label={text} aria-valuenow={Math.round(pct)} aria-valuemin={0} aria-valuemax={100} className="my-2 h-1.5 overflow-hidden rounded-full bg-rock-700">
        <div className={`h-full rounded-full bg-glow transition-[width] ${p.step === "check" ? "animate-pulse" : ""}`} style={{ width: `${pct}%` }} />
      </div>
      <p className="text-[13px] text-rock-400">{tr("Okno můžeš zavřít nebo psát dál, instalace pokračuje na pozadí.")}</p>
    </section>
  );
}

function Module({ m, data, act }: { m: ModuleItem; data: ModulesState; act: (request: { op: string; [k: string]: unknown }) => Promise<void> }) {
  const [chosen, setChosen] = useState<string[]>([]);
  const [sure, setSure] = useState(false);
  const [busy, setBusy] = useState(false);
  const agent = useGolem((s) => s.running !== null);
  const job = data.job?.id === m.id ? data.job.progress : null;
  const installing = job?.state === "running";
  const blocked = busy || agent || data.job?.progress?.state === "running";
  const ready = m.own || (m.installed !== null && m.enabled);
  const run = (request: { op: string; [k: string]: unknown }) => {
    setBusy(true);
    setSure(false);
    void act(request).finally(() => setBusy(false));
  };
  const extra = m.options.filter((o) => chosen.includes(o.id)).reduce((n, o) => n + o.bytes, 0);
  const install = (options: string[]) => run({ op: "module_install", id: m.id, options });
  const why = agent ? tr("Golem právě pracuje") : undefined;
  return (
    <article className="flex gap-5 py-6 max-[620px]:flex-col max-[620px]:gap-3">
      {LOGOS[m.id] ? (
        <img src={LOGOS[m.id]} alt="" width={84} height={84} className="h-[84px] w-[84px] shrink-0 object-contain" />
      ) : (
        <span className="flex h-[84px] w-[84px] shrink-0 items-center justify-center rounded-2xl bg-rock-800 text-glow">
          <Icon name="plug" size={34} />
        </span>
      )}
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-baseline gap-x-3">
          <h2 className="font-display text-xl font-semibold">{td(m.name)}</h2>
          {ready && !installing && <span className="text-[13.5px] text-moss">{m.own ? tr("Zapojená tebou") : tr("Připojeno")}</span>}
          {m.installed !== null && !m.enabled && !installing && <span className="text-[13.5px] text-brass">{tr("Vypnuto")}</span>}
        </div>
        <p className="mt-1 max-w-[60ch] text-chalk-dim">{td(m.about)}</p>

        {installing && <Installing p={job} onStop={() => void act({ op: "module_stop" })} />}
        {job?.state === "error" && (
          <div role="alert" className="mt-3 text-cinnabar">
            <p>{td(job.error?.split("\n")[0])}</p>
            {job.error?.includes("\n") && (
              <details className="mt-1 text-[13px] text-rock-400">
                <summary className="cursor-pointer hover:text-chalk">{tr("Podrobnosti")}</summary>
                <pre className="mt-1 max-h-60 overflow-auto font-mono text-[12px] whitespace-pre-wrap">{job.error.split("\n").slice(1).join("\n")}</pre>
              </details>
            )}
          </div>
        )}
        {job?.state === "canceled" && <p className="mt-3 text-chalk-dim">{tr("Instalace je zastavená. Příště naváže na to, co už se stáhlo.")}</p>}

        {ready && !installing && (
          <div className="mt-4">
            <p className="text-[13.5px] text-chalk-dim">{tr("Vyzkoušej v novém chatu:")}</p>
            <ul className="mt-1.5 flex flex-wrap gap-2">
              {m.examples.map((e) => (
                <li key={e}>
                  <button
                    type="button"
                    onClick={() => {
                      useGolem.getState().newSession();
                      useGolem.getState().setInsert(td(e));
                    }}
                    className={`${quiet} text-left`}
                  >
                    {`${td(e).trim().replace(/:$/, "")}…`}
                  </button>
                </li>
              ))}
            </ul>
          </div>
        )}

        {m.installed === null && !m.own && !installing && (
          <div className="mt-4">
            {m.options.map((o) => (
              <label key={o.id} className="mb-3 flex max-w-[60ch] items-start gap-2.5">
                <input
                  type="checkbox"
                  checked={chosen.includes(o.id)}
                  onChange={(e) => setChosen(e.target.checked ? [...chosen, o.id] : chosen.filter((x) => x !== o.id))}
                  className="mt-1 h-4 w-4 accent-glow"
                />
                <span>
                  {td(o.name)} <span className="text-[13px] text-rock-400">+ {gb(o.bytes)}</span>
                  <span className="block text-[13px] text-rock-400">{td(o.about)}</span>
                </span>
              </label>
            ))}
            <div className="flex flex-wrap items-center gap-3">
              <button type="button" disabled={blocked} title={why} onClick={() => install(chosen)} className={primary}>
                {tr("Nainstalovat")}
              </button>
              <span className="text-[13px] text-rock-400">{tr("Stáhne se {0}, na disku zabere {1}", gb(m.download + extra), gb(m.disk + extra))}</span>
            </div>
          </div>
        )}

        {m.installed !== null && !installing && (
          <div className="mt-4 flex flex-wrap items-center gap-2">
            {m.installed !== m.version && (
              <button type="button" disabled={blocked} title={why} onClick={() => install(m.chosen ?? [])} className={primary}>
                {tr("Aktualizovat na {0}", m.version)}
              </button>
            )}
            <button type="button" disabled={blocked} title={why} onClick={() => run({ op: "module_enable", id: m.id, enabled: !m.enabled })} className={quiet}>
              {m.enabled ? tr("Vypnout") : tr("Zapnout")}
            </button>
            {m.installed === m.version && (
              <button type="button" disabled={blocked} title={why ?? tr("Doplní chybějící soubory a znovu modul vyzkouší")} onClick={() => install(m.chosen ?? [])} className={plain}>
                {tr("Opravit instalaci")}
              </button>
            )}
            <button type="button" disabled={blocked} title={why} onBlur={() => setSure(false)} onClick={() => (sure ? run({ op: "module_remove", id: m.id }) : setSure(true))} className={`${plain} ${sure ? "text-cinnabar" : ""}`}>
              {sure ? tr("Opravdu odebrat?") : tr("Odebrat")}
            </button>
          </div>
        )}
        <p className="mt-3 text-[13px] text-rock-400">
          {tr("Verze {0}, licence {1}.", m.installed ?? m.version, td(m.license))}{" "}
          <a href={m.homepage} target="_blank" rel="noreferrer" className="hover:text-chalk hover:underline">
            {tr("O modulu")}
          </a>
          {m.output && <span className="block break-words">{tr("Výsledky ukládá do {0}, po odebrání tam zůstanou.", m.output)}</span>}
        </p>
      </div>
    </article>
  );
}

/** Nabídka modulů; stejná je na stránce Moduly i v chatu (`golem_setup`). */
export function ModuleList() {
  const [poll, setPoll] = useState(0);
  const { data, error, setData } = usePanel<ModulesState>({ op: "modules" }, poll);
  const [failed, setFailed] = useState<string | null>(null);
  const working = data?.job?.progress?.state === "running";
  useEffect(() => setPoll(working ? 1500 : 0), [working]);
  if (!data) return error ? <p className="text-cinnabar">{error}</p> : null;
  const act = (request: { op: string; [k: string]: unknown }) =>
    panel<ModulesState>(request)
      .then((d) => (setData(d), setFailed(null)))
      .catch((e: Error) => setFailed(e.message));
  return (
    <>
      {failed && (
        <p role="alert" className="mb-2 text-cinnabar">
          {failed}
        </p>
      )}
      <div className="divide-y divide-rock-700">
        {data.items.map((m) => (
          <Module key={m.id} m={m} data={data} act={act} />
        ))}
      </div>
    </>
  );
}

export function ModuleStore() {
  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <div className="mx-auto max-w-[760px] px-4 pt-6 pb-12 min-[760px]:px-6">
        <h1 className="font-display text-2xl font-semibold">{tr("Moduly")}</h1>
        <p className="mt-1 mb-2 max-w-[60ch] text-chalk-dim">{tr("Programy, které Golemovi přidají nové schopnosti. Golem je sám stáhne, nastaví a zapojí, stačí jedno tlačítko.")}</p>
        <ModuleList />
      </div>
    </div>
  );
}
