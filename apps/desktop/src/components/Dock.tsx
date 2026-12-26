import { useMemo, useState, type ReactNode } from "react";
import { mediaUrl } from "../connection";
import { panel, usePanel, type Connector, type Connectors, type ContextInfo, type FileChange, type MediaItem, type Processes } from "../panels";
import { useGolem, type DockPanel } from "../store";
import { BrowserView } from "./BrowserView";
import { DiffLines } from "./Diff";
import { Icon, type IconName } from "./Icon";
import { Lightbox } from "./Lightbox";
import { SubagentList } from "./Subagent";
import { LOCALE, td, tr } from "../i18n";

export const PANELS: { id: DockPanel; label: string; icon: IconName }[] = [
  { id: "plan", label: tr("Postup"), icon: "list" },
  { id: "changes", label: tr("Změny"), icon: "diff" },
  { id: "processes", label: tr("Procesy v pozadí"), icon: "activity" },
  { id: "context", label: tr("Kontext"), icon: "layers" },
  { id: "connectors", label: tr("Konektory"), icon: "plug" },
  { id: "images", label: tr("Média"), icon: "image" },
  { id: "browser", label: tr("Prohlížeč"), icon: "globe" },
];

const nf = (v: number) => v.toLocaleString(LOCALE);
export const kilo = (n: number) => (n >= 1000 ? `${(n / 1000).toLocaleString(LOCALE, { maximumFractionDigits: n >= 10000 ? 0 : 1 })} ${tr("tis.")}` : String(n));

export function duration(s: number) {
  if (s < 60) return `${Math.round(s)} s`;
  if (s < 3600) return `${Math.floor(s / 60)} min`;
  return `${Math.floor(s / 3600)} h ${Math.floor((s % 3600) / 60)} min`;
}

/** Tlačítka panelů v horní liště: každé skryje nebo zobrazí svůj panel. */
export function DockButtons() {
  const { dock, toggleDock } = useGolem();
  const jobs = useGolem((s) => (s.running ? 1 : 0));
  return (
    <div role="group" aria-label={tr("Panely")} className="flex shrink-0 items-center gap-0.5">
      {PANELS.map((p) => {
        const on = dock.includes(p.id);
        return (
          <button
            key={p.id}
            type="button"
            onClick={() => toggleDock(p.id)}
            aria-pressed={on}
            aria-label={p.label}
            title={`${on ? tr("Skrýt") : tr("Zobrazit")}: ${p.label}`}
            className={`relative flex items-center gap-1.5 rounded-lg px-2 py-1.5 text-[13px] ${on ? "bg-rock-700 text-chalk" : "text-rock-400 hover:bg-rock-800 hover:text-chalk"}`}
          >
            <Icon name={p.icon} size={17} className={on ? "text-glow" : ""} />
            <span className="hidden @min-[860px]:inline">{p.label}</span>
            {p.id === "processes" && jobs > 0 && <span className="absolute top-1 right-1 h-1.5 w-1.5 rounded-full bg-glow @min-[860px]:hidden" />}
          </button>
        );
      })}
    </div>
  );
}

function Card({ id, action, children }: { id: DockPanel; action?: ReactNode; children: ReactNode }) {
  const toggleDock = useGolem((s) => s.toggleDock);
  const def = PANELS.find((p) => p.id === id)!;
  return (
    <section aria-label={def.label} className="slide-in overflow-hidden rounded-xl border border-rock-700 bg-rock-850">
      <header className="flex items-center gap-2 py-2 pr-2 pl-3.5">
        <h2 className="min-w-0 flex-1 truncate font-medium">{def.label}</h2>
        {action}
        <button type="button" onClick={() => toggleDock(id)} aria-label={tr("Skrýt panel {0}", def.label)} className="rounded-md p-1 text-rock-500 hover:bg-rock-800 hover:text-chalk">
          <Icon name="close" size={15} />
        </button>
      </header>
      <div className="px-3.5 pb-3.5 text-[13.5px]">{children}</div>
    </section>
  );
}

const Quiet = ({ children }: { children: ReactNode }) => <p className="text-rock-400">{children}</p>;

/** Kroky, které si agent vede nástrojem `todo` (poslední stav v chatu). */
function PlanPanel() {
  const items = useGolem((s) => s.items);
  const steps = useMemo(() => {
    for (let i = items.length - 1; i >= 0; i--) {
      const t = items[i];
      if (t.kind !== "turn") continue;
      for (let k = t.steps.length - 1; k >= 0; k--) {
        const s = t.steps[k];
        const list = s.kind === "tool" && s.tool === "todo" && !s.agent ? (s.args as { items?: { text: string; status: string }[] })?.items : null;
        if (Array.isArray(list)) return list;
      }
    }
    return [];
  }, [items]);
  const done = steps.filter((s) => s.status === "done").length;
  return (
    <Card id="plan" action={steps.length > 0 && <span className="text-[13px] text-rock-400">{`${done} z ${steps.length}`}</span>}>
      {steps.length === 0 ? (
        <Quiet>{tr("U delšího úkolu si sem Golem zapíše kroky a bude je odškrtávat.")}</Quiet>
      ) : (
        <ol className="space-y-1.5">
          {steps.map((s, i) => (
            <li key={i} className={`flex gap-2.5 ${s.status === "done" || s.status === "cancelled" ? "text-rock-400" : ""}`}>
              <span className="mt-[3px] flex h-4 w-4 shrink-0 items-center justify-center">
                {s.status === "done" ? (
                  <Icon name="check" size={16} className="text-moss" />
                ) : s.status === "in_progress" ? (
                  <span className="node running static! bg-glow" />
                ) : (
                  <span className="h-2.5 w-2.5 rounded-full border-[1.5px] border-rock-500" />
                )}
              </span>
              <span className={s.status === "cancelled" ? "line-through" : s.status === "in_progress" ? "text-chalk" : ""}>{s.text}</span>
            </li>
          ))}
        </ol>
      )}
    </Card>
  );
}

const CHANGE: Record<FileChange["state"], string> = { added: tr("nový"), modified: "", deleted: tr("smazaný") };

function ChangedFile({ f }: { f: FileChange }) {
  const [open, setOpen] = useState(false);
  const cut = f.path.lastIndexOf("/") + 1;
  return (
    <li>
      <button type="button" onClick={() => setOpen(!open)} aria-expanded={open} title={f.path} className="-mx-1.5 flex w-[calc(100%+0.75rem)] items-baseline gap-2 rounded-md px-1.5 py-1 text-left hover:bg-rock-800">
        <span className="shrink-0 truncate">{f.path.slice(cut)}</span>
        <span className="min-w-0 flex-1 truncate text-[12.5px] text-rock-400">{f.path.slice(0, cut).replace(/\/$/, "")}</span>
        {CHANGE[f.state] && <span className="shrink-0 text-[12.5px] text-rock-400">{CHANGE[f.state]}</span>}
        {f.added !== undefined && (
          <span className="shrink-0 text-[12.5px] tabular-nums">
            <span className="text-moss">+{f.added}</span> <span className="text-cinnabar">−{f.removed}</span>
          </span>
        )}
      </button>
      {open && (
        <div className="unfold mt-1 mb-2 max-h-96 overflow-auto rounded-lg bg-rock-950 font-mono text-[12px]">
          {f.lines ? <DiffLines rows={f.lines} /> : <p className="p-2.5 font-sans text-rock-400">{tr("Obsah nejde ukázat:")} {f.note}</p>}
          {f.cut && <p className="px-3 pb-2 font-sans text-rock-400">{tr("Zbytek změn je moc dlouhý.")}</p>}
        </div>
      )}
    </li>
  );
}

/** Soubory, které Golem v tomto chatu změnil, proti stavu před chatem. */
function ChangesPanel() {
  const id = useGolem((s) => s.session?.id);
  const working = useGolem((s) => s.running !== null && s.running === s.session?.id);
  const { data, error } = usePanel<{ files: FileChange[]; busy?: boolean }>(id && !working ? { op: "changes", session_id: id } : null, 0, [working]);
  // jiný chat: dokud nepřijde odpověď, neukazovat cizí soubory
  const files = data?.files ?? [];
  return (
    <Card id="changes" action={files.length > 0 && <span className="text-[13px] text-rock-400">{files.length}</span>}>
      {error && <p className="mb-2 text-cinnabar">{error}</p>}
      {working && <Quiet>{tr("Golem pracuje, změny se doplní po dokončení.")}</Quiet>}
      {!working && !files.length && <Quiet>{tr("Golem v tomto chatu zatím nezměnil žádný soubor. Změny z příkazů se tu nesledují.")}</Quiet>}
      {files.length > 0 && (
        <ul>
          {files.map((f) => (
            <ChangedFile key={f.path} f={f} />
          ))}
        </ul>
      )}
    </Card>
  );
}

const LEASE: Record<string, string> = {
  diffusion: tr("kreslí obrázek"),
  music: tr("skládá hudbu"),
  sfx: tr("tvoří zvuk"),
  stt_gpu: tr("přepisuje řeč"),
  train_local: tr("trénuje model"),
};

function ProcessesPanel() {
  const { data, error, reload } = usePanel<Processes>({ op: "processes" }, 2500);
  const { monitor, running, session, setView, openSession, sessions } = useGolem();
  const [open, setOpen] = useState<string | null>(null);
  const g = monitor?.gpus[0];
  const titleOf = (id: string) => {
    for (const [project, list] of Object.entries(sessions)) {
      const s = list.find((x) => x.id === id);
      if (s) return { title: s.title ?? tr("Bez názvu"), project };
    }
    return null;
  };
  const run = running ? titleOf(running) : null;
  const nothing = data && !running && !data.shell.length && !data.agents.length && !data.gpu?.lease;
  return (
    <Card id="processes">
      {error && <p className="mb-2 text-cinnabar">{error}</p>}
      {nothing && <Quiet>{tr("Na pozadí teď nic neběží.")}</Quiet>}
      <ul className="space-y-1">
        {running && (
          <li className="flex items-center gap-2.5 py-0.5">
            <span className="node running static! shrink-0 bg-glow" />
            <span className="min-w-0 flex-1 truncate">{running === session?.id ? tr("Golem pracuje v tomto chatu") : tr("Golem pracuje: {0}", run?.title ?? tr("jiný chat"))}</span>
            {run && running !== session?.id && (
              <button type="button" onClick={() => openSession(running, run.project)} className="rounded-md px-1.5 text-glow hover:bg-rock-800">
                {tr("Otevřít")}
              </button>
            )}
          </li>
        )}
        {data?.gpu?.lease && (
          <li className="flex items-center gap-2.5 py-0.5">
            <span className="node running static! shrink-0 bg-glow" />
            <span className="min-w-0 flex-1 truncate">
              {tr("Grafika:")} {LEASE[data.gpu.lease.kind] ?? data.gpu.lease.kind}
              {data.gpu.evicted.length > 0 && <span className="text-rock-400">{tr(", model mezitím čeká")}</span>}
            </span>
            <span className="text-rock-400">{duration(data.gpu.lease.held_s)}</span>
          </li>
        )}
        {data?.agents.map((a) => (
          <li key={a.id} className="flex items-center gap-2.5 py-0.5">
            <span className="node running static! shrink-0 bg-glow" />
            <span className="min-w-0 flex-1 truncate" title={a.label}>
              {a.label}
            </span>
          </li>
        ))}
        {data?.shell.map((j) => (
          <li key={j.id}>
            <div className="flex items-center gap-2.5">
              <span className={`static! shrink-0 ${j.running ? "node running bg-glow" : "mx-px h-2 w-2 rounded-full bg-rock-500"}`} />
              <button
                type="button"
                onClick={() => setOpen(open === j.id ? null : j.id)}
                aria-expanded={open === j.id}
                className="min-w-0 flex-1 truncate py-0.5 text-left font-mono text-[12.5px] hover:text-chalk"
                title={j.command}
              >
                {j.command}
              </button>
              {j.running ? (
                <button
                  type="button"
                  onClick={() => panel({ op: "stop_process", id: j.id }).finally(() => setTimeout(reload, 400))}
                  className="flex items-center gap-1 rounded-md px-1.5 py-0.5 text-chalk-dim hover:bg-rock-800 hover:text-cinnabar"
                >
                  <Icon name="stop" size={15} /> {tr("Zastavit")}
                </button>
              ) : (
                <span className="shrink-0 text-[12.5px] text-rock-400">{j.state.startsWith("skončil, exit code 0") ? tr("hotovo") : td(j.state)}</span>
              )}
            </div>
            {open === j.id && (
              <pre className="unfold my-1.5 max-h-56 overflow-auto rounded-lg bg-rock-950 p-2.5 font-mono text-[12px] whitespace-pre-wrap text-chalk-dim">{j.tail.trim() || tr("Zatím bez výstupu.")}</pre>
            )}
          </li>
        ))}
      </ul>
      <SubagentList />
      {g && (
        <button type="button" onClick={() => setView("monitor")} className="mt-3 w-full rounded-lg bg-rock-800 px-3 py-2 text-left hover:bg-rock-700" title={tr("Otevřít Monitoring")}>
          <span className="flex justify-between text-[13px]">
            <span className="text-chalk-dim">{tr("Paměť grafiky")}</span>
            <span className="tabular-nums">
              {(g.vram_used_mib / 1024).toLocaleString(LOCALE, { maximumFractionDigits: 1 })} {tr("z")} {(g.vram_total_mib / 1024).toLocaleString(LOCALE, { maximumFractionDigits: 0 })} {tr("GB")}
            </span>
          </span>
          <span className="mt-1.5 block h-1.5 overflow-hidden rounded-full bg-rock-600">
            <span className="block h-full rounded-full bg-glow" style={{ width: `${(g.vram_used_mib / g.vram_total_mib) * 100}%` }} />
          </span>
          <span className="mt-1.5 flex justify-between text-[12.5px] text-rock-400">
            <span>{tr("Vytížení")} {Math.round(g.util_pct ?? 0)} %</span>
            {g.temp_c != null && <span>{Math.round(g.temp_c)} {tr("°C")}</span>}
          </span>
        </button>
      )}
    </Card>
  );
}

const PARTS: Record<string, string> = {
  system: tr("Pokyny a paměť projektu"),
  tools: tr("Popisy nástrojů"),
  user: tr("Tvoje zprávy"),
  answer: tr("Odpovědi"),
  thinking: tr("Přemýšlení"),
  calls: tr("Práce s nástroji"),
};

function ContextPanel() {
  const { session, stats, running, items } = useGolem();
  const last = items.length;
  const { data } = usePanel<ContextInfo>(session ? { op: "context", session_id: session.id } : null, 0, [last, running]);
  const [keep, setKeep] = useState<{ id: string; info: ContextInfo } | null>(null);
  if (data && !data.busy && session && (keep?.info !== data || keep.id !== session.id)) setKeep({ id: session.id, info: data });
  const info = data && !data.busy ? data : keep?.id === session?.id ? keep?.info : null;
  const [files, setFiles] = useState(false);
  if (!session)
    return (
      <Card id="context">
        <Quiet>{tr("Po první zprávě tu uvidíš, co má Golem zrovna před sebou a kolik místa mu zbývá.")}</Quiet>
      </Card>
    );
  const used = stats.prompt || info?.tokens || session.context_tokens;
  const size = session.ctx_size ?? 0;
  const pct = size ? Math.min(100, (used / size) * 100) : 0;
  const top = Math.max(1, ...(info?.parts.map((p) => p.tokens) ?? [1]));
  return (
    <Card id="context">
      <div className="flex items-baseline justify-between">
        <span className="font-display text-[22px] font-semibold tabular-nums">{Math.round(pct)} %</span>
        <span className="text-rock-400 tabular-nums">
          {kilo(used)} {size ? `z ${kilo(size)}` : ""} {tr("tokenů")}
        </span>
      </div>
      <div className="mt-1.5 h-2 overflow-hidden rounded-full bg-rock-700">
        <div className={`h-full rounded-full ${pct > 75 ? "bg-brass" : "bg-glow"}`} style={{ width: `${pct}%`, transition: "width 300ms" }} />
      </div>
      {pct > 75 && <p className="mt-2 text-brass">{tr("Brzy dojde místo. Golem pak starší část chatu sám shrne.")}</p>}
      {info && (
        <>
          <dl className="mt-3.5 space-y-1.5">
            {info.parts
              .filter((p) => p.tokens > 0)
              .map((p) => (
                <div key={p.kind} className="grid grid-cols-[1fr_auto] items-center gap-x-3">
                  <dt className="truncate text-chalk-dim">{PARTS[p.kind] ?? p.kind}</dt>
                  <dd className="text-rock-400 tabular-nums">{kilo(p.tokens)}</dd>
                  <span className="col-span-2 mt-0.5 h-[3px] rounded-full bg-glow-dim" style={{ width: `${Math.max(1, (p.tokens / top) * 100)}%` }} />
                </div>
              ))}
          </dl>
          <p className="mt-3 text-[12.5px] text-rock-400">
            {tr("{0} nástrojů", nf(info.tool_names.length))}
            {info.compactions > 0 && tr(", chat už byl {0}× shrnutý", info.compactions)}
          </p>
          {info.tainted && (
            <p className="mt-2 flex gap-2 text-[13px] text-brass">
              <Icon name="shield" size={16} className="mt-0.5" /> {tr("V chatu je obsah z webu, proto se Golem u rizikových akcí víc ptá.")}
            </p>
          )}
          {info.files.length > 0 && (
            <div className="mt-2.5">
              <button type="button" onClick={() => setFiles(!files)} aria-expanded={files} className="flex items-center gap-1.5 text-chalk-dim hover:text-chalk">
                <Icon name="chevron" size={14} className={`transition-transform ${files ? "rotate-90" : ""}`} /> {tr("Přečtené soubory (")}{info.files.length})
              </button>
              {files && (
                <ul className="unfold mt-1 max-h-44 overflow-y-auto font-mono text-[12px] text-chalk-dim">
                  {info.files.map((f) => (
                    <li key={f} className="truncate py-0.5 pl-5" title={f}>
                      {f}
                    </li>
                  ))}
                </ul>
              )}
            </div>
          )}
        </>
      )}
      {stats.genTokS > 0 && <p className="mt-2 text-[12.5px] text-rock-400">{tr("Poslední odpověď")} {stats.genTokS.toLocaleString(LOCALE, { maximumFractionDigits: 0 })} {tr("tokenů za sekundu")}</p>}
    </Card>
  );
}

const STATE: Record<Connector["state"], { text: string; dot: string }> = {
  on: { text: tr("zapnuto"), dot: "bg-moss" },
  off: { text: tr("vypnuto"), dot: "bg-rock-600" },
  setup: { text: tr("chybí krok"), dot: "bg-brass" },
  error: { text: tr("chyba"), dot: "bg-cinnabar" },
};

function ConnectorRow({ c }: { c: Connector }) {
  const st = STATE[c.state];
  return (
    <li className="flex items-start gap-2.5">
      <span className={`mt-[7px] h-2 w-2 shrink-0 rounded-full ${st.dot}`} />
      <span className="min-w-0 flex-1">
        <span className={c.state === "off" ? "text-chalk-dim" : ""}>{td(c.name)}</span>
        <span className="block text-[12.5px] leading-snug break-words text-rock-400">{td(c.detail)}</span>
      </span>
      <span className={`shrink-0 text-[12.5px] ${c.state === "setup" ? "text-brass" : c.state === "error" ? "text-cinnabar" : "text-rock-400"}`}>{st.text}</span>
    </li>
  );
}

function ConnectorsPanel() {
  const project = useGolem((s) => s.session?.project ?? s.project);
  const { data, error } = usePanel<Connectors>(project ? { op: "connectors", project } : null, 15000);
  const [skills, setSkills] = useState(false);
  return (
    <Card id="connectors">
      {error && <p className="text-cinnabar">{error}</p>}
      {!project && <Quiet>{tr("Vyber projekt, ať je vidět, co má Golem k dispozici.")}</Quiet>}
      {data && (
        <>
          <ul className="space-y-2">
            {data.items.map((c) => (
              <ConnectorRow key={c.id} c={c} />
            ))}
          </ul>
          <h3 className="mt-4 mb-1.5 text-[13px] text-rock-400">{tr("Servery MCP")}</h3>
          {data.mcp.length ? (
            <ul className="space-y-2">
              {data.mcp.map((c, i) => (
                <ConnectorRow key={i} c={c} />
              ))}
            </ul>
          ) : (
            <Quiet>
              {tr("Žádný. Přidávají se do souboru")} <code className="font-mono text-[12.5px]">{tr(".golem/mcp.json")}</code> {tr("v projektu.")}
            </Quiet>
          )}
          <button type="button" onClick={() => setSkills(!skills)} aria-expanded={skills} className="mt-4 flex items-center gap-1.5 text-chalk-dim hover:text-chalk">
            <Icon name="chevron" size={14} className={`transition-transform ${skills ? "rotate-90" : ""}`} /> {tr("Dovednosti (")}{data.skills.length})
          </button>
          {skills && (
            <ul className="unfold mt-1.5 max-h-64 space-y-1.5 overflow-y-auto pl-5">
              {data.skills.map((s) => (
                <li key={s.name}>
                  {s.name}
                  <span className="block text-[12.5px] leading-snug text-rock-400">{s.description}</span>
                </li>
              ))}
            </ul>
          )}
        </>
      )}
    </Card>
  );
}

const SOUND_KIND = { speech: tr("Řeč"), music: tr("Hudba"), sfx: tr("Zvuk"), video: "Video" };

/** Nahrávka nebo video v knihovně: přehrání, uložení, text písně a smazání. */
function Sound({ item, onDeleted }: { item: MediaItem; onDeleted: () => void }) {
  const [sure, setSure] = useState(false);
  const [lyrics, setLyrics] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const action = "rounded p-1 text-rock-400 hover:bg-rock-700 hover:text-chalk";
  return (
    <li>
      <div className="flex items-center gap-1">
        <span className="min-w-0 flex-1 truncate" title={item.prompt}>
          {item.prompt}
        </span>
        <a href={mediaUrl(item.file)} download={item.file.split("/").pop()} target="_blank" rel="noreferrer" title={tr("Uložit")} aria-label={tr("Uložit nahrávku")} className={action}>
          <Icon name="save" size={15} />
        </a>
        <button
          type="button"
          title={sure ? tr("Klikni znovu a nahrávka se smaže") : tr("Smazat")}
          aria-label={sure ? tr("Opravdu smazat nahrávku") : tr("Smazat nahrávku")}
          onClick={() => {
            if (!sure) return setSure(true);
            panel({ op: "media_delete", file: item.file })
              .then(onDeleted)
              .catch((e: Error) => setError(e.message));
          }}
          onBlur={() => setSure(false)}
          className={sure ? "rounded px-1.5 py-0.5 text-[12.5px] text-cinnabar hover:bg-rock-700" : action}
        >
          {sure ? tr("Smazat?") : <Icon name="trash" size={15} />}
        </button>
      </div>
      <p className="text-[12.5px] text-rock-400">
        {SOUND_KIND[item.kind ?? "speech"]}
        {item.seconds ? `, ${duration(item.seconds)}` : ""}
        {item.lyrics && (
          <button type="button" onClick={() => setLyrics(!lyrics)} aria-expanded={lyrics} className="ml-2 underline decoration-rock-600 underline-offset-2 hover:text-chalk">
            {lyrics ? tr("Skrýt text") : tr("Text písně")}
          </button>
        )}
      </p>
      {item.kind === "video" ? (
        <video controls preload="metadata" src={mediaUrl(item.file)} className="mt-1 max-h-72 w-full rounded-lg bg-rock-950" />
      ) : (
        <audio controls preload="none" src={mediaUrl(item.file)} className="mt-1 h-9 w-full" />
      )}
      {lyrics && <p className="unfold mt-1.5 max-h-56 overflow-y-auto whitespace-pre-line text-[13px] leading-snug text-chalk-dim">{item.lyrics}</p>}
      {error && <p className="text-[12.5px] text-cinnabar">{error}</p>}
    </li>
  );
}

function ImagesPanel() {
  const running = useGolem((s) => s.running);
  const { data, error, reload } = usePanel<{ items: MediaItem[] }>({ op: "media", limit: 60 }, 12000, [running]);
  const [open, setOpen] = useState<MediaItem | null>(null);
  const images = data?.items.filter((i) => i.file.endsWith(".png")) ?? [];
  const sounds = data?.items.filter((i) => !i.file.endsWith(".png")) ?? [];
  return (
    <Card id="images">
      {error && <p className="text-cinnabar">{error}</p>}
      {data && data.items.length === 0 && <Quiet>{tr("Řekni Golemovi, co má nakreslit, složit nebo namluvit. Hotové obrázky a nahrávky se objeví tady.")}</Quiet>}
      <div className="grid grid-cols-3 gap-1.5">
        {images.map((i) => (
          <button key={i.file} type="button" onClick={() => setOpen(i)} title={i.prompt} className="group aspect-square overflow-hidden rounded-lg bg-rock-800">
            <img src={mediaUrl(i.file)} alt={i.prompt} loading="lazy" className="h-full w-full object-cover transition-transform duration-200 group-hover:scale-105" />
          </button>
        ))}
      </div>
      {sounds.length > 0 && (
        <ul className={`space-y-3 ${images.length ? "mt-3" : ""}`}>
          {sounds.map((i) => (
            <Sound key={i.file} item={i} onDeleted={reload} />
          ))}
        </ul>
      )}
      {open && (
        <Lightbox
          item={open}
          onClose={() => setOpen(null)}
          onDeleted={() => {
            setOpen(null);
            reload();
          }}
        />
      )}
    </Card>
  );
}

const VIEW: Record<DockPanel, () => ReactNode> = {
  plan: PlanPanel,
  changes: ChangesPanel,
  processes: ProcessesPanel,
  context: ContextPanel,
  connectors: ConnectorsPanel,
  images: ImagesPanel,
  browser: () => (
    <Card id="browser">
      <BrowserView />
    </Card>
  ),
};

export function Dock() {
  const dock = useGolem((s) => s.dock);
  return (
    <div className="flex h-full w-full flex-col gap-2.5 overflow-y-auto px-2.5 pt-0.5 pb-4">
      {PANELS.filter((p) => dock.includes(p.id)).map((p) => {
        const Panel = VIEW[p.id];
        return <Panel key={p.id} />;
      })}
    </div>
  );
}
