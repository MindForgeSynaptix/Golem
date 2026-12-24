import { useState, type FormEvent } from "react";
import { panel, type FoundModel, type ModelQuants, type ModelsState } from "../panels";
import { LOCALE, td, tr } from "../i18n";

const quiet = "rounded-lg border border-rock-600 px-3 py-1 text-[13.5px] hover:bg-rock-800 disabled:opacity-45";
const gb = (b: number) => `${(b / 1e9).toLocaleString(LOCALE, { maximumFractionDigits: b < 1e10 ? 1 : 0 })} GB`;
const short = (n: number) => n.toLocaleString(LOCALE, { notation: "compact", maximumFractionDigits: 1 });
const FIT = {
  gpu: { text: tr("Vejde se celý na grafiku, bude rychlý"), color: "text-moss" },
  mixed: { text: tr("Část poběží z paměti RAM, bude pomalejší"), color: "text-brass" },
  big: { text: tr("Na tenhle počítač je moc velký"), color: "text-cinnabar" },
};

function facts(m: FoundModel) {
  const [owner] = m.repo.split("/");
  return [
    tr("od {0}", owner),
    m.params ? tr("{0} parametrů", short(m.params)) : null,
    tr("{0} stažení", short(m.downloads)),
    m.vision ? tr("vidí obrázky") : null,
    m.license ? tr("licence {0}", m.license) : null,
  ]
    .filter(Boolean)
    .join(", ");
}

/** Výběr kvantizace jednoho modelu. */
function Quants({ m, busy, free, onAdded }: { m: FoundModel; busy: boolean; free: number | null; onAdded: (s: ModelsState) => void }) {
  const [data, setData] = useState<ModelQuants | null>(null);
  const [id, setId] = useState("");
  const [state, setState] = useState<"idle" | "loading" | "adding">("idle");
  const [error, setError] = useState<string | null>(null);
  const load = () => {
    setState("loading");
    setError(null);
    panel<ModelQuants>({ op: "model_quants", repo: m.repo })
      .then((d) => {
        setData(d);
        setId((d.quants.find((q) => q.recommended) ?? d.quants[0]).id);
      })
      .catch((e: Error) => setError(e.message))
      .finally(() => setState("idle"));
  };
  if (!data)
    return (
      <>
        <button type="button" onClick={load} disabled={m.gated || state === "loading"} className={quiet}>
          {state === "loading" ? tr("Načítá se…") : tr("Vybrat velikost")}
        </button>
        {error && <p role="alert" className="w-full text-[13.5px] text-cinnabar">{td(error)}</p>}
      </>
    );
  const q = data.quants.find((x) => x.id === id) ?? data.quants[0];
  const full = free !== null && q.bytes + 1e9 > free;
  const add = () => {
    setState("adding");
    setError(null);
    panel<ModelsState>({ op: "model_add", repo: m.repo, quant: q.id })
      .then((d) => {
        setData({ ...data, quants: data.quants.map((x) => (x.id === q.id ? { ...x, added: m.repo } : x)) });
        onAdded(d);
      })
      .catch((e: Error) => setError(e.message))
      .finally(() => setState("idle"));
  };
  return (
    <div className="flex w-full flex-wrap items-center gap-x-3 gap-y-2">
      <select value={q.id} onChange={(e) => setId(e.target.value)} aria-label={tr("Kvantizace modelu {0}", m.repo)} className="min-w-[200px] rounded-lg border border-rock-600 bg-rock-900 px-3 py-1.5 focus-visible:outline-2 focus-visible:outline-glow">
        {data.quants.map((x) => (
          <option key={x.id} value={x.id}>
            {`${x.label}, ${gb(x.bytes)}${x.recommended ? ` (${tr("doporučená")})` : ""}`}
          </option>
        ))}
      </select>
      <button type="button" onClick={add} disabled={busy || full || state === "adding" || q.added !== null} className={quiet}>
        {q.added !== null ? tr("Už je v seznamu") : `${tr("Stáhnout")} ${gb(q.bytes)}`}
      </button>
      <p className={`w-full text-[13px] ${full ? "text-cinnabar" : FIT[q.fit].color}`}>{full ? tr("Na disku na něj není místo") : FIT[q.fit].text}</p>
      {error && <p role="alert" className="w-full text-[13.5px] text-cinnabar">{td(error)}</p>}
    </div>
  );
}

export function ModelSearch({ busy, free, onAdded }: { busy: boolean; free: number | null; onAdded: (s: ModelsState) => void }) {
  const [query, setQuery] = useState("");
  const [found, setFound] = useState<FoundModel[] | null>(null);
  const [searching, setSearching] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const search = (e: FormEvent) => {
    e.preventDefault();
    if (!query.trim()) return;
    setSearching(true);
    setError(null);
    panel<{ models: FoundModel[] }>({ op: "model_search", query })
      .then((d) => setFound(d.models))
      .catch((e: Error) => (setFound(null), setError(e.message)))
      .finally(() => setSearching(false));
  };
  return (
    <>
      <p className="max-w-[64ch] text-chalk-dim">
        {tr("Hledá modely ve formátu GGUF na webu Hugging Face. Odešle se tam jen hledaný text. Kvantizace je míra zmenšení: menší číslo znamená menší soubor a méně přesné odpovědi.")}
      </p>
      <form onSubmit={search} className="mt-3 flex flex-wrap gap-2">
        <input
          type="search"
          spellCheck={false}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder={tr("Název modelu nebo odkaz")}
          aria-label={tr("Hledat model na Hugging Face")}
          className="min-w-[220px] flex-1 rounded-lg border border-rock-600 bg-rock-900 px-3 py-1.5 placeholder:text-rock-500 focus-visible:outline-2 focus-visible:outline-glow"
        />
        <button type="submit" disabled={searching || !query.trim()} className={quiet}>
          {searching ? tr("Hledá se…") : tr("Hledat")}
        </button>
      </form>
      {error && <p role="alert" className="mt-3 text-cinnabar">{td(error)}</p>}
      {found?.length === 0 && <p className="mt-3 text-chalk-dim">{tr("Nic se nenašlo. Zkus kratší název, třeba jen jméno a velikost modelu.")}</p>}
      {found && found.length > 0 && (
        <ul className="mt-2 divide-y divide-rock-700">
          {found.map((m) => (
            <li key={m.repo} className="flex flex-wrap items-center gap-x-5 gap-y-2 py-3">
              <div className="min-w-[220px] flex-1">
                <p className="break-words">{m.repo.split("/")[1]}</p>
                <p className="max-w-[60ch] text-[13px] text-rock-400">{facts(m)}</p>
                {!m.tools && <p className="text-[13px] text-brass">{tr("Neumí používat nástroje: bude jen odpovídat, se soubory a příkazy pracovat nedokáže.")}</p>}
                {m.gated && <p className="text-[13px] text-brass">{tr("Autor ho pouští jen přihlášeným na Hugging Face. Zkus stejný model od jiného autora.")}</p>}
              </div>
              <Quants m={m} busy={busy} free={free} onAdded={onAdded} />
            </li>
          ))}
        </ul>
      )}
    </>
  );
}
