import { useMemo, useState } from "react";
import { useGolem, type SessionSummary } from "../store";

function when(iso: string) {
  const d = new Date(iso);
  const today = new Date().toDateString() === d.toDateString();
  return today
    ? d.toLocaleTimeString("cs-CZ", { hour: "2-digit", minute: "2-digit" })
    : d.toLocaleDateString("cs-CZ", { day: "numeric", month: "numeric" });
}

/** Relace jako strom: větve pod rodičem. */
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

export function Sidebar({ onPick }: { onPick?: () => void }) {
  const { projects, project, sessions, session, running, selectProject, openSession: open, personas, persona, selectPersona, memoryOpen, setMemoryOpen, link } = useGolem();
  const openSession = (id?: string) => {
    open(id);
    onPick?.();
  };
  const [path, setPath] = useState("");
  const rows = useMemo(() => tree(sessions), [sessions]);
  const known = projects.some((p) => p.path === project);

  return (
    <aside className="flex h-full w-64 shrink-0 flex-col border-r border-clay-700 bg-clay-850">
      <div className="px-4 pt-4 pb-3">
        <div className="font-display text-lg font-semibold tracking-wide text-parchment">GOLEM</div>
      </div>

      <nav aria-label="Projekty" className="px-2">
        <h2 className="px-2 pb-1 font-display text-[13px] text-clay-400">Projekty</h2>
        <ul className="max-h-[38vh] overflow-y-auto">
          {[...projects, ...(project && !known ? [{ path: project, name: project.split(/[\\/]/).pop() ?? project, sessions: 0, updated_at: "" }] : [])].map((p) => (
            <li key={p.path}>
              <button
                onClick={() => selectProject(p.path)}
                title={p.path}
                className={`w-full truncate rounded px-2 py-1 text-left ${p.path === project ? "bg-clay-700 text-parchment" : "text-parchment-dim hover:bg-clay-800"}`}
              >
                {p.name}
              </button>
            </li>
          ))}
        </ul>
        <form
          className="mt-1 px-2"
          onSubmit={(e) => {
            e.preventDefault();
            if (path.trim()) selectProject(path.trim());
            setPath("");
          }}
        >
          <input
            value={path}
            onChange={(e) => setPath(e.target.value)}
            placeholder="Otevřít složku projektu…"
            aria-label="Cesta ke složce projektu"
            className="w-full rounded border border-clay-700 bg-clay-900 px-2 py-1 text-[13px] placeholder:text-clay-500"
          />
        </form>
      </nav>

      {project && (
        <nav aria-label="Relace" className="mt-4 flex min-h-0 flex-1 flex-col px-2">
          <div className="flex items-center justify-between px-2 pb-1">
            <h2 className="font-display text-[13px] text-clay-400">Relace</h2>
            <button onClick={() => openSession()} className="rounded px-1.5 text-[13px] text-verdigris hover:bg-clay-800">
              Nová relace
            </button>
          </div>
          {personas.length > 1 && (
            <label className="flex items-center gap-2 px-2 pb-2 text-[12.5px] text-clay-400">
              Persona
              <select
                value={persona ?? ""}
                onChange={(e) => selectPersona(e.target.value || null)}
                className="min-w-0 flex-1 rounded border border-clay-700 bg-clay-900 px-1 py-0.5 text-[13px] text-parchment"
                title={personas.find((p) => p.id === persona)?.description ?? "Persona nových relací"}
              >
                <option value="">výchozí</option>
                {personas.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.name}
                    {p.public ? " (omezená)" : ""}
                  </option>
                ))}
              </select>
            </label>
          )}
          <ul className="min-h-0 flex-1 overflow-y-auto pb-2">
            {rows.length === 0 && (
              <li className="px-2 py-1 text-[13px] text-clay-400">Zatím žádná relace – začni novou.</li>
            )}
            {rows.map(({ s, depth }) => (
              <li key={s.id}>
                <button
                  onClick={() => openSession(s.id)}
                  className={`flex w-full items-baseline gap-2 rounded py-1 pr-2 text-left ${s.id === session?.id ? "bg-clay-700" : "hover:bg-clay-800"}`}
                  style={{ paddingLeft: 8 + depth * 14 }}
                  title={s.branch_turn != null ? `Větev po tahu ${s.branch_turn}` : undefined}
                >
                  {depth > 0 && <span className="text-clay-500">↳</span>}
                  <span className="min-w-0 flex-1 truncate text-[13.5px]">{s.title ?? "Bez názvu"}</span>
                  {running === s.id ? (
                    <span className="h-2 w-2 shrink-0 rounded-full bg-verdigris" aria-label="pracuje" />
                  ) : (
                    <span className="shrink-0 text-[12px] text-clay-400">{when(s.updated_at)}</span>
                  )}
                </button>
              </li>
            ))}
          </ul>
        </nav>
      )}

      <div className={`border-t border-clay-700 px-2 py-2 ${project ? "" : "mt-auto"}`}>
        <button
          onClick={() => {
            setMemoryOpen(!memoryOpen);
            onPick?.();
          }}
          disabled={link !== "open"}
          aria-pressed={memoryOpen}
          className={`w-full rounded px-2 py-1 text-left text-[13.5px] disabled:opacity-50 ${memoryOpen ? "bg-clay-700 text-parchment" : "text-parchment-dim hover:bg-clay-800"}`}
          title="Co si agent pamatuje: vzpomínky, vazby, konsolidace"
        >
          Paměť
        </button>
      </div>
    </aside>
  );
}
