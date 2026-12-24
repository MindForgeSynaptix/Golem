import { useEffect, useState } from "react";
import { panel, usePanel, type Routine } from "../panels";
import { useGolem } from "../store";
import { MODES } from "./Composer";
import { Icon } from "./Icon";
import { Markdown } from "./Markdown";
import { LOCALE, tr } from "../i18n";

const DAYS = [tr("Po"), tr("Út"), tr("St"), tr("Čt"), tr("Pá"), tr("So"), tr("Ne")];
const DAY_NAMES = [tr("pondělí"), tr("úterý"), tr("středu"), tr("čtvrtek"), tr("pátek"), tr("sobotu"), tr("neděli")];
type Every = "day" | "week" | "hour" | "cron";
interface When {
  every: Every;
  time: string;
  /** 0 = pondělí */
  days: number[];
  cron: string;
}

const pad = (n: number) => String(n).padStart(2, "0");

/** Cron výraz ↔ volby formuláře; co se nedá vyjádřit volbami, zůstane jako výraz. */
export function toCron(w: When): string {
  const [h, m] = w.time.split(":").map(Number);
  if (w.every === "hour") return `${m || 0} * * * *`;
  if (w.every === "day") return `${m || 0} ${h || 0} * * *`;
  if (w.every === "week") return `${m || 0} ${h || 0} * * ${[...w.days].sort().map((d) => (d + 1) % 7).join(",") || "1"}`;
  return w.cron.trim();
}
export function fromCron(cron: string): When {
  const base: When = { every: "cron", time: "07:00", days: [0, 1, 2, 3, 4], cron };
  const m = /^(\d{1,2}) (\d{1,2}|\*) \* \* (\*|[0-7](?:[,-][0-7])*)$/.exec(cron.trim());
  if (!m) return base;
  const [, min, hour, dow] = m;
  if (hour === "*") return dow === "*" ? { ...base, every: "hour", time: `00:${pad(+min)}` } : base;
  const time = `${pad(+hour)}:${pad(+min)}`;
  if (dow === "*") return { ...base, every: "day", time };
  const days = new Set<number>();
  for (const part of dow.split(",")) {
    const [a, b] = part.split("-").map(Number);
    for (let d = a; d <= (b ?? a); d++) days.add((d + 6) % 7);
  }
  return { ...base, every: "week", time, days: [...days].sort() };
}
export function describe(cron: string): string {
  const w = fromCron(cron);
  if (w.every === "hour") return tr("každou hodinu v :{0}", w.time.slice(3));
  const t = w.time.replace(/^0/, "");
  if (w.every === "day") return tr("každý den v {0}", t);
  if (w.every === "week") {
    if (w.days.join() === "0,1,2,3,4") return tr("v pracovní dny v {0}", t);
    if (w.days.join() === "5,6") return tr("o víkendu v {0}", t);
    return tr("každé {0} v {1}", w.days.map((d) => DAY_NAMES[d]).join(", "), t);
  }
  return tr("podle výrazu {0}", cron);
}

const at = (iso: string) =>
  new Date(iso).toLocaleString(LOCALE, { weekday: "short", day: "numeric", month: "numeric", hour: "2-digit", minute: "2-digit" });

const RESULT: Record<string, [string, string]> = {
  ok: [tr("proběhla v pořádku"), "text-moss"],
  incomplete: [tr("nedokončila úkol"), "text-brass"],
  failed: [tr("selhala"), "text-cinnabar"],
  timeout: [tr("nestihla časový limit"), "text-cinnabar"],
};

const field = "w-full rounded-lg border border-rock-600 bg-rock-900 px-3 py-1.5 placeholder:text-rock-500";

function Editor({ routine, onDone, onCancel }: { routine: Routine | null; onDone: (list: Routine[]) => void; onCancel: () => void }) {
  const { projects, project } = useGolem();
  const [name, setName] = useState(routine?.name ?? "");
  const [prompt, setPrompt] = useState(routine?.prompt ?? "");
  const [where, setWhere] = useState(routine?.project ?? project ?? projects[0]?.path ?? "");
  const [mode, setMode] = useState(routine?.mode ?? "ask");
  const [when, setWhen] = useState<When>(() => fromCron(routine?.schedule ?? "0 7 * * *"));
  const [next, setNext] = useState<{ next?: string[]; invalid?: string } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const schedule = toCron(when);

  useEffect(() => {
    const t = setTimeout(() => {
      panel<{ next?: string[]; invalid?: string }>({ op: "routine_preview", schedule })
        .then(setNext)
        .catch(() => setNext(null));
    }, 200);
    return () => clearTimeout(t);
  }, [schedule]);

  const save = () => {
    setSaving(true);
    panel<{ routines: Routine[] }>({ op: "routine_save", id: routine?.id, name, schedule, prompt, project: where, mode })
      .then((r) => onDone(r.routines))
      .catch((e: Error) => setError(e.message))
      .finally(() => setSaving(false));
  };

  return (
    <form
      className="unfold space-y-5 rounded-2xl border border-rock-700 bg-rock-850 p-5"
      onSubmit={(e) => {
        e.preventDefault();
        save();
      }}
    >
      <label className="block">
        <span className="mb-1 block text-chalk-dim">{tr("Co má Golem udělat")}</span>
        <textarea
          autoFocus
          required
          rows={3}
          value={prompt}
          onChange={(e) => setPrompt(e.target.value)}
          placeholder={tr("Projdi změny za včerejšek a napiš krátký souhrn")}
          className={`${field} resize-y`}
        />
      </label>
      <div className="grid gap-4 min-[620px]:grid-cols-2">
        <label className="block">
          <span className="mb-1 block text-chalk-dim">{tr("Název")}</span>
          <input value={name} onChange={(e) => setName(e.target.value)} placeholder={tr("Ranní souhrn")} maxLength={80} className={field} />
        </label>
        <label className="block">
          <span className="mb-1 block text-chalk-dim">{tr("Projekt")}</span>
          <select value={where} onChange={(e) => setWhere(e.target.value)} required className={field}>
            {!projects.some((p) => p.path === where) && where && <option value={where}>{where}</option>}
            {projects.map((p) => (
              <option key={p.path} value={p.path}>
                {p.name}
              </option>
            ))}
          </select>
        </label>
      </div>
      <fieldset>
        <legend className="mb-1 text-chalk-dim">{tr("Kdy")}</legend>
        <div className="flex flex-wrap items-center gap-2">
          <div className="flex rounded-lg border border-rock-600 p-0.5">
            {(
              [
                ["day", tr("Denně")],
                ["week", tr("Ve vybrané dny")],
                ["hour", tr("Každou hodinu")],
                ["cron", tr("Vlastní")],
              ] as [Every, string][]
            ).map(([id, label]) => (
              <button
                key={id}
                type="button"
                aria-pressed={when.every === id}
                onClick={() => setWhen({ ...when, every: id, cron: toCron(when) })}
                className={`rounded-md px-2.5 py-1 text-[13.5px] ${when.every === id ? "bg-rock-700 text-chalk" : "text-chalk-dim hover:text-chalk"}`}
              >
                {label}
              </button>
            ))}
          </div>
          {(when.every === "day" || when.every === "week") && (
            <input type="time" required value={when.time} onChange={(e) => setWhen({ ...when, time: e.target.value })} aria-label={tr("Čas spuštění")} className="rounded-lg border border-rock-600 bg-rock-900 px-2.5 py-1" />
          )}
          {when.every === "cron" && (
            <input value={when.cron} onChange={(e) => setWhen({ ...when, cron: e.target.value })} aria-label={tr("Cron výraz")} placeholder="30 8 * * 1-5" className="w-44 rounded-lg border border-rock-600 bg-rock-900 px-2.5 py-1 font-mono text-[13px]" />
          )}
          {when.every === "week" && (
            <div className="flex gap-1">
              {DAYS.map((d, i) => {
                const on = when.days.includes(i);
                return (
                  <button
                    key={d}
                    type="button"
                    aria-pressed={on}
                    aria-label={DAY_NAMES[i]}
                    onClick={() => setWhen({ ...when, days: on ? when.days.filter((x) => x !== i) : [...when.days, i].sort() })}
                    className={`h-8 w-8 rounded-full text-[12.5px] ${on ? "bg-glow-dim text-chalk" : "bg-rock-800 text-chalk-dim hover:bg-rock-700"}`}
                  >
                    {d}
                  </button>
                );
              })}
            </div>
          )}
        </div>
        <p className={`mt-2 text-[13px] ${next?.invalid ? "text-cinnabar" : "text-rock-400"}`}>
          {next?.invalid ? tr("Tomuhle výrazu Golem nerozumí.") : next?.next?.length ? tr("Nejbližší spuštění: {0}", next.next.map(at).join(", ")) : "\u00a0"}
        </p>
      </fieldset>
      <label className="block">
        <span className="mb-1 block text-chalk-dim">{tr("Co smí bez dozoru")}</span>
        <select value={mode} onChange={(e) => setMode(e.target.value)} className={field}>
          {MODES.map((m) => (
            <option key={m.id} value={m.id}>
              {m.id === "ask" ? tr("Jen to, co nepotřebuje souhlas") : m.id === "accept-edits" ? tr("Navíc měnit soubory projektu") : m.id === "plan" ? tr("Nic neměnit, jen navrhnout") : tr("Vše, co pravidla výslovně nezakazují")}
            </option>
          ))}
        </select>
        <span className="mt-1 block text-[13px] text-rock-400">{tr("U rutiny není, kdo by souhlasil, takže akce, na které by se Golem ptal, se zamítnou.")}</span>
      </label>
      {error && (
        <p role="alert" className="text-cinnabar">
          {error}
        </p>
      )}
      <div className="flex gap-2">
        <button type="submit" disabled={saving || !prompt.trim() || !where || !!next?.invalid} className="rounded-lg bg-glow px-4 py-1.5 font-medium text-rock-950 hover:brightness-110 disabled:opacity-40">
          {routine ? tr("Uložit změny") : tr("Vytvořit rutinu")}
        </button>
        <button type="button" onClick={onCancel} className="rounded-lg px-4 py-1.5 text-chalk-dim hover:bg-rock-800">
          {tr("Zrušit")}
        </button>
      </div>
    </form>
  );
}

function Row({ r, onEdit, onList }: { r: Routine; onEdit: () => void; onList: (l: Routine[]) => void }) {
  const [result, setResult] = useState<string | null | undefined>(undefined);
  const [sure, setSure] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const act = (request: { op: string; [k: string]: unknown }, done?: string) =>
    panel<{ routines: Routine[] }>(request)
      .then((x) => {
        onList(x.routines);
        setNote(done ?? null);
      })
      .catch((e: Error) => setNote(e.message));
  const last = r.last_status ? (RESULT[r.last_status] ?? [r.last_status, "text-chalk-dim"]) : null;
  const now = r.active && !!r.next_run && Date.parse(r.next_run) <= Date.now();
  const projectName = r.project.split(/[\\/]/).filter(Boolean).pop();
  return (
    <li className="py-4">
      <div className="flex items-start gap-4">
        <button
          type="button"
          role="switch"
          aria-checked={r.active}
          aria-label={r.active ? tr("Pozastavit rutinu") : tr("Zapnout rutinu")}
          title={r.active ? tr("Pozastavit") : tr("Zapnout")}
          onClick={() => act({ op: "routine_state", id: r.id, active: !r.active })}
          className={`mt-1 h-[22px] w-[38px] shrink-0 rounded-full p-[3px] transition-colors ${r.active ? "bg-glow" : "bg-rock-600"}`}
        >
          <span className={`block h-4 w-4 rounded-full bg-rock-950 transition-transform ${r.active ? "translate-x-4" : ""}`} />
        </button>
        <div className="min-w-0 flex-1">
          <h3 className={`font-medium ${r.active ? "" : "text-chalk-dim"}`}>{r.name || r.prompt.split("\n")[0]}</h3>
          <p className="text-[13.5px] text-chalk-dim">
            {describe(r.schedule)}{tr(", projekt")} {projectName}
          </p>
          {r.name && <p className="mt-1 line-clamp-2 text-[13.5px] text-rock-400">{r.prompt}</p>}
          <p className="mt-1 text-[13px] text-rock-400">
            {now ? <span className="text-glow">{tr("Právě je na řadě.")} </span> : r.active && r.next_run ? tr("Příště {0}. ", at(r.next_run)) : tr("Pozastavená. ")}
            {r.last_run && last && (
              <>
                {tr("Naposledy")} {at(r.last_run)} <span className={last[1]}>{last[0]}</span>.
              </>
            )}
          </p>
          {note && <p className="mt-1 text-[13px] text-glow">{note}</p>}
          <div className="mt-2 flex flex-wrap gap-1 text-[13.5px] text-chalk-dim *:rounded-md *:px-2 *:py-0.5">
            <button type="button" disabled={!r.active} onClick={() => act({ op: "routine_run", id: r.id }, tr("Spustí se do půl minuty, výsledek přijde jako upozornění."))} className="-ml-2 hover:bg-rock-800 hover:text-chalk disabled:opacity-40">
              {tr("Spustit teď")}
            </button>
            {r.last_run && (
              <button
                type="button"
                aria-expanded={result !== undefined}
                onClick={() =>
                  result !== undefined
                    ? setResult(undefined)
                    : panel<{ text: string | null }>({ op: "routine_result", id: r.id })
                        .then((x) => setResult(x.text))
                        .catch((e: Error) => setNote(e.message))
                }
                className="hover:bg-rock-800 hover:text-chalk"
              >
                {result !== undefined ? tr("Skrýt výsledek") : tr("Poslední výsledek")}
              </button>
            )}
            <button type="button" onClick={onEdit} className="hover:bg-rock-800 hover:text-chalk">
              {tr("Upravit")}
            </button>
            <button type="button" onClick={() => (sure ? act({ op: "routine_delete", id: r.id }) : setSure(true))} onBlur={() => setSure(false)} className={`hover:bg-rock-800 ${sure ? "text-cinnabar" : "hover:text-cinnabar"}`}>
              {sure ? tr("Opravdu smazat?") : tr("Smazat")}
            </button>
          </div>
          {result !== undefined && (
            <div className="unfold mt-2 max-h-96 overflow-y-auto rounded-xl border border-rock-700 bg-rock-850 p-4">{result ? <Markdown text={result} /> : <p className="text-rock-400">{tr("Výsledek se nedochoval.")}</p>}</div>
          )}
        </div>
      </div>
    </li>
  );
}

export function Routines() {
  const { data, error, setData } = usePanel<{ routines: Routine[]; scheduler: boolean }>({ op: "routines" }, 10000);
  const [editing, setEditing] = useState<Routine | "new" | null>(null);
  const list = data?.routines ?? [];
  const put = (routines: Routine[]) => data && setData({ ...data, routines });
  const showForm = editing !== null || (data !== null && list.length === 0);
  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <div className="mx-auto max-w-[760px] px-4 pt-6 pb-12 min-[760px]:px-6">
        <div className="mb-5 flex items-end gap-4">
          <div className="min-w-0 flex-1">
            <h1 className="font-display text-2xl font-semibold">{tr("Rutiny")}</h1>
            <p className="mt-1 text-chalk-dim">{tr("Úkoly, které Golem dělá sám v daný čas. Musí přitom běžet démon.")}</p>
          </div>
          {!showForm && (
            <button type="button" onClick={() => setEditing("new")} className="flex items-center gap-1.5 rounded-lg bg-glow px-3.5 py-1.5 font-medium text-rock-950 hover:brightness-110">
              <Icon name="plus" size={17} /> {tr("Nová rutina")}
            </button>
          )}
        </div>
        {error && <p className="mb-4 text-cinnabar">{error}</p>}
        {data && !data.scheduler && <p className="mb-4 text-brass">{tr("Rutiny jsou v Nastavení vypnuté, samy se nespustí.")}</p>}
        {showForm && (
          <Editor
            key={editing && editing !== "new" ? editing.id : "new"}
            routine={editing && editing !== "new" ? editing : null}
            onDone={(l) => {
              put(l);
              setEditing(null);
            }}
            onCancel={() => (list.length ? setEditing(null) : useGolem.getState().setView("chat"))}
          />
        )}
        <ul className="mt-2 divide-y divide-rock-700">
          {list
            .filter((r) => editing === null || editing === "new" || r.id !== editing.id)
            .map((r) => (
              <Row key={r.id} r={r} onEdit={() => setEditing(r)} onList={put} />
            ))}
        </ul>
      </div>
    </div>
  );
}
