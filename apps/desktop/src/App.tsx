import { useEffect, useState } from "react";
import { useGolem } from "./store";
import { Sidebar } from "./components/Sidebar";
import { Chat } from "./components/Chat";
import { Composer } from "./components/Composer";
import { ApprovalDialog } from "./components/ApprovalDialog";
import { Toasts } from "./components/Toasts";
import { StatusBar } from "./components/StatusBar";
import { Monitor } from "./components/Monitor";
import { MemoryPanel } from "./components/MemoryPanel";

function PlanBar() {
  const { planReady, approvePlan, dismissPlan } = useGolem();
  if (!planReady) return null;
  return (
    <div className="border-t border-verdigris-dim bg-clay-850 px-6 py-3">
      <div className="mx-auto flex max-w-[860px] flex-wrap items-center gap-2">
        <span className="mr-2">Plán je hotový. Provést ho?</span>
        <button onClick={() => approvePlan("accept-edits")} className="rounded-lg bg-verdigris px-3 py-1.5 font-medium text-clay-950">
          Provést, úpravy bez ptaní
        </button>
        <button onClick={() => approvePlan("ask")} className="rounded-lg border border-verdigris-dim px-3 py-1.5 text-verdigris hover:bg-clay-800">
          Provést, každou změnu potvrdím
        </button>
        <button onClick={dismissPlan} className="rounded-lg px-3 py-1.5 text-parchment-dim hover:bg-clay-800">
          Napíšu připomínky
        </button>
      </div>
    </div>
  );
}

function Empty() {
  const { link, linkError, project, openSession } = useGolem();
  if (link === "closed" || link === "unauthorized") {
    return (
      <div className="m-auto max-w-[56ch] p-8">
        <h1 className="font-display text-2xl font-semibold">{link === "closed" ? "Démon GOLEM neběží" : "Démon odmítl spojení"}</h1>
        <p className="mt-2 text-parchment-dim">
          {link === "closed"
            ? "Spusť ho v kořeni GOLEMu příkazem target\\release\\golem-daemon.exe. Aplikace se připojí sama, jakmile naběhne."
            : linkError ?? "Token v data/auth.token nesedí s tím, který používá démon. Restartuj démona i aplikaci."}
        </p>
      </div>
    );
  }
  return (
    <div className="m-auto max-w-[56ch] p-8">
      <h1 className="font-display text-2xl font-semibold">{project ? "Vyber relaci, nebo začni novou" : "Vyber projekt"}</h1>
      <p className="mt-2 text-parchment-dim">
        {project
          ? "Agent pracuje ve složce projektu. Akce, které něco mění, se tě podle zvoleného režimu zeptají."
          : "Vlevo vyber projekt, nebo vepiš cestu ke složce, ve které má agent pracovat."}
      </p>
      {project && (
        <button onClick={() => openSession()} className="mt-4 rounded-lg bg-verdigris px-4 py-2 font-medium text-clay-950">
          Nová relace
        </button>
      )}
    </div>
  );
}

export function App() {
  const { session, notice, connect, monitorOpen, memoryOpen } = useGolem();
  const [drawer, setDrawer] = useState(false);
  useEffect(() => {
    if (!new URLSearchParams(location.search).get("demo")) connect();
  }, [connect]);

  return (
    <div className="flex h-full flex-col">
      <div className="relative flex min-h-0 flex-1">
        {/* úzké okno: panel relací jako vysouvací vrstva */}
        <div className={`${drawer ? "absolute inset-y-0 left-0 z-10 flex shadow-2xl" : "hidden"} min-[760px]:static min-[760px]:flex min-[760px]:shadow-none`}>
          <Sidebar onPick={() => setDrawer(false)} />
        </div>
        {drawer && <div className="absolute inset-0 z-[5] bg-clay-950/50 min-[760px]:hidden" onClick={() => setDrawer(false)} />}
        <main className="flex min-w-0 flex-1 flex-col">
          {monitorOpen ? (
            <Monitor />
          ) : memoryOpen ? (
            <MemoryPanel />
          ) : session ? (
            <>
              <header className="flex h-12 shrink-0 items-center gap-3 border-b border-clay-700 px-4 min-[760px]:px-6">
                <button onClick={() => setDrawer(true)} className="rounded px-2 py-1 text-parchment-dim hover:bg-clay-800 min-[760px]:hidden" aria-label="Projekty a relace">
                  Relace
                </button>
                <h1 className="min-w-0 truncate font-display text-[15px] font-semibold">{session.title ?? "Nová relace"}</h1>
                {session.parent_id && <span className="text-[13px] text-clay-400">větev</span>}
                {session.persona && !session.persona.default && (
                  <span
                    className="shrink-0 rounded border border-brass/50 px-1.5 text-[12.5px] text-brass"
                    title={session.persona.public ? "Omezená persona: jen bezpečné nástroje, na nic se neptá" : "Persona relace"}
                  >
                    {session.persona.name}
                  </span>
                )}
                <span className="ml-auto hidden truncate text-[13px] text-clay-400 min-[960px]:inline" title={session.project}>
                  {session.project}
                </span>
              </header>
              <Chat />
              {notice && <div className="border-t border-cinnabar/50 px-6 py-2 text-[13.5px] text-cinnabar">{notice}</div>}
              <PlanBar />
              <Composer />
            </>
          ) : (
            <>
              <button onClick={() => setDrawer(true)} className="m-3 self-start rounded px-2 py-1 text-parchment-dim hover:bg-clay-800 min-[760px]:hidden">
                Projekty a relace
              </button>
              <Empty />
            </>
          )}
        </main>
      </div>
      <StatusBar />
      <ApprovalDialog />
      <Toasts />
    </div>
  );
}
