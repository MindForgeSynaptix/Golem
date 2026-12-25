import { useState, type FormEvent } from "react";
import { panel, usePanel, type KbData, type KbDoc, type KbHit } from "../panels";
import { useGolem } from "../store";
import { Icon } from "./Icon";
import { LOCALE, lang, tr } from "../i18n";

const field = "w-full rounded-lg border border-rock-600 bg-rock-900 px-3 py-2 placeholder:text-rock-400 focus-visible:outline-2 focus-visible:outline-glow";
const plural = (n: number, one: string, few: string, many: string) => `${n.toLocaleString(LOCALE)} ${n === 1 ? one : lang === "cs" && n > 1 && n < 5 ? few : many}`;
const size = (b: number) => (b >= 1e6 ? `${(b / 1e6).toLocaleString(LOCALE, { maximumFractionDigits: 1 })} MB` : `${Math.max(1, Math.round(b / 1000))} kB`);
const day = (iso: string) => new Date(iso).toLocaleDateString(LOCALE, { day: "numeric", month: "numeric", year: "numeric" });
const folder = (scope: string) => scope.replace(/^project:/, "").split("/").pop();

function AddForm({ onData, onCancel }: { onData: (d: KbData) => void; onCancel: () => void }) {
  const project = useGolem((s) => s.project);
  const [targets, setTargets] = useState("");
  const [only, setOnly] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const submit = (e: FormEvent) => {
    e.preventDefault();
    panel<KbData>({ op: "kb_add", targets: targets.split("\n"), project: only ? project : null })
      .then((d) => {
        onData(d);
        onCancel();
      })
      .catch((e: Error) => setError(e.message));
  };
  return (
    <form onSubmit={submit} className="unfold mb-6 rounded-2xl border border-rock-700 bg-rock-850 p-5">
      <label className="block">
        <span className="mb-1 block text-chalk-dim">{tr("Co přidat, každé na svém řádku")}</span>
        <textarea autoFocus required rows={3} value={targets} onChange={(e) => setTargets(e.target.value)} placeholder={tr("D:\\dokumenty\\smlouvy\nD:\\navody\\kotel.pdf\nhttps://example.com/navod")} className={`${field} resize-y`} />
      </label>
      <p className="mt-1 text-[13px] text-rock-400">{tr("Soubory (i PDF, Word a Excel), celé složky nebo webové stránky. Soubory s hesly a klíči se přeskočí.")}</p>
      {project && (
        <label className="mt-3 flex items-center gap-2.5 text-[14px] text-chalk-dim">
          <input type="checkbox" checked={only} onChange={(e) => setOnly(e.target.checked)} className="h-4 w-4 accent-glow" />
          {tr("Jen pro projekt")} {project.split(/[\\/]/).pop()}
        </label>
      )}
      {error && <p className="mt-3 text-cinnabar">{error}</p>}
      <div className="mt-4 flex gap-2">
        <button type="submit" disabled={!targets.trim()} className="rounded-lg bg-glow px-4 py-1.5 font-medium text-rock-950 hover:brightness-110 disabled:opacity-45">
          {tr("Přidat")}
        </button>
        <button type="button" onClick={onCancel} className="rounded-lg px-4 py-1.5 text-chalk-dim hover:bg-rock-800">
          {tr("Zrušit")}
        </button>
      </div>
    </form>
  );
}

function ImportState({ i }: { i: NonNullable<KbData["import"]> }) {
  const running = i.state === "running";
  const done = [i.added && tr("přidáno {0}", i.added), i.updated && tr("obnoveno {0}", i.updated), i.unchanged && tr("beze změny {0}", i.unchanged)].filter(Boolean).join(", ");
  return (
    <section aria-live="polite" className="mb-6 text-[13.5px]">
      <p className="flex items-center gap-3 text-chalk-dim">
        <span aria-hidden className={`h-2 w-2 shrink-0 rounded-full ${running ? "animate-pulse bg-glow" : "bg-rock-500"}`} />
        <span className="min-w-0 truncate">{running ? (i.indexing ? tr("Text je přidaný, připravuje se hledání podle významu") : i.page ? tr("Čte se {0}, naskenovaná strana {1} z {2}", i.now, ...i.page) : tr("Čte se {0}", i.now)) : tr("Hotovo: {0}.", done || tr("nic nového"))}</span>
      </p>
      {i.problems.length > 0 && (
        <details className="mt-1 pl-5 text-rock-400">
          <summary className="cursor-pointer hover:text-chalk">{plural(i.problems.length, tr("soubor přeskočen"), tr("soubory přeskočeny"), tr("souborů přeskočeno"))}</summary>
          <ul className="mt-1 max-h-60 space-y-1 overflow-auto">
            {i.problems.map(([source, why]) => (
              <li key={source} className="wrap-anywhere">
                {source}: {why}
              </li>
            ))}
          </ul>
        </details>
      )}
    </section>
  );
}

function Doc({ d, onData, onError }: { d: KbDoc; onData: (d: KbData) => void; onError: (m: string) => void }) {
  const [sure, setSure] = useState(false);
  const remove = () => panel<KbData>({ op: "kb_remove", id: d.id }).then(onData).catch((e: Error) => onError(e.message));
  return (
    <li className="group flex items-start gap-3 py-2.5">
      <div className="min-w-0 flex-1">
        <p className="truncate" title={d.title}>
          {d.title}
        </p>
        <p className="truncate text-[13px] text-rock-400" title={d.source}>
          {d.source}
        </p>
        <p className="text-[13px] text-rock-400">
          {size(d.bytes)}, {day(d.updated_at)}
          {d.scope !== "global" && tr(", jen projekt {0}", folder(d.scope))}
          {d.trust !== "local" && tr(", z webu")}
        </p>
      </div>
      <button
        type="button"
        aria-label={tr("Odebrat {0}", d.title)}
        onClick={() => (sure ? void remove() : setSure(true))}
        onBlur={() => setSure(false)}
        className={`shrink-0 rounded-md px-2 py-0.5 text-[13.5px] hover:bg-rock-800 focus-visible:opacity-100 ${sure ? "text-cinnabar" : "text-chalk-dim hover:text-cinnabar min-[760px]:opacity-0 min-[760px]:group-hover:opacity-100"}`}
      >
        {sure ? tr("Opravdu odebrat?") : tr("Odebrat")}
      </button>
    </li>
  );
}

/** Ukázka textu bez značek Markdownu a bez nadpisu, který už je nad ní. */
const plain = (text: string) =>
  text
    .replace(/^\s*\|?[\s:|-]{5,}\|?\s*$/gm, "")
    .replace(/^#{1,6}\s+/gm, "")
    .replace(/\*\*|`/g, "")
    .replace(/^\|\s*|\s*\|$/gm, "")
    .replace(/\n{2,}/g, "\n")
    .trim();

function Hit({ h }: { h: KbHit }) {
  const where = h.context && h.context !== h.title ? h.context.replace(`${h.title} › `, "") : "";
  return (
    <li className="py-3">
      <p className="font-medium">{h.title}</p>
      <p className="text-[13px] text-rock-400">
        {where && `${where}, `}{tr("řádky")} {h.start_line} {tr("až")} {h.end_line}
      </p>
      <p className="mt-1 line-clamp-6 text-[13.5px] whitespace-pre-wrap text-chalk-dim">{plain(h.content)}</p>
    </li>
  );
}

export function Documents() {
  const { data, error, setData } = usePanel<KbData>({ op: "kb" }, 3000);
  const [adding, setAdding] = useState(false);
  const [query, setQuery] = useState("");
  const [hits, setHits] = useState<KbHit[] | null>(null);
  const [searching, setSearching] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const search = (e: FormEvent) => {
    e.preventDefault();
    if (!query.trim()) return setHits(null);
    setSearching(true);
    panel<{ hits: KbHit[] }>({ op: "kb_search", query })
      .then((r) => {
        setHits(r.hits);
        setNote(null);
      })
      .catch((e: Error) => setNote(e.message))
      .finally(() => setSearching(false));
  };
  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <div className="mx-auto max-w-[760px] px-4 pt-6 pb-12 min-[760px]:px-6">
        <div className="mb-5 flex items-end gap-4">
          <div className="min-w-0 flex-1">
            <h1 className="font-display text-2xl font-semibold">{tr("Dokumenty")}</h1>
            <p className="mt-1 text-chalk-dim">{tr("Golem v nich hledá, když se ho na něco zeptáš, a v odpovědi uvede, odkud to má.")}</p>
          </div>
          {data && !adding && (
            <button type="button" onClick={() => setAdding(true)} className="flex shrink-0 items-center gap-1.5 rounded-lg bg-glow px-3.5 py-1.5 font-medium text-rock-950 hover:brightness-110">
              <Icon name="plus" size={17} /> {tr("Přidat")}
            </button>
          )}
        </div>
        {(error || note) && <p className="mb-4 text-cinnabar">{error ?? note}</p>}
        {adding && <AddForm onData={setData} onCancel={() => setAdding(false)} />}
        {data?.import && <ImportState i={data.import} />}
        {data && data.total > 0 && (
          <form onSubmit={search} role="search" className="relative">
            <Icon name="search" size={17} className="absolute top-1/2 left-3 -translate-y-1/2 text-rock-400" />
            <input
              type="search"
              aria-label={tr("Hledat v dokumentech")}
              value={query}
              onChange={(e) => {
                setQuery(e.target.value);
                if (!e.target.value) setHits(null);
              }}
              placeholder={tr("Zeptej se dokumentů, třeba „jaká je výpovědní lhůta“")}
              className={`${field} pl-9`}
            />
          </form>
        )}
        {searching && <p className="mt-4 text-chalk-dim">{tr("Hledá se…")}</p>}
        {hits && !searching ? (
          <section className="mt-6">
            <h2 className="flex items-baseline gap-3 text-[15px] font-medium text-chalk-dim">
              {hits.length ? plural(hits.length, tr("nalezené místo"), tr("nalezená místa"), tr("nalezených míst")) : tr("Nic se nenašlo")}
              <button
                type="button"
                onClick={() => {
                  setHits(null);
                  setQuery("");
                }}
                className="rounded-md px-2 py-0.5 text-[13.5px] font-normal hover:bg-rock-800 hover:text-chalk"
              >
                {tr("Zpět na seznam")}
              </button>
            </h2>
            <ul className="divide-y divide-rock-700">
              {hits.map((h) => (
                <Hit key={h.id} h={h} />
              ))}
            </ul>
          </section>
        ) : (
          data && (
            <section className="mt-6">
              {data.total > 0 ? (
                <h2 className="text-[15px] font-medium text-chalk-dim">
                  {plural(data.total, tr("dokument"), tr("dokumenty"), tr("dokumentů"))}
                  {data.total > data.documents.length && tr(", tady je posledních {0}", data.documents.length)}
                </h2>
              ) : (
                !adding && <p className="text-chalk-dim">{tr("Zatím tu nic není. Přidej třeba složku se smlouvami nebo návod v PDF.")}</p>
              )}
              {data.missing > 0 && data.import?.state !== "running" && <p className="mt-1 text-[13px] text-rock-400">{tr("Část textu zatím jde najít jen podle přesných slov. Doplní se při nočním úklidu paměti.")}</p>}
              <ul className="divide-y divide-rock-700">
                {data.documents.map((d) => (
                  <Doc key={d.id} d={d} onData={setData} onError={setNote} />
                ))}
              </ul>
            </section>
          )
        )}
      </div>
    </div>
  );
}
