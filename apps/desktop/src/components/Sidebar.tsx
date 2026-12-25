import { useEffect, useMemo, useRef, useState } from "react";
import logo from "../assets/golem.webp";
import { samePath, modelState, useGolem, type Project, type SessionSummary } from "../store";
import { FolderPicker } from "./FolderPicker";
import { Icon } from "./Icon";
import { Menu } from "./Menu";
import { LOCALE, tr } from "../i18n";

const SHOWN = 6;

export function when(iso: string) {
  const min = (Date.now() - Date.parse(iso)) / 60000;
  if (min < 1) return tr("teď");
  if (min < 60) return `${Math.floor(min)} min`;
  if (min < 24 * 60) return `${Math.floor(min / 60)} h`;
  if (min < 7 * 24 * 60) return `${Math.floor(min / 1440)} d`;
  return new Date(iso).toLocaleDateString(LOCALE, { day: "numeric", month: "numeric" });
}

/** Chaty jako strom: větve pod rodičem. */
function tree(sessions: SessionSummary[]) {
  const ids = new Set(sessions.map((s) => s.id));
  const out: { s: SessionSummary; depth: number }[] = [];
  const walk = (s: SessionSummary, depth: number) => {
    out.push({ s, depth });
    sessions.filter((c) => c.parent_id === s.id).forEach((c) => walk(c, depth + 1));
  };
  sessions.filter((s) => !s.parent_id || !ids.has(s.parent_id)).forEach((s) => walk(s, 0));
  return out;
}

function ChatRow({ s, depth, project, onPick }: { s: SessionSummary; depth: number; project: string; onPick?: () => void }) {
  const active = useGolem((g) => g.session?.id === s.id && g.view === "chat");
  const working = useGolem((g) => g.running === s.id);
  const waiting = useGolem((g) => g.approvals.some((a) => a.session_id === s.id));
  const { openSession, renameSession, archiveSession } = useGolem.getState();
  const [menu, setMenu] = useState(false);
  const [editing, setEditing] = useState(false);
  const title = s.title?.trim() || tr("Bez názvu");
  if (editing)
    return (
      <input
        autoFocus
        defaultValue={title}
        aria-label={tr("Nový název chatu")}
        onFocus={(e) => e.currentTarget.select()}
        onBlur={(e) => {
          const t = e.currentTarget.value.trim();
          if (t && t !== title) renameSession(s.id, project, t);
          setEditing(false);
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter") e.currentTarget.blur();
          else if (e.key === "Escape") {
            e.currentTarget.value = title;
            e.currentTarget.blur();
          }
        }}
        className="w-full rounded-lg border border-glow-dim bg-rock-900 px-2 py-1 text-[13.5px]"
      />
    );
  return (
    <div className={`row relative flex items-center rounded-lg ${active ? "bg-rock-700/80" : "hover:bg-rock-800"}`}>
      <button
        type="button"
        onClick={() => {
          openSession(s.id, project);
          onPick?.();
        }}
        onDoubleClick={() => setEditing(true)}
        title={s.branch_turn != null ? tr("{0} (větev po tahu {1})", title, s.branch_turn) : title}
        aria-current={active ? "page" : undefined}
        className={`flex min-w-0 flex-1 items-center gap-2 rounded-lg py-1.5 pr-1 text-left text-[13.5px] ${active ? "text-chalk" : "text-chalk-dim"}`}
        style={{ paddingLeft: 12 + depth * 14 }}
      >
        <span className="flex w-3.5 shrink-0 justify-center">
          {waiting ? (
            <span className="h-2 w-2 rounded-full bg-brass" title={tr("Čeká na tvoje povolení")} />
          ) : working ? (
            <span className="node running static! h-2! w-2! border-0! bg-glow" title={tr("Agent pracuje")} />
          ) : depth > 0 ? (
            <Icon name="branch" size={13} className="text-rock-500" />
          ) : null}
        </span>
        <span className="min-w-0 flex-1 truncate">{title}</span>
      </button>
      <span className="grid shrink-0 items-center justify-items-end pr-1 *:[grid-area:1/1]">
        <span className={`pr-1.5 text-[12px] text-rock-400 ${menu ? "invisible" : "[.row:hover_&]:invisible [.row:focus-within_&]:invisible"}`}>{when(s.updated_at)}</span>
        <span className="row-actions" data-open={menu}>
          <Menu
            place="below-end"
            label={tr("Možnosti chatu {0}", title)}
            className="rounded-md p-0.5 text-chalk-dim hover:bg-rock-600"
            onOpenChange={setMenu}
            items={[
              { id: "rename", label: tr("Přejmenovat"), icon: <Icon name="pencil" size={16} />, onSelect: () => setEditing(true) },
              { id: "archive", label: tr("Archivovat"), icon: <Icon name="archive" size={16} />, onSelect: () => archiveSession(s.id, project) },
            ]}
          >
            <Icon name="more" size={18} />
          </Menu>
        </span>
      </span>
    </div>
  );
}

function ProjectGroup({ p, filter, onPick }: { p: Project; filter: string; onPick?: () => void }) {
  const open = useGolem((s) => s.expanded.some((x) => samePath(x, p.path)));
  const current = useGolem((s) => samePath(s.project, p.path));
  const sessions = useGolem((s) => s.sessions[p.path]);
  const { toggleProject, newSession, removeProject } = useGolem.getState();
  const [menu, setMenu] = useState(false);
  const [all, setAll] = useState(false);
  const rows = useMemo(() => tree(sessions ?? []), [sessions]);
  const found = filter ? rows.filter(({ s }) => (s.title ?? "").toLocaleLowerCase("cs").includes(filter)) : rows;
  if (filter && !found.length && !p.name.toLocaleLowerCase("cs").includes(filter)) return null;
  const shown = all || filter ? found : found.slice(0, SHOWN);
  return (
    <li>
      <div className="row flex items-center rounded-lg hover:bg-rock-800">
        <button
          type="button"
          onClick={() => toggleProject(p.path)}
          aria-expanded={open}
          title={p.path}
          className="flex min-w-0 flex-1 items-center gap-2 rounded-lg px-2 py-1.5 text-left"
        >
          <span className="relative h-[17px] w-[17px] shrink-0 text-rock-400">
            <Icon name="folder" size={17} className="absolute inset-0 [.row:hover_&]:opacity-0" />
            <Icon name="chevron" size={15} className={`absolute inset-px opacity-0 transition-transform [.row:hover_&]:opacity-100 ${open ? "rotate-90" : ""}`} />
          </span>
          <span className={`min-w-0 flex-1 truncate ${current ? "font-medium text-chalk" : "text-chalk-dim"}`}>{p.name}</span>
        </button>
        <span className="row-actions" data-open={menu}>
          <Menu
            place="below-end"
            label={tr("Možnosti projektu {0}", p.name)}
            className="rounded-md p-0.5 text-chalk-dim hover:bg-rock-600"
            onOpenChange={setMenu}
            items={[{ id: "remove", label: tr("Odstranit ze seznamu"), hint: tr("Chaty půjdou do archivu, složka na disku zůstane"), icon: <Icon name="trash" size={16} />, danger: true, onSelect: () => removeProject(p) }]}
          >
            <Icon name="more" size={17} />
          </Menu>
        </span>
        <button
          type="button"
          onClick={() => {
            newSession(p.path);
            onPick?.();
          }}
          aria-label={tr("Nový chat v projektu {0}", p.name)}
          title={tr("Nový chat v projektu")}
          className="row-actions mr-1 rounded-md p-0.5 text-chalk-dim hover:bg-rock-600"
        >
          <Icon name="plus" size={17} />
        </button>
      </div>
      {(open || (filter && found.length > 0)) && (
        <ul className="mt-0.5 mb-2 space-y-px">
          {shown.map(({ s, depth }) => (
            <li key={s.id}>
              <ChatRow s={s} depth={filter ? 0 : depth} project={p.path} onPick={onPick} />
            </li>
          ))}
          {sessions && sessions.length === 0 && <li className="py-1 pl-[34px] text-[13px] text-rock-400">{tr("Zatím bez chatů")}</li>}
          {found.length > shown.length && (
            <li>
              <button type="button" onClick={() => setAll(true)} className="w-full rounded-lg py-1 pl-[34px] text-left text-[13px] text-rock-400 hover:bg-rock-800 hover:text-chalk">
                {tr("Zobrazit dalších")} {found.length - shown.length}
              </button>
            </li>
          )}
        </ul>
      )}
    </li>
  );
}

export const MODEL_TEXT: Partial<Record<string, string>> = { loading: tr("Načítá se model"), paused: tr("Grafika má jinou práci"), failed: tr("Model nejde spustit"), missing: tr("Model není stažený"), off: tr("Model neběží") };

export function Sidebar({ onPick }: { onPick?: () => void }) {
  const model = useGolem((s) => modelState(s.monitor));
  const why = useGolem((s) => s.monitor?.llm.reason);
  const { projects, project, running, link, view, newSession, setView, session } = useGolem();
  const [picking, setPicking] = useState(false);
  const [filter, setFilter] = useState<string | null>(null);
  const search = useRef<HTMLInputElement>(null);
  const known = !project || projects.some((p) => samePath(p.path, project));
  const list: Project[] = known ? projects : [{ path: project!, name: project!.split(/[\\/]/).filter(Boolean).pop() ?? project!, sessions: 0, updated_at: "" }, ...projects];
  const online = link === "open";
  const fresh = !session && view === "chat";

  // hledání prochází i sbalené projekty → jejich chaty je potřeba nejdřív načíst
  useEffect(() => {
    if (filter === null) return;
    const s = useGolem.getState();
    for (const p of s.projects) if (!s.sessions[p.path]) s.toggleProject(p.path, true);
  }, [filter === null]); // eslint-disable-line react-hooks/exhaustive-deps

  const go = (v: "routines" | "memory" | "monitor" | "skills" | "evolve" | "train" | "documents" | "modules" | "settings") => {
    setView(v);
    onPick?.();
  };

  return (
    <aside aria-label={tr("Projekty a chaty")} className="flex h-full w-full flex-col bg-rock-850">
      <div className="space-y-0.5 px-2.5 pt-3">
        <button
          type="button"
          onClick={() => {
            newSession();
            onPick?.();
          }}
          title={tr("Nová relace (Ctrl+N)")}
          aria-current={fresh ? "page" : undefined}
          className={`flex w-full items-center gap-2.5 rounded-lg px-2 py-1.5 text-left font-medium ${fresh ? "bg-rock-700/80" : "hover:bg-rock-800"}`}
        >
          <Icon name="chat" className="text-glow" />
          {tr("Nová relace")}
        </button>
        <Menu
          hover
          place="right"
          disabled={!online}
          className="flex w-full items-center gap-2.5 rounded-lg px-2 py-1.5 text-left text-chalk-dim hover:bg-rock-800 hover:text-chalk disabled:opacity-50 aria-expanded:bg-rock-800 aria-expanded:text-chalk"
          items={[
            { id: "project", label: tr("Nový projekt"), hint: tr("Složka, ve které bude Golem pracovat"), icon: <Icon name="folderPlus" />, onSelect: () => setPicking(true) },
            { id: "routine", label: tr("Rutina"), hint: tr("Úkol, který se spouští sám v daný čas"), icon: <Icon name="clock" />, onSelect: () => go("routines") },
          ]}
        >
          <Icon name="plus" />
          <span className="flex-1">{tr("Vytvořit")}</span>
          <Icon name="chevron" size={15} className="text-rock-400" />
        </Menu>
        <button
          type="button"
          disabled={!online}
          onClick={() => go("modules")}
          title={tr("Přidat Golemovi nové schopnosti")}
          aria-current={view === "modules" ? "page" : undefined}
          className={`flex w-full items-center gap-2.5 rounded-lg px-2 py-1.5 text-left disabled:opacity-50 ${view === "modules" ? "bg-rock-700/80" : "text-chalk-dim hover:bg-rock-800 hover:text-chalk"}`}
        >
          <Icon name="plug" />
          {tr("Moduly")}
        </button>
      </div>

      <div className="mt-5 flex items-center justify-between px-4 pb-1">
        <h2 className="text-[13px] font-medium text-rock-400">{tr("Projekty")}</h2>
        <button
          type="button"
          onClick={() => {
            setFilter(filter === null ? "" : null);
            requestAnimationFrame(() => search.current?.focus());
          }}
          aria-expanded={filter !== null}
          aria-label={tr("Hledat v chatech")}
          title={tr("Hledat v chatech")}
          className="rounded-md p-1 text-rock-400 hover:bg-rock-800 hover:text-chalk"
        >
          <Icon name="search" size={16} />
        </button>
      </div>
      {filter !== null && (
        <div className="px-2.5 pb-1.5">
          <input
            ref={search}
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            onKeyDown={(e) => e.key === "Escape" && setFilter(null)}
            placeholder={tr("Název chatu nebo projektu")}
            aria-label={tr("Hledat v chatech")}
            className="w-full rounded-lg border border-rock-600 bg-rock-900 px-2.5 py-1 text-[13.5px] placeholder:text-rock-500"
          />
        </div>
      )}
      <nav aria-label={tr("Projekty")} className="min-h-0 flex-1 overflow-y-auto px-2.5 pb-3">
        <ul className="space-y-0.5">
          {list.map((p) => (
            <ProjectGroup key={p.path} p={p} filter={(filter ?? "").trim().toLocaleLowerCase("cs")} onPick={onPick} />
          ))}
        </ul>
        {online && list.length === 0 && (
          <button type="button" onClick={() => setPicking(true)} className="mt-1 w-full rounded-lg border border-dashed border-rock-600 px-3 py-3 text-left text-chalk-dim hover:bg-rock-800">
            {tr("Vyber první složku, ve které má Golem pracovat.")}
          </button>
        )}
      </nav>

      <div className="flex items-center gap-2.5 border-t border-rock-700 px-3 py-2">
        <button
          type="button"
          onClick={() => {
            newSession();
            onPick?.();
          }}
          aria-label={tr("Úvodní stránka")}
          title={tr("Úvodní stránka")}
          className="shrink-0 rounded-full hover:brightness-125"
        >
          <img src={logo} alt="" width={44} height={44} className={`head h-11 w-11 ${running ? "awake" : ""}`} />
        </button>
        <div className="min-w-0 flex-1 leading-tight">
          <div className="font-display text-[15px] font-semibold">Golem {__APP_VERSION__}</div>
          <div className="flex items-center gap-1.5 truncate text-[12.5px] text-rock-400" title={why ?? undefined}>
            <span className={`h-1.5 w-1.5 rounded-full ${online ? (model === "failed" || model === "missing" || model === "off" ? "bg-cinnabar" : model === "loading" || model === "paused" ? "bg-brass" : running ? "bg-glow" : "bg-moss") : link === "connecting" ? "bg-rock-400" : "bg-cinnabar"}`} />
            {online ? ((model && MODEL_TEXT[model]) ?? (running ? tr("Pracuje") : tr("Připravený"))) : link === "connecting" ? tr("Připojuji se") : link === "closed" ? tr("Démon neběží") : tr("Bez přístupu")}
          </div>
        </div>
        <Menu
          place="above"
          label={tr("Další části aplikace")}
          className="rounded-lg p-1.5 text-rock-400 hover:bg-rock-800 hover:text-chalk aria-expanded:bg-rock-800"
          panelClass="-translate-x-[calc(100%-32px)]"
          disabled={!online}
          items={[
            { id: "memory", label: tr("Paměť"), hint: tr("Co si Golem pamatuje"), icon: <Icon name="memory" />, selected: view === "memory", onSelect: () => go("memory") },
            { id: "documents", label: tr("Dokumenty"), hint: tr("Kde má Golem hledat odpovědi"), icon: <Icon name="layers" />, selected: view === "documents", onSelect: () => go("documents") },
            { id: "skills", label: tr("Dovednosti"), hint: tr("Co Golem umí a co se učí"), icon: <Icon name="book" />, selected: view === "skills", onSelect: () => go("skills") },
            { id: "evolve", label: tr("Zlepšování"), hint: tr("Co na sobě Golem zkouší změnit"), icon: <Icon name="up" />, selected: view === "evolve", onSelect: () => go("evolve") },
            { id: "train", label: tr("Trénink"), hint: tr("Malé modely na jednu věc"), icon: <Icon name="target" />, selected: view === "train", onSelect: () => go("train") },
            { id: "routines", label: tr("Rutiny"), hint: tr("Naplánované úkoly"), icon: <Icon name="clock" />, selected: view === "routines", onSelect: () => go("routines") },
            { id: "monitor", label: tr("Monitoring"), hint: tr("Grafika, model a zálohy"), icon: <Icon name="gauge" />, selected: view === "monitor", onSelect: () => go("monitor") },
            { id: "settings", label: tr("Nastavení"), hint: tr("Modely, účty, poradce a jazyk"), icon: <Icon name="sliders" />, selected: view === "settings", onSelect: () => go("settings") },
          ]}
        >
          <Icon name="more" />
        </Menu>
      </div>
      {picking && (
        <FolderPicker
          onClose={() => {
            setPicking(false);
            onPick?.();
          }}
        />
      )}
    </aside>
  );
}
