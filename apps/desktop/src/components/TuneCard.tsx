import { useEffect, useState } from "react";
import { panel, usePanel, type Tune } from "../panels";
import { useGolem } from "../store";
import { gb } from "../format";
import { LOCALE, td, tr } from "../i18n";

const quiet = "rounded-lg border border-rock-600 px-3 py-1 text-[13.5px] hover:bg-rock-800 disabled:opacity-45";
const primary = "rounded-lg bg-glow px-3.5 py-1.5 font-medium text-rock-950 hover:brightness-110 disabled:opacity-45";

const PRESET = "llm.main.preset";
const LABELS: Record<string, string> = {
  "llm.main.preset": tr("Hlavní model"),
  "llm.main.ctx_size": tr("Délka kontextu"),
  "llm.main.threads": tr("Vlákna procesoru při psaní"),
  "llm.main.threads_batch": tr("Vlákna procesoru při čtení"),
  "llm.main.moe_cache_mib": tr("Cache expertů"),
  "llm.main.mtp": tr("Předvídání slov"),
  "llm.main.load_mode": tr("Načítání modelu"),
  "llm.main.fit": tr("Rozdělení mezi kartu a RAM"),
  "llm.embed.device": tr("Kde běží model paměti"),
  "inference.backend": tr("Engine"),
  "supervisor.ctx_size": tr("Ruční délka kontextu"),
};
const WARNINGS: Record<string, string> = {
  no_nvidia: tr("Bez karty NVIDIA poběží lokální model jen na procesoru, velmi pomalu. Lepší bude připojit Claude nebo OpenAI."),
  low_vram: tr("Karta má málo paměti, většina modelu poběží v RAM a psaní bude pomalé."),
  low_ram: tr("S touhle RAM se bude model zčásti číst z disku. Zavři velké programy, nebo připoj Claude či OpenAI."),
  many_gpus: tr("Karet je víc: model mezi ně rozdělí llama.cpp, cache expertů se nezapne."),
};

function show(path: string, v: Tune["changes"][number]["from"]): string {
  if (typeof v === "boolean") return v ? tr("zapnuto") : tr("vypnuto");
  if (v === -1 || v === "auto" || (path === "supervisor.ctx_size" && v === 0)) return tr("automaticky");
  return typeof v === "number" ? v.toLocaleString(LOCALE) : String(v);
}

/** Nastavení podle počítače: sestava, co se změní, a jedno tlačítko. Stejné je v chatu; v Nastavení (`onChange`) má restart svůj pruh nahoře. */
export function TuneCard({ onChange }: { onChange?: () => void }) {
  const [poll, setPoll] = useState(0);
  const { data, error, setData } = usePanel<Tune>({ op: "tune" }, poll);
  const [busy, setBusy] = useState<string | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const [speed, setSpeed] = useState<number | null>(null);
  const [setupAfter, setSetupAfter] = useState(false);
  const running = useGolem((s) => s.running);
  const loading = data?.download?.state === "running";
  useEffect(() => setPoll(loading ? 2500 : 0), [loading]);

  const act = async (what: string, work: () => Promise<void>) => {
    setBusy(what);
    setFailed(null);
    await work().catch((e: Error) => setFailed(e.message));
    setBusy(null);
    onChange?.();
  };
  const apply = () =>
    act("apply", async () => {
      const next = await panel<Tune>({ op: "tune_apply" });
      setData(next);
    });
  const download = () =>
    act("download", async () => {
      await panel({ op: "models_install", ids: [data!.model!.id] });
      setSetupAfter(true);
      setData(await panel<Tune>({ op: "tune" }));
    });
  // model je dole: dokončit nastavení, o které si uživatel řekl
  useEffect(() => {
    if (setupAfter && data?.model?.installed && !loading) {
      setSetupAfter(false);
      void apply();
    }
  }, [setupAfter, data, loading]); // eslint-disable-line react-hooks/exhaustive-deps

  if (!data) return error ? <p className="text-cinnabar">{error}</p> : <p className="text-chalk-dim">{tr("Zjišťuju sestavu…")}</p>;
  const m = data.machine;
  const missing = data.model && !data.model.installed;
  const d = data.download;
  return (
    <div>
      <dl className="grid grid-cols-[max-content_1fr] gap-x-4 gap-y-1">
        <dt className="text-rock-400">{tr("Grafická karta")}</dt>
        <dd>{m.gpus.length ? m.gpus.map(([n, v]) => `${n}, ${Math.ceil(v / 1024)} GB`).join("; ") : tr("žádná od NVIDIE")}</dd>
        <dt className="text-rock-400">{tr("Procesor")}</dt>
        <dd>{tr("{0}, jader: {1}", m.cpu, m.cores)}</dd>
        <dt className="text-rock-400">{tr("Paměť RAM")}</dt>
        <dd>{m.ram_gb} GB</dd>
        {data.model && (
          <>
            <dt className="text-rock-400">{tr("Vhodný model")}</dt>
            <dd>{td(data.model.name)}</dd>
          </>
        )}
      </dl>
      {data.warnings.map((w) => (
        <p key={w} className="mt-2 max-w-[64ch] text-brass">
          {WARNINGS[w] ?? w}
        </p>
      ))}
      {data.changes.length > 0 ? (
        <ul className="mt-3 divide-y divide-rock-700 border-y border-rock-700">
          {data.changes.map((c) => (
            <li key={c.path} className="flex flex-wrap gap-x-4 py-1.5">
              <span className="min-w-[200px] flex-1">{LABELS[c.path] ?? c.path}</span>
              <span className="text-chalk-dim tabular-nums">
                {c.path === PRESET && data.current ? td(data.current) : show(c.path, c.from)} <span aria-hidden>→</span>
                <span className="sr-only">{tr("změní se na")}</span> <b className="font-medium text-chalk">{c.path === PRESET && data.model ? td(data.model.name) : show(c.path, c.to)}</b>
              </span>
            </li>
          ))}
        </ul>
      ) : (
        <p className="mt-3 text-moss">{data.restart ? tr("Nastaveno. Platí po restartu Golema.") : tr("Nastavení tomuhle počítači odpovídá.")}</p>
      )}
      {data.better && (
        <p className="mt-2 max-w-[64ch] text-[13px] text-rock-400">
          {tr("O něco rychlejší je {0}, stejně dobrý. Stáhneš ho v seznamu modelů ({1}).", td(data.better.name), gb(data.better.missing_bytes))}
        </p>
      )}
      {loading && d && (
        <p aria-live="polite" className="mt-3 text-chalk-dim">
          {tr("Stahuje se {0}: {1} %", td(d.item), d.total ? Math.floor((d.done / d.total) * 100) : 0)}
          {setupAfter && ` ${tr("Pak se Golem nastaví sám.")}`}
        </p>
      )}
      {(failed ?? (d?.state === "error" && d.error)) && (
        <p role="alert" className="mt-2 max-w-[64ch] text-cinnabar">
          {failed ?? td(d!.error)}
        </p>
      )}
      <div className="mt-3 flex flex-wrap items-center gap-2">
        {missing && !loading && (
          <button type="button" disabled={!!busy} onClick={download} className={primary}>
            {tr("Stáhnout model a nastavit ({0})", gb(data.model!.missing_bytes))}
          </button>
        )}
        {!missing && data.changes.length > 0 && (
          <button type="button" disabled={!!busy} onClick={apply} className={primary}>
            {tr("Nastavit")}
          </button>
        )}
        {data.restart && data.changes.length === 0 && !onChange && (
          <button type="button" disabled={!!busy || !!running} onClick={() => act("restart", async () => void (await panel({ op: "restart" })))} className={primary}>
            {busy === "restart" ? tr("Restartuje se…") : tr("Restartovat Golema")}
          </button>
        )}
        {!data.restart && (
          <button
            type="button"
            disabled={!!busy || !!running || loading}
            onClick={() => act("measure", async () => setSpeed((await panel<{ tok_s: number }>({ op: "tune_measure" })).tok_s))}
            className={quiet}
          >
            {busy === "measure" ? tr("Měří se…") : tr("Změřit rychlost")}
          </button>
        )}
        {data.applied && (
          <button type="button" disabled={!!busy} onClick={() => act("undo", async () => setData(await panel<Tune>({ op: "tune_undo" })))} className={quiet}>
            {tr("Vrátit původní nastavení")}
          </button>
        )}
        {speed !== null && <span aria-live="polite">{tr("Model píše {0} tokenů za sekundu.", speed.toLocaleString(LOCALE))}</span>}
      </div>
    </div>
  );
}
