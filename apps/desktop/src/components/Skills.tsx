import { useState } from "react";
import { panel, usePanel, type Gap, type SkillInfo, type SkillsData } from "../panels";
import { useGolem } from "../store";
import { Icon } from "./Icon";
import { Markdown } from "./Markdown";

const pct = (v: number) => Math.round(v * 100);
const day = (iso: string) => new Date(iso).toLocaleDateString("cs-CZ", { day: "numeric", month: "numeric" });
const ORIGIN: Record<string, string> = { ctx2skill: "Naučená z podkladů", trace2skill: "Naučená z vlastní práce", human: "Napsaná ručně" };
const GAP: Record<Gap["kind"], string> = { kb: "v dokumentech nic nenašel", web: "opakovaně hledal na webu", skill: "taková dovednost chybí" };
const field = "w-full rounded-lg border border-rock-600 bg-rock-900 px-3 py-2 placeholder:text-rock-400 focus-visible:outline-2 focus-visible:outline-glow";
/** Popis je psaný pro model anglicky s českým dovětkem „CZ: …“; člověku stačí ten dovětek. */
const about = (d: string) => {
  const cz = d.split(/\bCZ:\s*/)[1]?.trim();
  return cz ? cz.charAt(0).toUpperCase() + cz.slice(1) : d;
};
const times = (n: number) => `${n}×`;

/** Úspěšnost s dovedností a bez ní na stejných úlohách. */
function Effect({ ab }: { ab: NonNullable<SkillInfo["ab"]> }) {
  if (!ab.tasks) return <p className="text-[13px] text-brass">Přínos zatím není změřený.</p>;
  const helps = ab.ci[0] > 0;
  const row = (label: string, n: number, fill: string) => (
    <>
      <span className="text-chalk-dim">{label}</span>
      <span className="h-2 overflow-hidden rounded-full bg-rock-700">
        <span className={`block h-full rounded-full ${fill}`} style={{ width: `${pct(n / ab.tasks)}%` }} />
      </span>
      <span className="text-right tabular-nums">{pct(n / ab.tasks)} %</span>
    </>
  );
  return (
    <div className="mt-2 max-w-[440px] text-[13px]">
      <div className="grid grid-cols-[auto_1fr_3rem] items-center gap-x-3 gap-y-1">
        {row("S dovedností", ab.with_skill, "bg-glow")}
        {row("Bez ní", ab.without, "bg-rock-500")}
      </div>
      <p className={`mt-1 ${helps ? "text-rock-400" : "text-brass"}`}>
        {helps
          ? `Správně vyřešené úlohy z ${ab.tasks}. Zlepšení je aspoň o ${pct(ab.ci[0])} p. b.`
          : `Správně vyřešené úlohy z ${ab.tasks}. Rozdíl může být náhoda.`}
      </p>
    </div>
  );
}

function Learn({ start, onDone, onCancel }: { start: string; onDone: (d: SkillsData) => void; onCancel: () => void }) {
  const [topic, setTopic] = useState(start);
  const [name, setName] = useState("");
  const [sources, setSources] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // jméno složky se navrhne z tématu, dokud ho uživatel nepřepíše
  const slug = (t: string) => t.normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 40).replace(/-+$/, "");
  const list = sources.split("\n").map((s) => s.trim().replace(/^"|"$/g, "")).filter(Boolean);
  return (
    <form
      className="unfold space-y-5 rounded-2xl border border-rock-700 bg-rock-850 p-5"
      onSubmit={(e) => {
        e.preventDefault();
        setBusy(true);
        panel<SkillsData>({ op: "skill_learn", name: name || slug(topic), topic, sources: list })
          .then(onDone)
          .catch((e: Error) => setError(e.message))
          .finally(() => setBusy(false));
      }}
    >
      <div className="grid gap-4 min-[620px]:grid-cols-[1fr_14rem]">
        <label className="block">
          <span className="mb-1 block text-chalk-dim">Co se má Golem naučit</span>
          <input autoFocus required value={topic} onChange={(e) => setTopic(e.target.value)} placeholder="Server llama.cpp a jeho API" maxLength={120} className={field} />
        </label>
        <label className="block">
          <span className="mb-1 block text-chalk-dim">Jméno</span>
          <input value={name} onChange={(e) => setName(slug(e.target.value) + (/[\s-]$/.test(e.target.value) ? "-" : ""))} placeholder={slug(topic) || "llama-server"} className={field} />
        </label>
      </div>
      <label className="block">
        <span className="mb-1 block text-chalk-dim">Podklady, každý na svém řádku</span>
        <textarea required rows={3} value={sources} onChange={(e) => setSources(e.target.value)} placeholder={"D:\\dokumentace\\navod.pdf\nhttps://example.com/docs"} className={`${field} resize-y`} />
        <span className="mt-1 block text-[13px] text-rock-400">Soubory (i PDF a Word), složky nebo webové stránky.</span>
      </label>
      <p className="text-[13.5px] text-chalk-dim">Golem si z podkladů vytvoří úlohy, učí se na nich a nakonec změří, jestli mu dovednost pomáhá. Trvá to desítky minut a odpovědi v chatu budou zatím pomalejší.</p>
      {error && (
        <p role="alert" className="text-cinnabar">
          {error}
        </p>
      )}
      <div className="flex gap-2">
        <button type="submit" disabled={busy || !topic.trim() || !list.length} className="rounded-lg bg-glow px-4 py-1.5 font-medium text-rock-950 hover:brightness-110 disabled:opacity-40">
          {busy ? "Čtu podklady…" : "Začít učení"}
        </button>
        <button type="button" onClick={onCancel} className="rounded-lg px-4 py-1.5 text-chalk-dim hover:bg-rock-800">
          Zrušit
        </button>
      </div>
    </form>
  );
}

function Job({ job, onData }: { job: NonNullable<SkillsData["job"]>; onData: (d: SkillsData) => void }) {
  const running = job.state === "running";
  const last = job.log[job.log.length - 1];
  return (
    <section aria-live="polite" className="mb-6 rounded-2xl border border-rock-700 bg-rock-850 p-5">
      <div className="flex items-center gap-3">
        <span aria-hidden className={`h-2 w-2 shrink-0 rounded-full ${running ? "animate-pulse bg-glow" : job.state === "failed" ? "bg-cinnabar" : "bg-rock-500"}`} />
        <h2 className="min-w-0 flex-1 truncate font-medium">
          {running ? "Učí se" : job.state === "failed" ? "Učení se nepovedlo" : job.state === "stopped" ? "Učení zastaveno" : "Učení skončilo"}: {job.topic}
        </h2>
        {running && (
          <button type="button" onClick={() => panel<SkillsData>({ op: "skill_learn_stop" }).then(onData)} className="rounded-lg px-3 py-1 text-chalk-dim hover:bg-rock-800 hover:text-cinnabar">
            Zastavit
          </button>
        )}
      </div>
      {last && <p className={`mt-1 pl-5 text-[13.5px] ${job.state === "failed" ? "text-cinnabar" : "text-chalk-dim"}`}>{last}</p>}
      {job.log.length > 1 && (
        <details className="mt-1 pl-5 text-[13px] text-rock-400">
          <summary className="cursor-pointer hover:text-chalk">Průběh</summary>
          <ol className="mt-1 space-y-0.5">
            {job.log.slice(0, -1).map((l, i) => (
              <li key={i}>{l}</li>
            ))}
          </ol>
        </details>
      )}
    </section>
  );
}

function Row({ s, project, onData }: { s: SkillInfo; project: string | null; onData: (d: SkillsData) => void }) {
  const [body, setBody] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [sure, setSure] = useState<"approve" | "retire" | null>(null);
  const waiting = s.state === "waiting";
  const learned = s.origin !== "human" && s.state !== "external";
  const helps = !!s.ab && s.ab.ci[0] > 0;
  const act = (request: { op: string; [k: string]: unknown }) => {
    setSure(null);
    panel<SkillsData>({ ...request, name: s.name, project }).then(onData).catch((e: Error) => setError(e.message));
  };
  const open = () =>
    body !== null
      ? setBody(null)
      : panel<{ body: string }>({ op: "skill_detail", name: s.name, project })
          .then((d) => setBody(d.body))
          .catch((e: Error) => setError(e.message));
  return (
    <li className="py-4">
      <h3 className="font-medium">{s.name}</h3>
      <p title={s.description} className="text-[13.5px] text-chalk-dim">
        {about(s.description)}
      </p>
      {learned && s.ab && <Effect ab={s.ab} />}
      <p className="mt-1 text-[13px] text-rock-400">
        {s.state !== "external" && `${ORIGIN[s.origin] ?? s.origin}${learned ? `, verze ${s.version}` : ""}. `}
        {s.usage.count > 0 ? `Použitá ${times(s.usage.count)}, naposledy ${day(s.usage.last!)}` : waiting ? "" : "Zatím nepoužitá."}
      </p>
      {s.blocked.length > 0 && <p className="mt-1 text-[13px] text-cinnabar">Schválit nejde: {s.blocked.join(", ")}.</p>}
      {error && <p className="mt-1 text-[13px] text-cinnabar">{error}</p>}
      <div className="mt-2 flex flex-wrap items-center gap-1 text-[13.5px] text-chalk-dim *:rounded-md *:px-2 *:py-0.5">
        {waiting && !s.blocked.length && (
          <button
            type="button"
            onClick={() => (helps || sure === "approve" ? act({ op: "skill_approve", force: !helps }) : setSure("approve"))}
            onBlur={() => setSure(null)}
            className={helps ? "mr-1 bg-glow font-medium text-rock-950 hover:brightness-110" : `-ml-2 hover:bg-rock-800 ${sure === "approve" ? "text-brass" : "hover:text-chalk"}`}
          >
            {sure === "approve" ? "Schválit i bez doloženého přínosu?" : "Schválit"}
          </button>
        )}
        <button type="button" aria-expanded={body !== null} onClick={open} className={`hover:bg-rock-800 hover:text-chalk ${waiting && !s.blocked.length ? "" : "-ml-2"}`}>
          {body !== null ? "Skrýt obsah" : "Přečíst"}
        </button>
        {learned && (
          <button type="button" onClick={() => (sure === "retire" ? act({ op: "skill_retire" }) : setSure("retire"))} onBlur={() => setSure(null)} className={`hover:bg-rock-800 ${sure === "retire" ? "text-cinnabar" : "hover:text-cinnabar"}`}>
            {sure === "retire" ? (waiting ? "Opravdu zahodit?" : "Opravdu vyřadit?") : waiting ? "Zahodit" : "Vyřadit"}
          </button>
        )}
      </div>
      {body !== null && (
        <div className="unfold mt-2 max-h-[28rem] overflow-y-auto rounded-xl border border-rock-700 bg-rock-850 p-4">
          <Markdown text={body} />
        </div>
      )}
    </li>
  );
}

export function Skills() {
  const project = useGolem((s) => s.session?.project ?? s.project);
  const { data, error, setData } = usePanel<SkillsData>({ op: "skills", project }, 5000);
  const [form, setForm] = useState<string | null>(null);
  const groups: [SkillInfo["state"], string][] = [
    ["waiting", "Čekají na schválení"],
    ["active", "Golem používá"],
    ["external", "Ze sdílené knihovny"],
  ];
  const learning = data?.job?.state === "running";
  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <div className="mx-auto max-w-[760px] px-4 pt-6 pb-12 min-[760px]:px-6">
        <div className="mb-5 flex items-end gap-4">
          <div className="min-w-0 flex-1">
            <h1 className="font-display text-2xl font-semibold">Dovednosti</h1>
            <p className="mt-1 text-chalk-dim">Postupy, které si Golem načte, když se hodí k úkolu. Nové se umí naučit z dokumentace.</p>
          </div>
          {form === null && !learning && (
            <button type="button" onClick={() => setForm("")} className="flex shrink-0 items-center gap-1.5 rounded-lg bg-glow px-3.5 py-1.5 font-medium text-rock-950 hover:brightness-110">
              <Icon name="plus" size={17} /> Naučit novou
            </button>
          )}
        </div>
        {error && <p className="mb-4 text-cinnabar">{error}</p>}
        {data?.job && <Job job={data.job} onData={setData} />}
        {form !== null && (
          <Learn
            key={form}
            start={form}
            onDone={(d) => {
              setData(d);
              setForm(null);
            }}
            onCancel={() => setForm(null)}
          />
        )}
        {data &&
          groups.map(([state, title]) => {
            const rows = data.skills.filter((s) => s.state === state);
            if (!rows.length) return null;
            return (
              <section key={state} className="mt-7">
                <h2 className="text-[15px] font-medium text-chalk-dim">{title}</h2>
                <ul className="divide-y divide-rock-700">
                  {rows.map((s) => (
                    <Row key={state + s.name} s={s} project={project} onData={setData} />
                  ))}
                </ul>
              </section>
            );
          })}
        {data && data.gaps.length > 0 && (
          <section className="mt-7">
            <h2 className="text-[15px] font-medium text-chalk-dim">Co Golem za poslední měsíc neuměl</h2>
            <ul className="mt-2 space-y-1">
              {data.gaps.map((g) => (
                <li key={g.kind + g.topic} className="flex items-baseline gap-3 rounded-lg px-2 py-1 hover:bg-rock-800">
                  <span className="min-w-0 flex-1">
                    <span className="break-words">{g.topic}</span>
                    <span className="block text-[13px] text-rock-400">
                      {times(g.count)} {GAP[g.kind]}, naposledy {day(g.last)}
                    </span>
                  </span>
                  {!learning && (
                    <button type="button" onClick={() => setForm(g.topic)} className="shrink-0 rounded-md px-2 py-0.5 text-[13.5px] text-chalk-dim hover:bg-rock-700 hover:text-chalk">
                      Naučit
                    </button>
                  )}
                </li>
              ))}
            </ul>
          </section>
        )}
      </div>
    </div>
  );
}
