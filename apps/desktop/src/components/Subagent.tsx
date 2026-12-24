import { useMemo, useState } from "react";
import { subagentTurn, type GolemEvent } from "../items";
import { usePanel, type SubagentInfo } from "../panels";
import { useGolem } from "../store";
import { Dialog } from "./Dialog";
import { Icon } from "./Icon";
import { ItemView } from "./Turn";
import { LOCALE, tr } from "../i18n";

/** Co subagent dostal za úkol, jak postupoval a s čím skončil. */
function SubagentDialog({ session, onClose }: { session: string; onClose: () => void }) {
  const [done, setDone] = useState(false);
  const { data, error } = usePanel<{ events: GolemEvent[] }>({ op: "subagent", session }, done ? 0 : 2000);
  const run = useMemo(() => (data ? subagentTurn(data.events) : null), [data]);
  if (run?.done && !done) setDone(true);
  const name = data?.events.find((e) => e.agent_id)?.agent_id?.replace(/^sub:/, "");
  return (
    <Dialog title={name ? tr("Subagent {0}", name) : tr("Subagent")} onClose={onClose} wide>
      <div className="min-h-0 overflow-auto px-5 pb-5">
        {error && <p className="text-cinnabar">{error}</p>}
        {run?.task && <p className="mb-4 rounded-xl bg-rock-800 px-4 py-2.5 whitespace-pre-wrap">{run.task}</p>}
        {run && <ItemView item={run.turn} />}
      </div>
    </Dialog>
  );
}

/** Tlačítka u kroku, který spustil subagenty. */
export function SubagentLinks({ sessions }: { sessions: string[] }) {
  const [open, setOpen] = useState<string | null>(null);
  return (
    <div className="mt-1 mb-1 flex flex-wrap gap-1.5">
      {sessions.map((s, i) => (
        <button key={s} type="button" onClick={() => setOpen(s)} className="rounded-md bg-rock-800 px-2 py-0.5 text-[12.5px] text-chalk-dim hover:bg-rock-700 hover:text-chalk">
          {sessions.length > 1 ? tr("Průběh {0}", i + 1) : tr("Zobrazit průběh")}
        </button>
      ))}
      {open && <SubagentDialog session={open} onClose={() => setOpen(null)} />}
    </div>
  );
}

const time = (ts: string) => new Date(ts).toLocaleTimeString(LOCALE, { hour: "2-digit", minute: "2-digit" });

/** Subagenti otevřeného chatu v panelu Procesy v pozadí. */
export function SubagentList() {
  const id = useGolem((s) => s.session?.id);
  const running = useGolem((s) => s.running === s.session?.id && s.running !== null);
  const { data } = usePanel<{ items: SubagentInfo[] }>(id ? { op: "subagents", session_id: id } : null, running ? 3000 : 0, [running]);
  const [open, setOpen] = useState<string | null>(null);
  if (!id || !data?.items.length) return null;
  return (
    <div className="mt-3">
      <h3 className="mb-1 text-[13px] text-rock-400">{tr("Subagenti v tomto chatu")}</h3>
      <ul>
        {data.items.map((s) => {
          const live = !s.finished && running;
          return (
            <li key={s.session}>
              <button type="button" onClick={() => setOpen(s.session)} className="-mx-1.5 flex w-[calc(100%+0.75rem)] items-center gap-2.5 rounded-md px-1.5 py-0.5 text-left hover:bg-rock-800">
                <span className={`static! shrink-0 ${live ? "node running bg-glow" : "mx-px h-2 w-2 rounded-full bg-rock-500"}`} />
                <span className="min-w-0 flex-1 truncate">{s.agent}</span>
                <span className="shrink-0 text-[12.5px] text-rock-400">{live ? tr("pracuje") : s.finished ? time(s.finished) : tr("přerušen")}</span>
                <Icon name="chevron" size={14} className="text-rock-500" />
              </button>
            </li>
          );
        })}
      </ul>
      {open && <SubagentDialog session={open} onClose={() => setOpen(null)} />}
    </div>
  );
}
