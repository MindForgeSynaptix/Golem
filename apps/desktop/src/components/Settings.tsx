import { useEffect, useMemo, useState, type FormEvent, type ReactNode } from "react";
import { panel, usePanel, type ChatApp, type CloudState, type ModelItem, type ModelsState, type SettingField, type SettingsState, type UpdateState } from "../panels";
import { gb } from "../format";
import { useGolem } from "../store";
import { enConfig } from "../en-config";
import { FolderPicker } from "./FolderPicker";
import { ModelSearch } from "./ModelSearch";
import { ChatSetup } from "./ChatSetup";
import { PhoneApp } from "./PhoneApp";
import { TuneCard } from "./TuneCard";
import { LOCALE, lang, applyLanguage, td, tr } from "../i18n";

const input = "rounded-lg border border-rock-600 bg-rock-900 px-3 py-1.5 placeholder:text-rock-500 focus-visible:outline-2 focus-visible:outline-glow";
const quiet = "rounded-lg border border-rock-600 px-3 py-1 text-[13.5px] hover:bg-rock-800 disabled:opacity-45";
const primary = "rounded-lg bg-glow px-3.5 py-1.5 font-medium text-rock-950 hover:brightness-110 disabled:opacity-45";
const usd = (n: number) => `${(n || 0).toLocaleString(LOCALE, { minimumFractionDigits: 2, maximumFractionDigits: 2 })} USD`;

type Save = (path: string, value: unknown) => void;
type Row = { path: string; label: string; hint?: string; options?: { value: string; label: string }[]; unit?: string; min?: number; max?: number; folder?: boolean };

const MODE_OPTIONS = [
  { value: "ask", label: tr("Ptát se před změnami") },
  { value: "accept-edits", label: tr("Soubory měnit bez ptaní") },
  { value: "plan", label: tr("Jen navrhovat plán") },
];
const NEW_CHAT_MODES = [...MODE_OPTIONS, { value: "auto", label: tr("Automaticky") }];
const EFFORT = [
  { value: "low", label: tr("Krátce") },
  { value: "medium", label: tr("Běžně") },
  { value: "high", label: tr("Důkladně") },
  { value: "xhigh", label: tr("Hodně důkladně") },
  { value: "max", label: tr("Naplno") },
];

const APPROVAL = [
  { value: "always", label: tr("Vždy se ptát") },
  { value: "limit", label: tr("Do vyčerpání limitu") },
  { value: "percent", label: tr("Do % limitu") },
];

const FILLERS = [
  { value: "fun", label: tr("Ano, občas vtipné") },
  { value: "plain", label: tr("Ano, jen vážné") },
  { value: "off", label: tr("Vypnuté") },
];

/** Volby, které má smysl měnit běžně. Všechny ostatní jsou v Pokročilých. */
const GROUPS: { title: string; rows: Row[] }[] = [
  {
    title: tr("Práce agenta"),
    rows: [
      { path: "permissions.default_mode", label: tr("Oprávnění v novém chatu"), hint: tr("Kdy se Golem ptá na svolení. V chatu to kdykoli přepneš u pole zprávy."), options: NEW_CHAT_MODES },
      { path: "agent.guards.verify_on_stop", label: tr("Připomenout kontrolu výsledku"), hint: tr("Když agent skončí a změněný kód ještě nespustil") },
      { path: "agent.guards.plan_gate", label: tr("Nejdřív plán, potom kód") },
      { path: "agent.subagent_max_concurrent", label: tr("Kolik pomocných agentů smí běžet naráz"), min: 1, max: 3 },
      { path: "llm.block_foreign_script", label: tr("Nepsat cizím písmem"), hint: tr("Místní model občas vloží do věty čínské nebo ruské znaky. Když cizí písmo použiješ sám nebo o tom jazyku píšeš, smí ho použít taky. Anglická slova tím nezmizí.") },
    ],
  },
  {
    title: tr("Nástroje"),
    rows: [
      { path: "web.enabled", label: tr("Hledání a čtení na webu") },
      { path: "browser.enabled", label: tr("Prohlížeč"), hint: tr("Otevírání stránek, klikání a snímky") },
      { path: "browser.headless", label: tr("Prohlížeč pracuje skrytě"), hint: tr("Svou práci kontroluje na pozadí a vidíš ji v panelu Prohlížeč. Cizí stránka se na přání otevře v okně. Vypnuté = okno je vidět vždy.") },
      { path: "screen.enabled", label: tr("Ovládání oken Windows") },
      { path: "lsp.enabled", label: tr("Kontrola kódu při psaní"), hint: tr("Chyby hlásí jazykový server projektu") },
      { path: "mcp.enabled", label: tr("Připojené služby (MCP)") },
      { path: "hooks.enabled", label: tr("Vlastní skripty při událostech (hooks)") },
    ],
  },
  {
    title: tr("Paměť a dokumenty"),
    rows: [
      { path: "memory.enabled", label: tr("Paměť"), hint: tr("Golem si pamatuje věci z předchozích chatů") },
      { path: "memory.encode", label: tr("Ukládat nové vzpomínky") },
      { path: "kb.enabled", label: tr("Hledání v dokumentech") },
      { path: "llm.rerank.enabled", label: tr("Přesnější řazení nalezených dokumentů"), hint: tr("Zabere asi 0,3 GB grafické paměti") },
    ],
  },
  {
    title: tr("Obrázky, zvuk a video"),
    rows: [
      { path: "supervisor.vision", label: tr("Model vidí obrázky"), hint: tr("Vypnutí ušetří asi 1 GB grafické paměti") },
      { path: "media.image.enabled", label: tr("Kreslení obrázků") },
      {
        path: "media.image.default_model",
        label: tr("Čím kreslit"),
        options: [
          { value: "zimage", label: tr("Z-Image, přesnější") },
          { value: "klein", label: tr("FLUX.2 klein, rychlejší") },
        ],
      },
      { path: "media.audio.enabled", label: tr("Hudba a zvukové efekty") },
      { path: "media.video.enabled", label: tr("Video") },
      { path: "voice.enabled", label: tr("Hlas"), hint: tr("Diktování, hovor a čtení odpovědí") },
      { path: "voice.czech", label: tr("Přesnější čeština"), hint: tr("Hlasu rozumí asi dvakrát lépe. Stáhneš ji v Lokálních modelech; potřebuje kartu NVIDIA a vezme asi 1 GB její paměti, takže Golem píše o něco pomaleji. Vedle modelu Q4 se na 8GB kartu nevejde.") },
      { path: "voice.barge_in", label: tr("Golema jde v hovoru přerušit") },
      { path: "voice.fillers", label: tr("Hlášky při čekání"), hint: tr("„Hmm.“ nebo „Jdu na to.“, než začne odpověď, a „Ještě na tom pracuju.“, když to trvá déle. Znění změníš v Pokročilých."), options: FILLERS },
      { path: "voice.push_to_talk", label: tr("Klávesa pro mluvení") },
    ],
  },
  {
    title: tr("Oznámení"),
    rows: [
      { path: "notifications.enabled", label: tr("Oznámení") },
      { path: "notifications.toast", label: tr("Zobrazovat i ve Windows") },
      { path: "notifications.sound", label: tr("Zvuk") },
      { path: "notifications.min_run_s", label: tr("Ohlásit konec práce delší než"), unit: "s", min: 0, max: 3600 },
    ],
  },
  {
    title: tr("Na pozadí"),
    rows: [
      { path: "app.close_to_tray", label: tr("Po zavření okna běžet dál"), hint: tr("Golem zůstane u hodin, takže dál funguje Telegram, Discord, rutiny a noční zlepšování. Vypnuté = křížek Golema ukončí.") },
      { path: "scheduler.enabled", label: tr("Rutiny"), hint: tr("Úkoly spouštěné v daný čas") },
      { path: "backup.enabled", label: tr("Noční zálohy") },
      { path: "backup.keep_days", label: tr("Zálohy nechávat"), unit: tr("dní"), min: 1, max: 365 },
      { path: "evolve.enabled", label: tr("Noční zlepšování"), hint: tr("Golem na sobě od jedné v noci zkouší změny, když v tu dobu běží; přijmout je musíš ty") },
      { path: "update.check", label: tr("Hlídat nové verze") },
    ],
  },
];

export function Switch({ on, label, onChange, disabled }: { on: boolean; label: string; onChange: (v: boolean) => void; disabled?: boolean }) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={on}
      aria-label={label}
      disabled={disabled}
      onClick={() => onChange(!on)}
      className={`h-[22px] w-[38px] shrink-0 rounded-full p-[3px] transition-colors disabled:opacity-45 ${on ? "bg-glow" : "bg-rock-600"}`}
    >
      <span className={`block h-4 w-4 rounded-full bg-rock-950 transition-transform ${on ? "translate-x-4" : ""}`} />
    </button>
  );
}

function parse(f: SettingField, text: string): unknown {
  if (f.kind === "text") return text;
  if (f.kind === "list") return text.split("\n").map((x) => x.trim()).filter(Boolean).map((x) => (Array.isArray(f.default) && f.default.length > 0 && typeof f.default[0] === "number" ? Number(x) : x));
  const n = Number(text.replace(/\s/g, "").replace(",", "."));
  return text.trim() === "" || Number.isNaN(n) ? undefined : f.kind === "int" ? Math.round(n) : n;
}
const show = (f: SettingField) => (Array.isArray(f.value) ? f.value.join("\n") : String(f.value));

/** Ovládací prvek podle druhu volby; text a čísla se uloží po opuštění pole. */
function Control({ f, row, save }: { f: SettingField; row: Row; save: Save }) {
  const [text, setText] = useState(show(f));
  useEffect(() => setText(show(f)), [f.value]); // eslint-disable-line react-hooks/exhaustive-deps
  if (f.kind === "bool") return <Switch on={f.value === true} label={row.label} onChange={(v) => save(f.path, v)} />;
  if (row.options)
    return (
      <select value={String(f.value)} aria-label={row.label} onChange={(e) => save(f.path, e.target.value)} className={`${input} max-w-[260px]`}>
        {!row.options.some((o) => o.value === f.value) && <option value={String(f.value)}>{String(f.value)}</option>}
        {row.options.map((o) => (
          <option key={o.value} value={o.value}>
            {o.label}
          </option>
        ))}
      </select>
    );
  if (row.folder) return <FolderControl f={f} row={row} save={save} />;
  const commit = () => {
    let v = parse(f, text);
    if (typeof v === "number") v = Math.min(row.max ?? Infinity, Math.max(row.min ?? -Infinity, v));
    if (v === undefined || JSON.stringify(v) === JSON.stringify(f.value)) return setText(show(f));
    save(f.path, v);
  };
  const common = { value: text, "aria-label": row.label, onBlur: commit };
  if (f.kind === "list") return <textarea {...common} rows={Math.min(5, Math.max(2, text.split("\n").length))} onChange={(e) => setText(e.target.value)} className={`${input} w-[300px] max-w-full resize-y font-mono text-[12.5px]`} />;
  const number = f.kind !== "text";
  return (
    <span className="flex items-center gap-2">
      <input
        {...common}
        inputMode={number ? "decimal" : undefined}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") e.currentTarget.blur();
          if (e.key === "Escape") setText(show(f));
        }}
        className={`${input} ${number ? "w-[104px] text-right tabular-nums" : "w-[260px] max-w-full"}`}
      />
      {row.unit && <span className="text-chalk-dim">{row.unit}</span>}
    </span>
  );
}

/** Volba složky: cesta a výběr ze složek v počítači. */
function FolderControl({ f, row, save }: { f: SettingField; row: Row; save: Save }) {
  const [picking, setPicking] = useState(false);
  const value = String(f.value ?? "");
  return (
    <span className="flex max-w-full flex-wrap items-center gap-x-3 gap-y-1">
      <span className={`max-w-[340px] text-[13px] break-all ${value ? "font-mono" : "text-chalk-dim"}`}>{value || tr("Zatím nevybraná")}</span>
      <button type="button" onClick={() => setPicking(true)} aria-label={`${tr("Vybrat složku")}: ${row.label}`} className={quiet}>
        {tr("Vybrat složku")}
      </button>
      {picking && (
        <FolderPicker
          onClose={() => setPicking(false)}
          choice={{ title: row.label, hint: tr("Vyber složku v počítači, nebo založ novou."), action: tr("Použít"), onChoose: (path) => save(f.path, path) }}
        />
      )}
    </span>
  );
}

/** Složky, které se i v Pokročilých vybírají, ne píšou. */
const isFolder = (path: string) => /^connectors\.\w+\.project$|^backup\.sync_dir$/.test(path);

function Line({ label, hint, children, note }: { label: ReactNode; hint?: ReactNode; children?: ReactNode; note?: ReactNode }) {
  return (
    <li className="flex flex-wrap items-center gap-x-5 gap-y-2 py-3">
      <div className="min-w-[220px] flex-1">
        <p>{label}</p>
        {hint && <p className="max-w-[60ch] text-[13px] text-rock-400">{hint}</p>}
        {note}
      </div>
      {children}
    </li>
  );
}

function Rows({ rows, fields, save }: { rows: Row[]; fields: Map<string, SettingField>; save: Save }) {
  return (
    <ul className="divide-y divide-rock-700">
      {rows.map((row) => {
        const f = fields.get(row.path);
        return (
          f && (
            <Line key={row.path} label={row.label} hint={row.hint}>
              <Control f={f} row={row} save={save} />
            </Line>
          )
        );
      })}
    </ul>
  );
}

const help = (f: SettingField) => (lang === "en" ? (enConfig[f.path] ?? td(f.help)) : f.help);

const Heading = ({ children }: { children: ReactNode }) => <h2 className="mt-8 mb-1 font-display text-[17px] font-semibold first:mt-0">{children}</h2>;

// ---------------------------------------------------------------- nová verze

function Version() {
  const [fast, setFast] = useState(false);
  const { data, setData } = usePanel<UpdateState>({ op: "update" }, fast ? 1000 : 60000);
  const running = useGolem((s) => s.running);
  const [failed, setFailed] = useState<string | null>(null);
  useEffect(() => setFast(!!data?.busy), [data?.busy]);
  if (!data) return null;
  const act = (op: string) =>
    panel<UpdateState>({ op })
      .then((d) => (setData(d), setFailed(null)))
      .catch((e: Error) => setFailed(e.message));
  const fresh = data.latest !== null || data.behind > 0;
  const error = failed ?? (data.error && td(data.error));
  const hint =
    data.busy === "install"
      ? data.kind === "source"
        ? tr("Průběh je v novém okně. Golem se zavře a po sestavení se sám znovu spustí, trvá to několik minut.")
        : tr("Stahuje se nová verze. Golem se pak zavře a za chvíli se sám znovu spustí.")
      : data.latest
        ? tr("Je k dispozici verze {0}. Chaty, paměť, modely i nastavení zůstanou.", data.latest.version)
        : data.behind > 0
          ? tr("Nových změn: {0}. Chaty, paměť, modely i nastavení zůstanou.", data.behind)
          : data.checked_at
            ? tr("Máš nejnovější verzi. Naposledy zkontrolováno {0}.", new Date(data.checked_at).toLocaleString(LOCALE, { dateStyle: "medium", timeStyle: "short" }))
            : tr("Ještě se nekontrolovalo, jestli je k dispozici novější verze.");
  return (
    <Line
      label={tr("Verze {0}", data.version)}
      hint={hint}
      note={
        <>
          {!data.busy && data.commits.length > 0 && data.behind > 0 && (
            <details className="mt-1 text-[13px] text-rock-400">
              <summary className="cursor-pointer hover:text-chalk">{tr("Co je nového")}</summary>
              <ul className="mt-1 max-w-[60ch] list-disc space-y-0.5 pl-4">
                {data.commits.map((c, i) => (
                  <li key={i}>{c}</li>
                ))}
              </ul>
            </details>
          )}
          {error && (
            <p role="alert" className="mt-1 max-w-[60ch] text-[13px] text-cinnabar">
              {error}
            </p>
          )}
        </>
      }
    >
      {fresh && data.kind !== "other" ? (
        <button type="button" onClick={() => void act("update_install")} disabled={!!data.busy || running !== null} title={running ? tr("Golem právě pracuje") : undefined} className={primary}>
          {data.busy === "install" ? tr("Aktualizuje se…") : tr("Aktualizovat")}
        </button>
      ) : (
        <button type="button" onClick={() => void act("update_check")} disabled={!!data.busy} className={quiet}>
          {data.busy === "check" ? tr("Kontroluje se…") : tr("Zkontrolovat aktualizace")}
        </button>
      )}
    </Line>
  );
}

// ---------------------------------------------------------------- modely

function DownloadState({ d, onStop }: { d: NonNullable<ModelsState["download"]>; onStop: () => void }) {
  if (d.state === "done") return <p className="mb-4 text-moss">{d.step === "prepare" ? tr("Soubory pro Stratu jsou připravené.") : tr("Staženo.")}</p>;
  if (d.state === "canceled") return <p className="mb-4 text-chalk-dim">{d.step === "prepare" ? tr("Příprava je zastavená, engine zůstal stejný.") : tr("Stahování je zastavené. Příště naváže tam, kde skončilo.")}</p>;
  if (d.state === "error") return <p className="mb-4 text-cinnabar">{td(d.error)}</p>;
  const pct = d.total ? Math.min(100, (d.done / d.total) * 100) : 0;
  const left = d.bytes_per_s ? Math.ceil((d.total - d.done) / d.bytes_per_s / 60) : null;
  return (
    <section aria-live="polite" className="mb-6 rounded-2xl border border-glow-dim bg-rock-850 px-4 py-3">
      <div className="flex items-center gap-3">
        <p className="min-w-0 flex-1 truncate">
          {d.step === "prepare" ? tr("Připravuje se pro Stratu:") : d.step === "verify" ? tr("Kontroluje se") : d.step === "unpack" ? tr("Rozbaluje se") : tr("Stahuje se")} {td(d.item)}
        </p>
        <button type="button" onClick={onStop} className={quiet}>
          {tr("Zastavit")}
        </button>
      </div>
      <div role="progressbar" aria-valuenow={Math.round(pct)} aria-valuemin={0} aria-valuemax={100} className="my-2 h-1.5 overflow-hidden rounded-full bg-rock-700">
        <div className="h-full rounded-full bg-glow transition-[width]" style={{ width: `${pct}%` }} />
      </div>
      <p className="text-[13px] text-rock-400 tabular-nums">
        {gb(d.done)} {tr("z")} {gb(d.total)}
        {d.bytes_per_s > 0 && tr(", {0} MB/s", Math.round(d.bytes_per_s / 1e6))}
        {left !== null && left > 0 && tr(", zbývá asi {0} min", left)}
      </p>
    </section>
  );
}

/** Engine modelu. Nabízí se jen u modelů, které umí i Stratu. */
function EngineRow({ m, state, busy, act }: { m: ModelItem; state: ModelsState; busy: boolean; act: (request: { op: string; [k: string]: unknown }) => void }) {
  const [ask, setAsk] = useState(false);
  const [sure, setSure] = useState(false);
  const e = m.engine;
  if (!e || !m.installed || (!e.installed && e.chosen !== "strata")) return null;
  const fallback = m.id === state.running && e.chosen === "strata" ? state.engine?.fallback : undefined;
  const choose = (engine: string) => (engine === "strata" && !e.ready ? setAsk(true) : (setAsk(false), act({ op: "model_engine", id: m.id, engine })));
  return (
    <div className="mt-2 text-[13.5px]">
      <label className="flex flex-wrap items-center gap-2 text-chalk-dim">
        {tr("Engine")}
        <select value={e.chosen} disabled={busy} onChange={(ev) => choose(ev.target.value)} className={`${input} max-w-[240px]`}>
          <option value="auto">{tr("Automaticky (doporučeno)")}</option>
          <option value="llama.cpp">llama.cpp</option>
          <option value="strata">Strata</option>
        </select>
        {e.ready && e.chosen !== "strata" && (
          <button type="button" disabled={busy} onBlur={() => setSure(false)} onClick={() => (sure ? (setSure(false), act({ op: "strata_remove", id: m.id })) : setSure(true))} className={`rounded-lg px-2 py-1 hover:bg-rock-800 ${sure ? "text-cinnabar" : ""}`}>
            {sure ? tr("Opravdu smazat?") : tr("Smazat soubory pro Stratu ({0})", gb(e.bytes))}
          </button>
        )}
      </label>
      {ask && (
        <div className="mt-2 max-w-[60ch] rounded-xl border border-rock-600 px-3 py-2">
          <p>{tr("Strata potřebuje vlastní soubory. Golem je vyrobí z tohohle modelu, nic se nestahuje. Zaberou {0} a trvá to pár minut.", gb(e.bytes))}</p>
          <div className="mt-2 flex gap-2">
            <button
              type="button"
              className={primary}
              onClick={() => {
                setAsk(false);
                act({ op: "model_engine", id: m.id, engine: "strata" });
              }}
            >
              {tr("Připravit")}
            </button>
            <button type="button" className={quiet} onClick={() => setAsk(false)}>
              {tr("Zrušit")}
            </button>
          </div>
        </div>
      )}
      {fallback && <p className="mt-1 max-w-[60ch] text-brass">{tr("Strata se nespustila, model teď běží na llama.cpp: {0}", td(fallback))}</p>}
    </div>
  );
}

function Models({ save, onInstalled }: { save: Save; onInstalled: () => void }) {
  const { data, error, setData, reload } = usePanel<ModelsState>({ op: "models" }, 2000);
  const state = data?.download?.state;
  useEffect(() => {
    if (state === "done") onInstalled();
  }, [state]); // eslint-disable-line react-hooks/exhaustive-deps
  const [note, setNote] = useState<string | null>(null);
  const [sure, setSure] = useState<string | null>(null);
  const act = (request: { op: string; [k: string]: unknown }) =>
    panel<ModelsState>(request)
      .then((d) => (setData(d), setNote(null), onInstalled()))
      .catch((e: Error) => setNote(e.message));
  if (!data) return error ? <p className="text-cinnabar">{error}</p> : null;
  const busy = data.download?.state === "running";
  const get = (m: ModelItem) => (
    <button type="button" disabled={busy} onClick={() => act({ op: "models_install", ids: [m.id] })} className={quiet}>
      {tr("Stáhnout")} {gb(m.missing_bytes)}
    </button>
  );
  const remove = (m: ModelItem) => (
    <button
      type="button"
      disabled={busy}
      onBlur={() => setSure(null)}
      onClick={() => {
        if (sure !== m.id) return setSure(m.id);
        setSure(null);
        void act({ op: "model_remove", id: m.id });
      }}
      className={`rounded-lg px-2 py-1 text-[13.5px] hover:bg-rock-800 ${sure === m.id ? "text-cinnabar" : "text-chalk-dim"}`}
    >
      {sure === m.id ? tr("Opravdu smazat?") : tr("Smazat")}
    </button>
  );
  const about = (m: ModelItem) => {
    const text = td(m.about);
    return `${text[0].toUpperCase()}${text.slice(1)}${text.endsWith(".") ? "" : "."} ${tr("Licence:")} ${m.licenses.map(td).join(", ")}.`;
  };
  return (
    <>
      {data.download && <DownloadState d={data.download} onStop={() => act({ op: "models_stop" })} />}
      {note && <p className="mb-4 text-cinnabar">{note}</p>}
      <Heading>{tr("Podle tohohle počítače")}</Heading>
      <TuneCard onChange={onInstalled} />
      <Heading>{tr("Lokální model")}</Heading>
      <p className="max-w-[64ch] text-chalk-dim">
        {tr("Běží na tomhle počítači a nic neposílá ven.")} {data.ram_gb && tr("Počítač má {0} GB paměti RAM: do 32 GB se hodí Qwen4 Q2 nebo ISTA, od 48 GB Qwen4 Q4.", data.ram_gb)}
      </p>
      <ul className="mt-2 divide-y divide-rock-700">
        {data.items
          .filter((m) => m.model)
          .map((m) => (
            <Line
              key={m.id}
              label={
                <>
                  {td(m.name)}
                  {m.id === data.recommended && <span className="ml-2 text-[13px] text-moss">{tr("doporučený pro tenhle počítač")}</span>}
                </>
              }
              hint={about(m)}
              note={<EngineRow m={m} state={data} busy={busy} act={act} />}
            >
              <span className="flex items-center gap-2">
                {(m.installed || m.custom) && m.id !== data.selected && m.id !== data.running && remove(m)}
                {!m.installed ? (
                  get(m)
                ) : m.id === data.selected ? (
                  <span className="px-3 py-1 text-[13.5px] text-glow">{m.id === data.running ? tr("Používá se") : tr("Po restartu")}</span>
                ) : (
                  <button
                    type="button"
                    className={quiet}
                    onClick={() => {
                      save("llm.main.preset", m.id);
                      setTimeout(reload, 400);
                    }}
                  >
                    {tr("Používat")}
                  </button>
                )}
              </span>
            </Line>
          ))}
      </ul>
      <Heading>{tr("Najít další model")}</Heading>
      <ModelSearch busy={busy} free={data.disk_free} onAdded={(d) => (setData(d), setNote(null), window.scrollTo?.(0, 0))} />
      <Heading>{tr("Co ještě umí")}</Heading>
      <ul className="divide-y divide-rock-700">
        {data.items
          .filter((m) => !m.model)
          .map((m) => (
            <Line key={m.id} label={td(m.name)} hint={about(m)}>
              <span className="flex items-center gap-2">
                {m.installed && !m.required && remove(m)}
                {m.installed ? <span className="px-3 py-1 text-[13.5px] text-moss">{tr("Staženo")}</span> : get(m)}
              </span>
            </Line>
          ))}
      </ul>
      {data.disk_free !== null && <p className="mt-3 text-[13px] text-rock-400">{tr("Volné místo na disku:")} {gb(data.disk_free)}</p>}
    </>
  );
}

// ---------------------------------------------------------------- cloud a poradce

function Account({ p, onData }: { p: CloudState["providers"][number]; onData: (d: CloudState) => void }) {
  const [open, setOpen] = useState(false);
  const [key, setKey] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const act = (request: { op: string; [k: string]: unknown }) => {
    setBusy(true);
    setError(null);
    return panel<CloudState>(request)
      .then((d) => {
        onData(d);
        setOpen(false);
      })
      .catch((e: Error) => setError(e.message))
      .finally(() => {
        setBusy(false);
        setKey("");
      });
  };
  const submit = (e: FormEvent) => {
    e.preventDefault();
    void act({ op: "cloud_connect", provider: p.id, key });
  };
  return (
    <Line
      label={p.name}
      hint={p.connected ? tr("Připojeno, dostupných modelů: {0}", p.models) : p.id === "anthropic" ? tr("Modely Opus, Sonnet, Haiku a Fable. Klíč založíš na platform.claude.com.") : tr("Modely Astra a další. Klíč založíš na platform.openai.com.")}
      note={
        <>
          {open && (
            <form onSubmit={submit} className="unfold mt-2 flex flex-wrap items-center gap-2">
              <input
                type="password"
                autoFocus
                autoComplete="off"
                spellCheck={false}
                value={key}
                onChange={(e) => setKey(e.target.value)}
                placeholder={tr("API klíč")}
                aria-label={tr("API klíč {0}", p.name)}
                className={`${input} w-[320px] max-w-full`}
              />
              <button type="submit" disabled={busy || key.trim().length < 8} className={primary}>
                {busy ? tr("Ověřuje se…") : tr("Připojit")}
              </button>
              <p className="basis-full text-[13px] text-rock-400">{tr("Klíč se uloží do Správce přihlašovacích údajů Windows. Do nastavení ani do logu se nezapíše.")}</p>
            </form>
          )}
          {error && <p className="mt-2 text-cinnabar">{error}</p>}
        </>
      }
    >
      {p.connected ? (
        <span className="flex gap-2">
          <button type="button" disabled={busy} onClick={() => act({ op: "cloud_refresh", provider: p.id })} className={quiet}>
            {tr("Načíst modely znovu")}
          </button>
          <button type="button" disabled={busy} onClick={() => act({ op: "cloud_disconnect", provider: p.id })} className={quiet}>
            {tr("Odpojit")}
          </button>
        </span>
      ) : (
        !open && (
          <button type="button" onClick={() => setOpen(true)} className={primary}>
            {tr("Připojit")}
          </button>
        )
      )}
    </Line>
  );
}

function Spend({ title, s }: { title: string; s: CloudState["chat"] }) {
  return (
    <p className="text-[13.5px] text-chalk-dim tabular-nums">
      {title}{tr(": dnes")} {usd(s.today)}
      {s.limit ? tr(" z {0}", usd(s.limit)) : tr(", bez limitu")}{tr(", tento měsíc")} {usd(s.month)}
    </p>
  );
}

function Cloud({ fields, save }: { fields: Map<string, SettingField>; save: Save }) {
  const { data, error, setData } = usePanel<CloudState>({ op: "cloud" }, 5000);
  if (!data) return error ? <p className="text-cinnabar">{error}</p> : null;
  const advisor = fields.get("advisor.model");
  const on = fields.get("advisor.enabled")?.value === true;
  const connected = data.models.length > 0;
  const approval = fields.get("advisor.approval")?.value;
  const limit = Number(fields.get("advisor.daily_limit_usd")?.value ?? 0);
  const percent = Number(fields.get("advisor.approval_percent")?.value ?? 0);
  const approvalHint =
    approval === "always"
      ? tr("Každý dotaz nejdřív schválíš")
      : limit <= 0
        ? tr("Bez denního limitu se ptá vždy. Nastav ho níž.")
        : approval === "percent"
          ? tr("Do útraty {0} za den se zeptá sám, dál každý dotaz schvaluješ", usd((limit * percent) / 100))
          : tr("Do útraty {0} za den se zeptá sám, pak se už neptá", usd(limit));
  return (
    <>
      <Heading>{tr("Cloudové modely")}</Heading>
      <p className="max-w-[64ch] text-chalk-dim">{tr("Připojený účet přidá svoje modely do výběru u zprávy. Chat s cloudovým modelem se posílá poskytovateli a platí se podle spotřeby.")}</p>
      <ul className="mt-2 divide-y divide-rock-700">
        {data.providers.map((p) => (
          <Account key={p.id} p={p} onData={setData} />
        ))}
      </ul>
      {connected && (
        <>
          <Rows
            fields={fields}
            save={save}
            rows={[
              { path: "cloud.daily_limit_usd", label: tr("Denní limit pro chaty"), hint: tr("Po vyčerpání Golem cloudový model do půlnoci nepoužije. 0 = bez limitu."), unit: tr("USD"), min: 0 },
              { path: "cloud.effort", label: tr("Jak důkladně přemýšlí"), hint: tr("Důkladnější je pomalejší a dražší"), options: EFFORT },
              { path: "skills.claude_code", label: tr("Dovednosti z Claude Code"), hint: tr("Claude v chatu použije i ty, které máš uložené pro Claude Code") },
            ]}
          />
          <Spend title={tr("Chaty")} s={data.chat} />
        </>
      )}
      <Heading>{tr("Poradce")}</Heading>
      <p className="max-w-[64ch] text-chalk-dim">
        {tr("Když si lokální model neví rady, zeptá se zkušenějšího cloudového. Pošle mu otázku a výtah z rozdělané práce, bez hesel a klíčů.")}
        {!connected && tr(" Nejdřív připoj účet nahoře.")}
      </p>
      <Rows fields={fields} save={save} rows={[{ path: "advisor.enabled", label: tr("Poradce") }]} />
      {on && (
        <div className="border-t border-rock-700">
          <ul>
            {advisor && (
              <Line label={tr("Koho se ptát")}>
                <select value={String(advisor.value)} aria-label={tr("Model poradce")} onChange={(e) => save("advisor.model", e.target.value)} className={`${input} max-w-[260px]`}>
                  <option value="">{tr("Vybrat nejvhodnější")}</option>
                  {data.models.map((m) => (
                    <option key={m.id} value={m.id}>
                      {td(m.name)}
                    </option>
                  ))}
                </select>
              </Line>
            )}
          </ul>
          <div className="border-t border-rock-700" />
          <Rows
            fields={fields}
            save={save}
            rows={[
              { path: "advisor.when_planning", label: tr("Při návrhu, blueprintu a postupu") },
              { path: "advisor.when_stuck", label: tr("Když se točí v kruhu nebo neví jak dál") },
              { path: "advisor.approval", label: tr("Souhlas s dotazem"), hint: approvalHint, options: APPROVAL },
              ...(approval === "percent" ? [{ path: "advisor.approval_percent", label: tr("Bez ptaní do"), unit: tr("% limitu"), min: 1, max: 100 }] : []),
              { path: "advisor.daily_limit_usd", label: tr("Denní limit pro poradce"), hint: tr("0 = bez limitu"), unit: tr("USD"), min: 0 },
              { path: "advisor.max_per_chat", label: tr("Nejvýš dotazů v jednom chatu"), hint: tr("0 = bez limitu"), min: 0, max: 100 },
            ]}
          />
          {connected && <Spend title={tr("Poradce")} s={data.advisor} />}
        </div>
      )}
    </>
  );
}

// ---------------------------------------------------------------- osobnost

/** Omezené persony (veřejný chatbot) tu nejsou: jako výchozí by Golemovi vzaly nástroje. */
function Personality({ fields, save }: { fields: Map<string, SettingField>; save: Save }) {
  const personas = useGolem((s) => s.personas).filter((p) => !p.public);
  const chosen = String(fields.get("agent.default_persona")?.value ?? "golem");
  const list = [...personas].sort((a, b) => Number(b.id === "golem") - Number(a.id === "golem"));
  return (
    <>
      <p className="max-w-[64ch] text-chalk-dim">
        {tr("Osobnost mění tón, přístup k problémům a hlas. Co Golem umí a na co se ptá, zůstává stejné. Platí pro nové chaty; pro jeden chat ji vybereš u pole pro zprávu.")}
      </p>
      <div role="radiogroup" aria-label={tr("Osobnost nových chatů")} className="mt-4 divide-y divide-rock-700 border-y border-rock-700">
        {list.map((p) => (
          <label key={p.id} className="flex cursor-pointer items-start gap-3 py-3.5 hover:bg-rock-900">
            <input
              type="radio"
              name="persona"
              checked={p.id === chosen}
              onChange={() => {
                save("agent.default_persona", p.id);
                // dřívější ruční výběr u zprávy by novou volbu zakryl
                useGolem.getState().selectPersona(null);
                useGolem.setState((s) => ({ personas: s.personas.map((x) => ({ ...x, default: x.id === p.id })) }));
              }}
              className="mt-1 h-4 w-4 accent-glow"
            />
            <span>
              <span className={p.id === chosen ? "text-glow" : ""}>{td(p.name)}</span>
              <span className="block max-w-[60ch] text-[13.5px] text-rock-400">{td(p.description)}</span>
            </span>
          </label>
        ))}
      </div>
      <p className="mt-3 max-w-[64ch] text-[13px] text-rock-400">{tr("Vlastní osobnost přidáš jako soubor do složky config/personas.")}</p>
    </>
  );
}

// ---------------------------------------------------------------- zprávy z telefonu

const chatRows = (app: ChatApp, name: string): Row[] => [
  { path: `connectors.${app}.enabled`, label: tr("{0} zapnutý", name) },
  { path: `connectors.${app}.project`, label: tr("Složka, ve které pracuje"), hint: tr("V chatu ji přepneš příkazem /projekt"), folder: true },
  { path: `connectors.${app}.mode`, label: tr("Kdy se ptá na svolení"), options: MODE_OPTIONS },
  { path: `connectors.${app}.approvals`, label: tr("Posílat žádosti o svolení"), hint: tr("Z práce v tomhle okně, až když tu minutu neodpovíš") },
  { path: `connectors.${app}.notify_tasks`, label: tr("Posílat výsledky rutin") },
  { path: `notifications.${app}`, label: tr("Posílat i ostatní oznámení") },
  { path: "app.close_to_tray", label: tr("Po zavření okna běžet dál"), hint: tr("Bez toho bot po zavření okna přestane odpovídat") },
];

const CHATS: { app: ChatApp; name: string }[] = [
  { app: "telegram", name: "Telegram" },
  { app: "discord", name: "Discord" },
];

function Chats({ fields, save, reload }: { fields: Map<string, SettingField>; save: Save; reload: () => void }) {
  const [app, setApp] = useState<ChatApp>("telegram");
  const name = CHATS.find((c) => c.app === app)!.name;
  return (
    <>
      <p className="mb-4 max-w-[64ch] text-chalk-dim">{tr("Zadávej Golemovi úkoly z telefonu a schvaluj, co smí udělat. Funguje, když je počítač zapnutý a Golem běží.")}</p>
      <div role="radiogroup" aria-label={tr("Komunikátor")} className="mb-4 inline-flex gap-1 rounded-xl bg-rock-850 p-1">
        {CHATS.map((c) => (
          <button
            key={c.app}
            type="button"
            role="radio"
            aria-checked={app === c.app}
            onClick={() => setApp(c.app)}
            className={`flex items-center gap-2 rounded-lg px-3.5 py-1.5 ${app === c.app ? "bg-rock-700 text-chalk" : "text-chalk-dim hover:text-chalk"}`}
          >
            {c.name}
            {fields.get(`connectors.${c.app}.enabled`)?.value === true && <span title={tr("Zapnuto")} className="h-1.5 w-1.5 rounded-full bg-moss" />}
          </button>
        ))}
      </div>
      <ChatSetup key={app} app={app} onChange={reload} />
      <Heading>{tr("Chování")}</Heading>
      <Rows rows={chatRows(app, name)} fields={fields} save={save} />
    </>
  );
}

// ---------------------------------------------------------------- pokročilé

function Advanced({ fields, save }: { fields: SettingField[]; save: Save }) {
  const [query, setQuery] = useState("");
  const [changed, setChanged] = useState(false);
  const isChanged = (f: SettingField) => JSON.stringify(f.value) !== JSON.stringify(f.default);
  const q = query.trim().toLocaleLowerCase("cs");
  const found = fields.filter((f) => (!changed || isChanged(f)) && (!q || `${f.path} ${f.help} ${help(f)}`.toLocaleLowerCase("cs").includes(q)));
  const sections = new Map<string, SettingField[]>();
  for (const f of found) {
    const s = f.path.split(".").slice(0, -1).join(".");
    sections.set(s, [...(sections.get(s) ?? []), f]);
  }
  return (
    <>
      <p className="max-w-[64ch] text-chalk-dim">{tr("Všechny volby z config/golem.toml. Změny se ukládají zvlášť do config/local.toml a každou jde vrátit.")}</p>
      <div className="mt-3 flex flex-wrap items-center gap-4">
        <input type="search" value={query} onChange={(e) => setQuery(e.target.value)} placeholder={tr("Hledat volbu")} aria-label={tr("Hledat volbu")} className={`${input} min-w-[220px] flex-1`} />
        <label className="flex items-center gap-2 text-chalk-dim">
          <input type="checkbox" checked={changed} onChange={(e) => setChanged(e.target.checked)} className="h-4 w-4 accent-glow" />
          {tr("Jen změněné")}
        </label>
      </div>
      {found.length === 0 && <p className="mt-5 text-chalk-dim">{tr("Nic takového tu není.")}</p>}
      {[...sections].map(([section, list]) => (
        <details key={section} open={q !== "" || changed} className="mt-2 border-b border-rock-700">
          <summary className="py-2 font-mono text-[13.5px] text-chalk-dim hover:text-chalk">
            {section}
            {list.some(isChanged) && <span className="ml-2 font-sans text-[12.5px] text-glow">{tr("změněno")}</span>}
          </summary>
          <ul className="divide-y divide-rock-700 pl-4">
            {list.map((f) => (
              <Line
                key={f.path}
                label={<code className="font-mono text-[13.5px]">{f.path.split(".").pop()}</code>}
                hint={help(f)}
                note={
                  isChanged(f) && (
                    <button type="button" onClick={() => save(f.path, null)} className="mt-0.5 text-[13px] text-glow hover:underline">
                      {tr("Vrátit na")} {Array.isArray(f.default) ? (f.default.join(", ") || tr("prázdné")) : String(f.default) || tr("prázdné")}
                    </button>
                  )
                }
              >
                <Control f={f} row={{ path: f.path, label: f.path, folder: isFolder(f.path) }} save={save} />
              </Line>
            ))}
          </ul>
        </details>
      ))}
    </>
  );
}

// ---------------------------------------------------------------- obrazovka

const TABS = [
  { id: "general", label: tr("Obecné") },
  { id: "personality", label: tr("Osobnost") },
  { id: "models", label: tr("Lokální modely") },
  { id: "cloud", label: tr("Cloud a poradce") },
  { id: "phone", label: tr("Aplikace v telefonu") },
  { id: "chats", label: tr("Zprávy z telefonu") },
  { id: "advanced", label: tr("Pokročilé") },
] as const;
export type SettingsTab = (typeof TABS)[number]["id"];

export function Settings() {
  const { data, error, setData, reload } = usePanel<SettingsState>({ op: "settings" }, 0);
  const tab = useGolem((s) => s.settingsTab);
  const setTab = (settingsTab: SettingsTab) => useGolem.setState({ settingsTab });
  const running = useGolem((s) => s.running);
  const [note, setNote] = useState<string | null>(null);
  const [restarting, setRestarting] = useState(false);
  const fields = useMemo(() => new Map((data?.fields ?? []).map((f) => [f.path, f])), [data]);
  const link = useGolem((s) => s.link);
  useEffect(() => {
    if (link === "open") setRestarting(false);
  }, [link]);
  const save: Save = (path, value) => {
    // hned ukázat, démon pak pošle skutečný stav
    if (data) setData({ ...data, fields: data.fields.map((f) => (f.path === path ? { ...f, value: (value ?? f.default) as SettingField["value"] } : f)) });
    panel<SettingsState>({ op: "setting_set", path, value })
      .then((d) => {
        setData(d);
        setNote(null);
        const mode = path === "permissions.default_mode" && d.fields.find((f) => f.path === path)?.value;
        if (typeof mode === "string") useGolem.getState().setDefaultMode(mode);
      })
      .catch((e: Error) => {
        setNote(e.message);
        void panel<SettingsState>({ op: "settings" }).then(setData);
      });
  };
  const setLanguage = (value: string) =>
    panel({ op: "setting_set", path: "app.language", value })
      .then(() => applyLanguage(value))
      .catch((e: Error) => setNote(e.message));
  const restart = () => {
    setRestarting(true);
    panel({ op: "restart" }).catch((e: Error) => {
      // spojení se restartem přeruší, to není chyba
      if (useGolem.getState().link !== "open") return;
      setRestarting(false);
      setNote(e.message);
    });
  };
  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <div className="mx-auto max-w-[760px] px-4 pt-6 pb-12 min-[760px]:px-6">
        <h1 className="font-display text-2xl font-semibold">{tr("Nastavení")}</h1>
        <div role="tablist" aria-label={tr("Části nastavení")} className="mt-4 mb-6 flex flex-wrap gap-1 border-b border-rock-700">
          {TABS.map((x) => (
            <button
              key={x.id}
              type="button"
              role="tab"
              aria-selected={tab === x.id}
              onClick={() => setTab(x.id)}
              className={`-mb-px border-b-2 px-3 py-2 ${tab === x.id ? "border-glow text-chalk" : "border-transparent text-chalk-dim hover:text-chalk"}`}
            >
              {x.label}
            </button>
          ))}
        </div>
        {(error || note) && <p role="alert" className="mb-4 text-cinnabar">{note ?? error}</p>}
        {data?.restart && (
          <div className="sticky top-2 z-10 mb-5 flex flex-wrap items-center gap-3 rounded-2xl border border-brass/50 bg-rock-850 px-4 py-2.5 shadow-lg shadow-black/40">
            <p className="min-w-[200px] flex-1">{tr("Změny začnou platit po restartu Golema.")}</p>
            <button type="button" onClick={restart} disabled={restarting || running !== null} title={running ? tr("Golem právě pracuje") : undefined} className={primary}>
              {restarting ? tr("Restartuje se…") : tr("Restartovat teď")}
            </button>
          </div>
        )}
        {data && tab === "general" && (
          <>
            <ul className="divide-y divide-rock-700">
              <Line label={tr("Jazyk")} hint={tr("Jazyk rozhraní i odpovědí")}>
                <select value={lang} aria-label={tr("Jazyk")} onChange={(e) => setLanguage(e.target.value)} className={input}>
                  <option value="cs">Čeština</option>
                  <option value="en">English</option>
                </select>
              </Line>
              <Version />
            </ul>
            {GROUPS.map((g) => (
              <section key={g.title} className="mt-8">
                <Heading>{g.title}</Heading>
                <Rows rows={g.rows} fields={fields} save={save} />
              </section>
            ))}
          </>
        )}
        {data && tab === "personality" && <Personality fields={fields} save={save} />}
        {data && tab === "models" && <Models save={save} onInstalled={reload} />}
        {data && tab === "cloud" && <Cloud fields={fields} save={save} />}
        {tab === "phone" && <PhoneApp />}
        {data && tab === "chats" && <Chats fields={fields} save={save} reload={reload} />}
        {data && tab === "advanced" && <Advanced fields={data.fields} save={save} />}
      </div>
    </div>
  );
}
