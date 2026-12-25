import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import logo from "./assets/golem.webp";
import { useGolem } from "./store";
import { ApprovalCard } from "./components/ApprovalCard";
import { Chat } from "./components/Chat";
import { Composer } from "./components/Composer";
import { Dock, DockButtons } from "./components/Dock";
import { Icon } from "./components/Icon";
import { MemoryPanel } from "./components/MemoryPanel";
import { Monitor } from "./components/Monitor";
import { Routines } from "./components/Routines";
import { Documents } from "./components/Documents";
import { Evolve } from "./components/Evolve";
import { Train } from "./components/Train";
import { ModuleStore } from "./components/ModuleStore";
import { Settings } from "./components/Settings";
import { Skills } from "./components/Skills";
import { Sidebar } from "./components/Sidebar";
import { Toasts } from "./components/Toasts";
import { usePushToTalk } from "./components/Voice";
import { usePanel, type Tune } from "./panels";
import { tr } from "./i18n";

function PlanBar() {
  const { planReady, approvePlan, dismissPlan } = useGolem();
  if (!planReady) return null;
  return (
    <div className="px-3 min-[760px]:px-6">
      <div className="unfold mx-auto mb-2.5 flex max-w-[860px] flex-wrap items-center gap-2 rounded-2xl border border-glow-dim bg-rock-850 px-4 py-3">
        <span className="mr-auto font-medium">{tr("Plán je hotový. Pustit se do něj?")}</span>
        <button type="button" onClick={dismissPlan} className="rounded-lg px-3 py-1.5 text-chalk-dim hover:bg-rock-800">
          {tr("Napíšu připomínky")}
        </button>
        <button type="button" onClick={() => approvePlan("ask")} className="rounded-lg border border-rock-600 px-3 py-1.5 hover:bg-rock-800">
          {tr("Ano, změny potvrdím")}
        </button>
        <button type="button" onClick={() => approvePlan("accept-edits")} className="rounded-lg bg-glow px-3 py-1.5 font-medium text-rock-950 hover:brightness-110">
          {tr("Ano, bez ptaní")}
        </button>
      </div>
    </div>
  );
}

const IDEAS = [tr("Projdi projekt a vysvětli mi, jak je postavený"), tr("Spusť testy a oprav, co nefunguje"), tr("Navrhni, co by se tu dalo zlepšit")];

/** Prázdná plocha: nový chat, nebo proč to teď nejde. */
/** První spuštění nebo jiný počítač: nabídnout nastavení podle sestavy. */
function TuneOffer() {
  const { data } = usePanel<Tune>({ op: "tune" }, 0);
  if (!data?.wanted || (!data.changes.length && data.model?.installed !== false)) return null;
  const open = () => {
    useGolem.setState({ settingsTab: "models" });
    useGolem.getState().setView("settings");
  };
  return (
    <div className="mt-6 flex max-w-[640px] flex-wrap items-center gap-3 rounded-2xl border border-rock-700 bg-rock-850 px-4 py-3 text-left">
      <p className="min-w-[240px] flex-1">{tr("Golem se umí nastavit podle tohohle počítače: vybere model a volby, se kterými poběží nejrychleji.")}</p>
      <button type="button" onClick={open} className="rounded-lg bg-glow px-3.5 py-1.5 font-medium text-rock-950 hover:brightness-110">
        {tr("Ukázat návrh")}
      </button>
    </div>
  );
}

function Home() {
  const { link, linkError, project, setInsert } = useGolem();
  const down = link === "closed" || link === "unauthorized";
  return (
    <div className="flex min-h-0 flex-1 flex-col items-center justify-center overflow-y-auto p-6 text-center">
      <img src={logo} alt="" width={176} height={176} className={`head mb-5 h-[min(176px,26vh)] w-auto ${down ? "" : "awake"}`} />
      {down ? (
        <>
          <h1 className="font-display text-2xl font-semibold">{link === "closed" ? tr("Golem spí") : tr("Démon odmítl spojení")}</h1>
          <p className="mt-2 max-w-[52ch] text-chalk-dim">
            {link === "closed" ? (
              tr("Po startu to pár sekund trvá. Když se neprobudí, klikni na ikonu Golema u hodin, tím ho spustíš znovu.")
            ) : (
              (linkError ?? tr("Token v data/auth.token nesedí s tím, který používá démon. Restartuj démona i aplikaci."))
            )}
          </p>
        </>
      ) : (
        <>
          <h1 className="font-display text-2xl font-semibold">{project ? tr("Na čem budeme pracovat?") : tr("Začni výběrem projektu")}</h1>
          <p className="mt-2 max-w-[52ch] text-chalk-dim">
            {project ? tr("Golem pracuje ve složce projektu a před změnami se podle zvoleného režimu zeptá.") : tr("Vlevo najeď na Vytvořit a zvol Nový projekt. Je to složka, ve které bude Golem pracovat.")}
          </p>
          {project && link === "open" && (
            <div className="mt-6 flex max-w-[640px] flex-wrap justify-center gap-2">
              {IDEAS.map((t) => (
                <button key={t} type="button" onClick={() => setInsert(t)} className="rounded-full border border-rock-700 px-3.5 py-1.5 text-[13.5px] text-chalk-dim hover:border-glow-dim hover:text-chalk">
                  {t}
                </button>
              ))}
            </div>
          )}
          {link === "open" && <TuneOffer />}
        </>
      )}
    </div>
  );
}

/** Táhlo mezi sloupci: myš, šipky, dvojklik vrátí výchozí šířku. */
function useWidth(key: string, initial: number, min: number, max: number, side: "left" | "right") {
  const [width, setWidth] = useState(() => Number(localStorage.getItem(key)) || initial);
  const put = useCallback(
    (w: number) => {
      const v = Math.round(Math.min(max, Math.max(min, w)));
      setWidth(v);
      localStorage.setItem(key, String(v));
    },
    [key, min, max],
  );
  const drag = useRef<{ x: number; w: number } | null>(null);
  const handle = (
    <div
      role="separator"
      aria-orientation="vertical"
      aria-label={tr("Šířka sloupce")}
      aria-valuenow={width}
      aria-valuemin={min}
      aria-valuemax={max}
      tabIndex={0}
      onPointerDown={(e) => {
        e.preventDefault();
        e.currentTarget.setPointerCapture(e.pointerId);
        drag.current = { x: e.clientX, w: width };
      }}
      onPointerMove={(e) => drag.current && put(drag.current.w + (e.clientX - drag.current.x) * (side === "left" ? 1 : -1))}
      onPointerUp={() => (drag.current = null)}
      onPointerCancel={() => (drag.current = null)}
      onDoubleClick={() => put(initial)}
      onKeyDown={(e) => {
        const step = e.key === "ArrowLeft" ? -16 : e.key === "ArrowRight" ? 16 : 0;
        if (step) put(width + (side === "left" ? step : -step));
      }}
      className="group relative z-10 w-px shrink-0 cursor-col-resize touch-none bg-rock-700 before:absolute before:inset-y-0 before:-left-1.5 before:w-3 hover:bg-glow-dim focus-visible:bg-glow focus-visible:outline-none"
    />
  );
  return { width, handle };
}

function useWide(px: number) {
  const [wide, setWide] = useState(() => window.innerWidth >= px);
  useEffect(() => {
    const m = matchMedia(`(min-width: ${px}px)`);
    const on = () => setWide(m.matches);
    on();
    m.addEventListener("change", on);
    return () => m.removeEventListener("change", on);
  }, [px]);
  return wide;
}

/** Sloupec přes obsah na úzkém okně. */
function Drawer({ side, onClose, children }: { side: "left" | "right"; onClose: () => void; children: ReactNode }) {
  useEffect(() => {
    const esc = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", esc);
    return () => window.removeEventListener("keydown", esc);
  }, [onClose]);
  return (
    <div className="absolute inset-0 z-20 flex" style={{ justifyContent: side === "left" ? "flex-start" : "flex-end" }}>
      <div className="absolute inset-0 bg-rock-950/60" onClick={onClose} />
      <div className={`relative h-full w-[min(320px,86vw)] bg-rock-900 shadow-2xl ${side === "right" ? "slide-in" : ""}`}>{children}</div>
    </div>
  );
}

export function App() {
  const { session, notice, connect, view, back, dock, toggleDock, newSession, draft } = useGolem();
  const items = useGolem((s) => s.items.length);
  usePushToTalk();
  const wide = useWide(760);
  const roomy = useWide(1080);
  const [drawer, setDrawer] = useState(false);
  const [side, setSide] = useState(() => localStorage.getItem("golem.sidebar") !== "0");
  const [dockSeen, setDockSeen] = useState(false);
  const left = useWidth("golem.sidebar.width", 268, 210, 420, "left");
  const right = useWidth("golem.dock.width", 332, 260, 560, "right");
  const closeDrawer = useCallback(() => setDrawer(false), []);
  const closeDock = useCallback(() => setDockSeen(false), []);

  useEffect(() => {
    if (!new URLSearchParams(location.search).get("demo")) connect();
  }, [connect]);

  const toggleSide = useCallback(() => {
    if (!wide) return setDrawer((d) => !d);
    setSide((v) => {
      localStorage.setItem("golem.sidebar", v ? "0" : "1");
      return !v;
    });
  }, [wide]);

  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (!e.ctrlKey || e.altKey || e.shiftKey) return;
      if (e.key.toLowerCase() === "n") {
        e.preventDefault();
        newSession();
      } else if (e.key.toLowerCase() === "b") {
        e.preventDefault();
        toggleSide();
      }
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [newSession, toggleSide]);

  // úzké okno: panel se po klepnutí na tlačítko ukáže přes obsah
  const count = useRef(dock.length);
  useEffect(() => {
    if (dock.length > count.current) setDockSeen(true);
    if (!dock.length) setDockSeen(false);
    count.current = dock.length;
  }, [dock.length]);

  const persona = session?.persona && !session.persona.default ? session.persona : null;
  return (
    <div className="relative flex h-full overflow-hidden">
      {wide && side && (
        <>
          <div className="shrink-0" style={{ width: left.width }}>
            <Sidebar />
          </div>
          {left.handle}
        </>
      )}
      <div className="flex min-w-0 flex-1 flex-col">
        <header className="@container flex h-12 shrink-0 items-center gap-2 px-2.5">
          <button type="button" onClick={toggleSide} aria-label={tr("Zobrazit nebo skrýt levý panel")} title={tr("Levý panel (Ctrl+B)")} className="rounded-lg p-1.5 text-rock-400 hover:bg-rock-800 hover:text-chalk">
            <Icon name="menu" />
          </button>
          {view !== "chat" && (
            <button type="button" onClick={back} className="flex items-center gap-1.5 rounded-lg py-1.5 pr-3 pl-1.5 text-[14.5px] text-chalk-dim hover:bg-rock-800 hover:text-chalk">
              <Icon name="back" />
              {tr("Zpět")}
            </button>
          )}
          {view === "chat" && (
            <div className="flex min-w-0 items-baseline gap-2">
              <h1 className="min-w-0 truncate text-[14.5px] font-medium">{session ? session.title?.trim() || tr("Nová relace") : tr("Nová relace")}</h1>
              {session?.parent_id && <span className="shrink-0 text-[13px] text-rock-400">{tr("větev")}</span>}
              {persona && (
                <span className="shrink-0 rounded-md bg-rock-800 px-1.5 text-[12.5px] text-brass" title={persona.public ? tr("Omezená persona: jen bezpečné nástroje, na nic se neptá") : tr("Persona chatu")}>
                  {persona.name}
                </span>
              )}
              {session && (
                <span className="hidden shrink-0 truncate text-[13px] text-rock-400 min-[900px]:inline" title={session.project}>
                  {session.project.split(/[\\/]/).filter(Boolean).pop()}
                </span>
              )}
            </div>
          )}
          <span className="flex-1" />
          <DockButtons />
        </header>
        <div className="flex min-h-0 flex-1">
        <main className="flex min-w-0 flex-1 flex-col">
          {view === "monitor" ? (
            <Monitor />
          ) : view === "memory" ? (
            <MemoryPanel />
          ) : view === "routines" ? (
            <Routines />
          ) : view === "skills" ? (
            <Skills />
          ) : view === "evolve" ? (
            <Evolve />
          ) : view === "train" ? (
            <Train />
          ) : view === "documents" ? (
            <Documents />
          ) : view === "modules" ? (
            <ModuleStore />
          ) : view === "settings" ? (
            <Settings />
          ) : (
            <>
              {session || items > 0 ? <Chat key={session?.id ?? draft.mode} /> : <Home />}
              {notice && (
                <div className="px-3 min-[760px]:px-6">
                  <p role="alert" className="mx-auto mb-2 max-w-[860px] rounded-xl bg-cinnabar/12 px-4 py-2 text-[13.5px] text-cinnabar">
                    {notice}
                  </p>
                </div>
              )}
              <PlanBar />
              <ApprovalCard />
              <Composer />
            </>
          )}
          {view !== "chat" && <ApprovalCard />}
        </main>
          {roomy && dock.length > 0 && (
            <>
              {right.handle}
              <div className="shrink-0" style={{ width: right.width }}>
                <Dock />
              </div>
            </>
          )}
        </div>
      </div>
      {!wide && drawer && (
        <Drawer side="left" onClose={closeDrawer}>
          <Sidebar onPick={closeDrawer} />
        </Drawer>
      )}
      {!roomy && dockSeen && dock.length > 0 && (
        <Drawer side="right" onClose={closeDock}>
          <div className="flex items-center justify-end px-2.5 pt-2.5">
            <button type="button" onClick={closeDock} aria-label={tr("Zavřít panely")} className="rounded-lg p-1.5 text-rock-400 hover:bg-rock-800 hover:text-chalk">
              <Icon name="close" />
            </button>
          </div>
          <Dock />
        </Drawer>
      )}
      {!roomy && !dockSeen && dock.length > 0 && <DockPeek onOpen={() => setDockSeen(true)} onHide={() => dock.forEach(toggleDock)} />}
      <Toasts />
    </div>
  );
}

/** Na úzkém okně: panely jsou zapnuté, ale schované. */
function DockPeek({ onOpen, onHide }: { onOpen: () => void; onHide: () => void }) {
  return (
    <div className="absolute top-12 right-2.5 z-10 flex rounded-lg border border-rock-700 bg-rock-850 text-[13px] shadow-lg">
      <button type="button" onClick={onOpen} className="rounded-lg px-2.5 py-1 text-chalk-dim hover:text-chalk">
        {tr("Zobrazit panely")}
      </button>
      <button type="button" onClick={onHide} aria-label={tr("Vypnout panely")} className="rounded-lg px-1.5 text-rock-400 hover:text-chalk">
        <Icon name="close" size={14} />
      </button>
    </div>
  );
}
