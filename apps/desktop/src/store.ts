import { create } from "zustand";
import { getConnection } from "./connection";
import { applyEvent, fromMessages, type GolemEvent, type Item, type UiMessage } from "./items";
import { useMemory } from "./memory";

export interface Project {
  path: string;
  name: string;
  sessions: number;
  updated_at: string;
}
export interface SessionSummary {
  id: string;
  title: string | null;
  updated_at: string;
  parent_id: string | null;
  branch_turn: number | null;
  turns: number;
}
export interface Persona {
  id: string;
  name: string;
  description: string;
  public: boolean;
}
export interface SessionView {
  id: string;
  project: string;
  persona: { id: string; name: string; public: boolean; default: boolean } | null;
  title: string | null;
  parent_id: string | null;
  mode: string;
  running: boolean;
  context_tokens: number;
  ctx_size: number | null;
  messages: UiMessage[];
  /** Jen u běžící relace: eventy běhu od jeho začátku (zprávy jsou stav před během). */
  live_events?: GolemEvent[] | null;
}
export interface Approval {
  request_id: string;
  session_id: string | null;
  tool: string;
  args: Record<string, unknown>;
  reason: string;
  risk: string;
}

/** Snímek monitoringu z démona (`golem_app::monitor`, docs/12 kap. 3). */
export interface MonitorSnapshot {
  ts: string;
  system: { ram_used_mib: number; ram_total_mib: number; cpu_pct: number | null };
  gpus: { index: number; name: string; vram_used_mib: number; vram_total_mib: number; util_pct: number | null; temp_c: number | null; power_w: number | null }[];
  gpu_processes: { pid: number; name: string; vram_mib: number | null }[];
  /** gen/prefill = průměr od startu llama-serveru (z čítačů v /metrics). */
  llm: { url: string; up: boolean; gen_tok_s: number | null; prefill_tok_s: number | null; metrics: Record<string, number> };
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  agent: { "1h": any; "24h": any };
  daemon?: { uptime_s: number; clients: number; running_session: string | null; pending_approvals: number };
  backup?: {
    enabled: boolean;
    dir: string;
    count: number;
    bytes: number;
    last: { id: string; created_at: string; files: number; bytes: number; chain_ok: boolean } | null;
    next: string | null;
  };
  kv_slots?: { count: number; bytes: number; limit_bytes: number; gc: boolean };
}
/** Bod historie pro průběhy (posledních ~10 min). */
export interface MonitorPoint {
  t: number;
  vram: number | null;
  gpu: number | null;
  temp: number | null;
  cpu: number | null;
  ram: number | null;
}

type Link = "connecting" | "open" | "closed" | "unauthorized";

interface State {
  link: Link;
  linkError: string | null;
  projects: Project[];
  project: string | null;
  personas: Persona[];
  /** Persona nových relací (null = výchozí z konfigurace). */
  persona: string | null;
  sessions: SessionSummary[];
  session: SessionView | null;
  items: Item[];
  running: string | null;
  approvals: Approval[];
  planReady: boolean;
  stats: { prompt: number; genTokS: number; cached: number };
  notice: string | null;
  monitor: MonitorSnapshot | null;
  monitorHistory: MonitorPoint[];
  monitorOpen: boolean;
  setMonitorOpen: (open: boolean) => void;
  /** Panel Paměť (vylučuje se s Monitoringem). */
  memoryOpen: boolean;
  setMemoryOpen: (open: boolean) => void;
  /** Záloha: běží / výsledek poslední ruční zálohy. */
  backupBusy: boolean;
  backupNote: { ok: boolean; text: string } | null;
  backupNow: () => void;
  /** Upozornění od démonu (notifikace) – zobrazená v okně. */
  toasts: Toast[];
  dismissToast: (id: number) => void;
  openToast: (t: Toast) => void;
  connect: () => Promise<void>;
  selectProject: (path: string) => void;
  selectPersona: (id: string | null) => void;
  openSession: (id?: string) => void;
  send: (text: string) => void;
  cancel: () => void;
  setMode: (mode: string) => void;
  answer: (requestId: string, answer: "once" | "session" | "deny") => void;
  approvePlan: (mode: string) => void;
  dismissPlan: () => void;
  loadItems: (items: Item[]) => void;
}

let ws: WebSocket | null = null;
// eventy běhu se slévají do jedné aktualizace na snímek (stream nezahltí React)
let pendingEvents: GolemEvent[] = [];
let flushScheduled = false;
let connecting = false;
let retry = 0;
let monitorTimer: ReturnType<typeof setTimeout> | null = null;
const MONITOR_HISTORY = 150;

/** Monitoring: s otevřeným panelem každé 2 s, jinak každých 10 s (stavový řádek). */
function scheduleMonitor(get: () => State) {
  if (monitorTimer) clearTimeout(monitorTimer);
  monitorTimer = setTimeout(
    () => {
      if (ws?.readyState === WebSocket.OPEN) wsSend({ type: "monitor" });
      scheduleMonitor(get);
    },
    get().monitorOpen ? 2000 : 10000,
  );
}

export type Toast = {
  id: number;
  kind: string;
  level: "info" | "warn" | "error";
  title: string;
  body: string;
  session_id: string | null;
};

let toastSeq = 0;

/** Fokus okna → démon (systémové notifikace jen, když žádné okno fokus nemá). */
function reportFocus() {
  wsSend({ type: "ui_focus", focused: document.visibilityState === "visible" && document.hasFocus() });
}
if (typeof window !== "undefined") {
  window.addEventListener("focus", reportFocus);
  window.addEventListener("blur", reportFocus);
  document.addEventListener("visibilitychange", reportFocus);
}

export function wsSend(msg: object) {
  if (ws?.readyState === WebSocket.OPEN) ws.send(JSON.stringify(msg));
}

export const useGolem = create<State>((set, get) => ({
  link: "connecting",
  linkError: null,
  projects: [],
  project: localStorage.getItem("golem.project"),
  personas: [],
  persona: localStorage.getItem("golem.persona"),
  sessions: [],
  session: null,
  items: [],
  running: null,
  approvals: [],
  planReady: false,
  stats: { prompt: 0, genTokS: 0, cached: 0 },
  notice: null,
  monitor: null,
  monitorHistory: [],
  monitorOpen: false,
  memoryOpen: false,
  backupBusy: false,
  backupNote: null,
  toasts: [],
  dismissToast: (id) => set({ toasts: get().toasts.filter((t) => t.id !== id) }),
  openToast: (t) => {
    get().dismissToast(t.id);
    if (!t.session_id) return;
    set({ monitorOpen: false, memoryOpen: false });
    if (get().sessions.some((s) => s.id === t.session_id)) get().openSession(t.session_id);
  },
  backupNow: () => {
    set({ backupBusy: true, backupNote: null });
    wsSend({ type: "backup_now" });
  },
  setMemoryOpen: (open) => {
    set({ memoryOpen: open, monitorOpen: open ? false : get().monitorOpen });
    if (open) useMemory.getState().refresh();
  },
  setMonitorOpen: (open) => {
    set({ monitorOpen: open, memoryOpen: open ? false : get().memoryOpen });
    if (open) wsSend({ type: "monitor" });
    scheduleMonitor(get);
  },

  connect: async () => {
    // jediné spojení (StrictMode i opakované volání nesmí otevřít druhé)
    if (connecting || (ws && ws.readyState <= WebSocket.OPEN)) return;
    connecting = true;
    set({ link: "connecting" });
    let conn;
    try {
      conn = await getConnection();
    } catch (e) {
      set({ link: "closed", linkError: String(e) });
      return;
    } finally {
      connecting = false;
    }
    if (!conn.token) {
      set({ link: "unauthorized", linkError: "Chybí token démona (data/auth.token). Démon ho vytvoří při startu." });
      setTimeout(() => get().connect(), 3000);
      return;
    }
    const sock = new WebSocket(`${conn.url}?token=${encodeURIComponent(conn.token)}`);
    ws = sock;
    let opened = false;
    sock.onopen = () => {
      opened = true;
      retry = 0;
      set({ link: "open", linkError: null });
      wsSend({ type: "list_projects" });
      wsSend({ type: "list_personas" });
      wsSend({ type: "monitor" });
      scheduleMonitor(get);
      reportFocus();
      if (get().memoryOpen) useMemory.getState().refresh();
      const { project, session } = get();
      if (project) wsSend({ type: "list_sessions", project });
      const last = localStorage.getItem("golem.session");
      if (session) wsSend({ type: "open_session", project: session.project, session_id: session.id });
      else if (project && last) wsSend({ type: "open_session", project, session_id: last });
    };
    sock.onclose = () => {
      if (ws !== sock) return;
      set({ link: opened ? "closed" : "unauthorized" });
      // démon mohl jen restartovat – zkusit znovu s odstupem
      const delay = Math.min(30000, 1000 * 2 ** retry++);
      setTimeout(() => get().connect(), delay);
    };
    sock.onmessage = (ev) => handle(JSON.parse(ev.data), set, get);
  },

  selectProject: (path) => {
    localStorage.setItem("golem.project", path);
    set({ project: path, sessions: [] });
    wsSend({ type: "list_sessions", project: path });
  },

  selectPersona: (id) => {
    if (id) localStorage.setItem("golem.persona", id);
    else localStorage.removeItem("golem.persona");
    set({ persona: id });
  },

  openSession: (id) => {
    const { project, persona } = get();
    if (!project) return;
    set({ notice: null, planReady: false, monitorOpen: false, memoryOpen: false });
    wsSend({ type: "open_session", project, session_id: id, persona: id ? undefined : (persona ?? undefined) });
  },

  send: (text) => {
    const s = get().session;
    if (!s || !text.trim()) return;
    set({
      items: [...get().items, { kind: "user", id: `pending-${Date.now()}`, text, pending: true }],
      planReady: false,
      notice: null,
    });
    wsSend({ type: "send_message", session_id: s.id, text });
  },

  cancel: () => {
    const s = get().session;
    if (s) wsSend({ type: "cancel", session_id: s.id });
  },

  setMode: (mode) => {
    const s = get().session;
    if (s) wsSend({ type: "set_mode", session_id: s.id, mode });
  },

  answer: (request_id, answer) => {
    set({ approvals: get().approvals.filter((a) => a.request_id !== request_id) });
    wsSend({ type: "approve", request_id, answer });
  },

  approvePlan: (mode) => {
    const s = get().session;
    if (!s) return;
    set({ planReady: false });
    wsSend({ type: "approve_plan", session_id: s.id, mode });
  },

  dismissPlan: () => set({ planReady: false }),

  loadItems: (items) => set({ items }),
}));

type Set = (p: Partial<State>) => void;
type Get = () => State;

// eslint-disable-next-line @typescript-eslint/no-explicit-any
function handle(m: any, set: Set, get: Get) {
  switch (m.type) {
    case "hello":
      set({ running: m.running ?? null });
      break;
    case "projects":
      set({ projects: m.projects });
      break;
    case "notification": {
      const n = m.notification;
      // schvalování má vlastní dialog; otevřená relace v okně s fokusem nepotřebuje upozornění
      if (n.kind === "approval") break;
      if (n.session_id && n.session_id === get().session?.id && document.hasFocus() && !get().monitorOpen) break;
      const t: Toast = { id: ++toastSeq, kind: n.kind, level: n.level, title: n.title, body: n.body, session_id: n.session_id ?? null };
      set({ toasts: [...get().toasts.slice(-3), t] });
      setTimeout(() => get().dismissToast(t.id), t.level === "error" ? 20000 : 9000);
      break;
    }
    case "memory":
    case "memory_consolidated":
      useMemory.getState().receive(m);
      break;
    case "backup_started":
      set({ backupBusy: true, backupNote: null });
      break;
    case "backup_finished": {
      const r = m.result;
      const mb = (b: number) => (b / 1048576).toLocaleString("cs-CZ", { maximumFractionDigits: 1 });
      set({
        backupBusy: false,
        backupNote: m.ok
          ? { ok: true, text: `Záloha ${r.info.id} hotová: ${r.info.files} souborů, ${mb(r.info.bytes)} MB za ${r.elapsed_s.toLocaleString("cs-CZ", { maximumFractionDigits: 1 })} s.` }
          : { ok: false, text: `Záloha selhala: ${r.error}` },
      });
      wsSend({ type: "monitor" });
      break;
    }
    case "monitor": {
      const snap: MonitorSnapshot = m.monitor;
      const g = snap.gpus[0];
      const point: MonitorPoint = {
        t: Date.parse(snap.ts) || Date.now(),
        vram: g && g.vram_total_mib ? (g.vram_used_mib / g.vram_total_mib) * 100 : null,
        gpu: g?.util_pct ?? null,
        temp: g?.temp_c ?? null,
        cpu: snap.system.cpu_pct,
        ram: snap.system.ram_total_mib ? (snap.system.ram_used_mib / snap.system.ram_total_mib) * 100 : null,
      };
      const hist = get().monitorHistory;
      // stejný snímek (cache démona) neukládat dvakrát
      const next = hist.length && hist[hist.length - 1].t === point.t ? hist : [...hist, point].slice(-MONITOR_HISTORY);
      set({ monitor: snap, monitorHistory: next });
      break;
    }
    case "personas": {
      const personas: Persona[] = m.personas;
      // zapamatovaná persona mohla zmizet z konfigurace
      const keep = personas.some((p) => p.id === get().persona) ? get().persona : null;
      set({ personas, persona: keep });
      break;
    }
    case "sessions":
      if (m.project === get().project || get().project?.replace(/\//g, "\\") === m.project)
        set({ sessions: m.sessions });
      break;
    case "session": {
      const s: SessionView = m.session;
      const prev = get().session;
      // snímek relace je novější než eventy čekající na snímek – ty už obsahuje
      pendingEvents = [];
      localStorage.setItem("golem.session", s.id);
      let items = fromMessages(s.messages);
      for (const ev of s.live_events ?? []) items = applyEvent(items, ev);
      set({
        session: s,
        items,
        running: s.running ? s.id : get().running === s.id ? null : get().running,
        stats: prev?.id === s.id ? get().stats : { prompt: s.context_tokens, genTokS: 0, cached: 0 },
      });
      if (s.project !== get().project) set({ project: s.project });
      wsSend({ type: "list_sessions", project: s.project });
      break;
    }
    case "event": {
      const ev: GolemEvent = m.event;
      if (ev.session_id !== get().session?.id) break;
      if (ev.kind === "model.usage" && !(ev.agent_id ?? "main").startsWith("sub:")) {
        const p = ev.payload as Record<string, number>;
        set({ stats: { prompt: p.prompt_tokens + p.completion_tokens, genTokS: p.gen_tok_s, cached: p.cached_tokens } });
      }
      pendingEvents.push(ev);
      if (!flushScheduled) {
        flushScheduled = true;
        requestAnimationFrame(() => {
          flushScheduled = false;
          const evs = pendingEvents;
          pendingEvents = [];
          let items = get().items;
          for (const e of evs) if (e.session_id === get().session?.id) items = applyEvent(items, e);
          if (items !== get().items) set({ items });
        });
      }
      break;
    }
    case "approval_request":
      set({ approvals: [...get().approvals, m] });
      break;
    case "approval_resolved":
      set({ approvals: get().approvals.filter((a) => a.request_id !== m.request_id) });
      break;
    case "run_started":
      set({ running: m.session_id });
      break;
    case "run_finished": {
      const mine = m.session_id === get().session?.id;
      set({ running: null, planReady: mine && !!m.outcome?.plan_ready });
      const s = get().session;
      // po běhu načíst uložený stav (sjednotí stream s historií)
      if (mine && s) wsSend({ type: "open_session", project: s.project, session_id: s.id });
      const stop: string | undefined = m.outcome?.stop;
      if (mine && stop === "Cancelled") set({ notice: "Zastaveno. Rozpracovaná odpověď se neuložila." });
      else if (mine && stop && stop !== "Completed") set({ notice: `Agent skončil předčasně (${stop}).` });
      break;
    }
    case "error":
      if (String(m.message).includes("nenalezena")) localStorage.removeItem("golem.session");
      set({ notice: m.message, items: get().items.filter((i) => !(i.kind === "user" && i.pending)) });
      break;
  }
}
