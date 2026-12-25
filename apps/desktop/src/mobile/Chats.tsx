import { useEffect, useMemo, useState } from "react";
import logo from "../assets/golem.webp";
import { Icon } from "../components/Icon";
import { Menu } from "../components/Menu";
import { when } from "../components/Sidebar";
import { samePath, useGolem, type SessionSummary } from "../store";
import { tr } from "../i18n";
import { loadChats, native, useLink } from "./link";
import { RenameDialog } from "./RenameDialog";
import { go } from "./screen";
import { Status } from "./Status";
import { button, iconButton, primary } from "./ui";

const PAGE = 40;
type Row = { s: SessionSummary; project: string; name: string };

function ChatRow({ s, project, name }: Row) {
  const working = useGolem((g) => g.running === s.id);
  const waiting = useGolem((g) => g.approvals.some((a) => a.session_id === s.id));
  const { openSession, archiveSession } = useGolem.getState();
  const [rename, setRename] = useState(false);
  const title = s.title?.trim() || tr("Bez názvu");
  return (
    <li className="flex items-center">
      <button type="button" onClick={() => openSession(s.id, project)} className="flex min-w-0 flex-1 items-center gap-3 rounded-xl py-2.5 pl-2 text-left active:bg-rock-800">
        <span className="min-w-0 flex-1">
          <span className="block truncate">{title}</span>
          <span className="block truncate text-[13px] text-rock-400">
            {waiting ? <span className="text-brass">{tr("Čeká na tvoje povolení")}</span> : working ? <span className="text-glow">{tr("Golem pracuje")}</span> : `${name}, ${when(s.updated_at)}`}
          </span>
        </span>
        {s.parent_id && <Icon name="branch" size={15} className="text-rock-500" />}
        {(waiting || working) && <span className={`static! mx-1 h-2.5 w-2.5 shrink-0 rounded-full ${waiting ? "bg-brass" : "node running border-0! bg-glow"}`} />}
      </button>
      <Menu
        place="below-end"
        label={tr("Možnosti chatu {0}", title)}
        className={iconButton}
        items={[
          { id: "rename", label: tr("Přejmenovat"), icon: <Icon name="pencil" size={18} />, onSelect: () => setRename(true) },
          { id: "archive", label: tr("Archivovat"), icon: <Icon name="archive" size={18} />, onSelect: () => archiveSession(s.id, project) },
        ]}
      >
        <Icon name="more" size={20} />
      </Menu>
      {rename && <RenameDialog id={s.id} project={project} title={title} onClose={() => setRename(false)} />}
    </li>
  );
}

/** Po spárování: bez povolení oznámení by telefon na pozadí mlčel. */
function NotifyCard() {
  const [seen, setSeen] = useState(() => localStorage.getItem("golem.notify") !== null);
  if (seen) return null;
  const answer = (yes: boolean) => {
    localStorage.setItem("golem.notify", yes ? "1" : "0");
    setSeen(true);
    if (yes) native().notifications();
    else native().watch(false);
  };
  return (
    <div className="mx-4 mb-3 rounded-2xl border border-rock-700 bg-rock-850 p-4">
      <p>{tr("Mám dát vědět, když Golem skončí nebo se na něco zeptá, i když aplikaci zavřeš?")}</p>
      <div className="mt-3 flex gap-2">
        <button type="button" onClick={() => answer(true)} className={`${primary} w-auto! min-h-11!`}>
          {tr("Zapnout oznámení")}
        </button>
        <button type="button" onClick={() => answer(false)} className={button}>
          {tr("Teď ne")}
        </button>
      </div>
    </div>
  );
}

/** Úvodní obrazovka: chaty ze všech projektů, naposledy použité nahoře. */
export function Chats() {
  const { projects, sessions, link, running, newSession, project } = useGolem();
  const computer = useLink((s) => s.state?.computer);
  const [only, setOnly] = useState<string | null>(null);
  const [filter, setFilter] = useState("");
  const [count, setCount] = useState(PAGE);
  const online = link === "open";
  const paths = projects.map((p) => p.path).join("\n");
  useEffect(() => {
    if (online) loadChats();
  }, [online, paths]);

  const rows = useMemo<Row[]>(() => {
    const q = filter.trim().toLocaleLowerCase("cs");
    return projects
      .filter((p) => !only || samePath(p.path, only))
      .flatMap((p) => (sessions[p.path] ?? []).map((s) => ({ s, project: p.path, name: p.name })))
      .filter((r) => !q || `${r.s.title ?? ""} ${r.name}`.toLocaleLowerCase("cs").includes(q))
      .sort((a, b) => b.s.updated_at.localeCompare(a.s.updated_at));
  }, [projects, sessions, only, filter]);
  const loading = online && projects.some((p) => !sessions[p.path]);

  const start = () => {
    newSession(only ?? project ?? projects[0]?.path);
    go("chat");
  };
  const chip = (on: boolean) => `h-9 shrink-0 rounded-full px-3.5 text-[14px] ${on ? "bg-rock-700 text-chalk" : "border border-rock-700 text-chalk-dim"}`;
  return (
    <div className="flex h-full flex-col">
      <header className="flex items-center gap-3 px-4 pt-3 pb-2">
        <img src={logo} alt="" width={44} height={44} className={`head h-11 w-11 ${running ? "awake" : ""}`} />
        <div className="min-w-0 flex-1 leading-tight">
          <h1 className="font-display text-[19px] font-semibold">Golem</h1>
          <Status computer={computer} />
        </div>
        <button type="button" onClick={() => go("more")} aria-label={tr("Nastavení telefonu")} className={iconButton}>
          <Icon name="sliders" size={21} />
        </button>
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto pb-3">
        <NotifyCard />
        <div className="px-4 pb-2">
          <input
            type="search"
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            placeholder={tr("Hledat v chatech")}
            aria-label={tr("Hledat v chatech")}
            className="h-11 w-full rounded-xl border border-rock-700 bg-rock-850 px-3.5 placeholder:text-rock-500"
          />
        </div>
        {projects.length > 1 && (
          <div role="group" aria-label={tr("Projekty")} className="flex gap-2 overflow-x-auto px-4 pb-2 [scrollbar-width:none]">
            <button type="button" aria-pressed={!only} onClick={() => setOnly(null)} className={chip(!only)}>
              {tr("Všechny projekty")}
            </button>
            {projects.map((p) => (
              <button key={p.path} type="button" aria-pressed={only === p.path} onClick={() => setOnly(only === p.path ? null : p.path)} className={chip(only === p.path)}>
                {p.name}
              </button>
            ))}
          </div>
        )}
        <ul className="px-2">
          {rows.slice(0, count).map((r) => (
            <ChatRow key={r.s.id} {...r} />
          ))}
        </ul>
        {rows.length > count && (
          <button type="button" onClick={() => setCount(count + PAGE)} className="mx-4 min-h-11 text-chalk-dim">
            {tr("Zobrazit starší")}
          </button>
        )}
        {!rows.length && (
          <p className="px-4 py-6 text-chalk-dim">
            {loading || !online ? tr("Načítám chaty…") : filter ? tr("Nic takového tu není.") : projects.length ? tr("Zatím bez chatů") : tr("Golem ještě nemá žádný projekt. Vyber mu na počítači složku, ve které má pracovat.")}
          </p>
        )}
      </div>
      <div className="px-4 pt-2 pb-3">
        <button type="button" disabled={!online || !projects.length} onClick={start} className={`${primary} flex items-center justify-center gap-2`}>
          <Icon name="plus" size={20} />
          {tr("Nová relace")}
        </button>
      </div>
    </div>
  );
}
