import { MAX_IMAGES, prepareImage } from "./images";
import { create } from "zustand";
import { getConnection, openSocket, phone, type Socket } from "./connection";
import { applyEvent, fromMessages, type GolemEvent, type Item, type UiMessage } from "./items";
import { useMemory } from "./memory";
import type { SettingsTab } from "./components/Settings";
import { panel, settlePanel, type CloudModel, type ModelsState } from "./panels";
import { LOCALE, applyLanguage, td, tr } from "./i18n";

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
  voice?: string | null;
  /** osobnost nových chatů podle Nastavení */
  default?: boolean;
}
export interface LocalModel {
  id: string;
  name: string;
  ram_gb: number;
  running: boolean;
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
  /** Cloudový model chatu; null = lokální. */
  model: string | null;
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
  /** GPU arbiter: kdo má grafiku půjčenou a které modely jsou kvůli tomu odložené. */
  gpu_lease?: {
    lease: { kind: string; owner: string; ready: boolean; held_s: number } | null;
    queue: { id: number; kind: string; owner: string }[];
    evicted: string[];
    restoring: boolean;
  } | null;
  /** gen/prefill = průměr od startu llama-serveru (z čítačů v /metrics). */
  llm: { state?: string | null; reason?: string | null; url: string; up: boolean; gen_tok_s: number | null; prefill_tok_s: number | null; metrics: Record<string, number> };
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
    /** Uživatel si vybral vlastní místo. */
    own_dir: boolean;
    /** Disk se zálohami je připojený. */
    reachable: boolean;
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

/** Co je v hlavní ploše. */
export type View = "chat" | "monitor" | "memory" | "routines" | "skills" | "evolve" | "train" | "documents" | "modules" | "settings";
/** Panely vpravo; jde jich mít otevřených víc. */
export type DockPanel = "plan" | "processes" | "context" | "connectors" | "images" | "changes" | "browser";

/** Zadání nového chatu, dokud není odeslané (relace vznikne až s první zprávou). */
interface Draft {
  mode: string;
  /** Cloudový model nového chatu; null = lokální. */
  model: string | null;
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
  /** Chaty projektů, které jsou rozbalené v levém panelu. */
  sessions: Record<string, SessionSummary[]>;
  expanded: string[];
  toggleProject: (path: string, open?: boolean) => void;
  renameSession: (id: string, project: string, title: string) => void;
  archiveSession: (id: string, project: string) => void;
  /** Projekt pryč ze seznamu (chaty do archivu, složka na disku zůstane). */
  removeProject: (project: Project) => void;
  session: SessionView | null;
  draft: Draft;
  /** Zprávy, které se odešlou, až agent skončí (podle relace). */
  queue: { session_id: string; text: string; voice?: boolean; images?: string[] }[];
  /** Obrázky připravené k příští zprávě (data URL). */
  attached: string[];
  attach: (files: Blob[]) => Promise<void>;
  detach: (index: number) => void;
  unqueue: (index: number) => void;
  /** Text vložený do pole zprávy odjinud (návrh, úprava obrázku). */
  insert: string | null;
  setInsert: (text: string | null) => void;
  items: Item[];
  running: string | null;
  /** Chat, kterému odešla zpráva a démon ještě nepotvrdil začátek práce. */
  starting: string | null;
  approvals: Approval[];
  planReady: boolean;
  stats: { prompt: number; genTokS: number; cached: number };
  notice: string | null;
  monitor: MonitorSnapshot | null;
  monitorHistory: MonitorPoint[];
  view: View;
  setView: (view: View) => void;
  /** Stránky, ze kterých se přišlo na tu současnou. */
  past: View[];
  back: () => void;
  dock: DockPanel[];
  toggleDock: (panel: DockPanel) => void;
  /** Záloha: běží / výsledek poslední ruční zálohy. */
  backupBusy: boolean;
  backupNote: { ok: boolean; text: string } | null;
  backupNow: () => void;
  /** Upozornění od démonu (notifikace) – zobrazená v okně. */
  toasts: Toast[];
  dismissToast: (id: number) => void;
  openToast: (t: Toast) => void;
  connect: () => Promise<void>;
  /** Vybere projekt pro nový chat. */
  selectProject: (path: string) => void;
  newSession: (project?: string) => void;
  selectPersona: (id: string | null) => void;
  openSession: (id: string, project?: string) => void;
  /** `voice` = řečeno nahlas; odpověď bude krátká a přečte se. */
  send: (text: string, voice?: boolean, images?: string[]) => void;
  /** Model si začátek příštího chatu (projekt a osobnost) přečte předem. */
  announceNext: () => void;
  /** Kolik tokenů zadání nebo rozhovoru už model přečetl; null = nic delšího nečte. */
  reading: { done: number; total: number } | null;
  /** Uživatel ještě mluví: lokální model si začne číst, co zatím zaznělo. */
  prepare: (text: string) => void;
  /**
   * Větev chatu od zadání na místě `at` (původní chat zůstane). S `message` se místo něj hned
   * odešle nové, jinak se původní text vloží do pole zprávy. `files` vrátí i soubory.
   */
  branch: (at: number, message: { text: string; images?: string[] } | null, files?: boolean) => Promise<void>;
  /** Právě se zakládá větev. */
  branching: boolean;
  cancel: () => void;
  setMode: (mode: string) => void;
  /** Režim, ve kterém začíná nový chat (Nastavení, Práce agenta). */
  defaultMode: string;
  setDefaultMode: (mode: string) => void;
  /** Modely na výběr u zprávy: název lokálního a připojené cloudové. */
  models: { local: string | null; installed: LocalModel[]; ram_gb: number | null; cloud: CloudModel[] };
  /** Lokální model, na který se právě přepíná. */
  switching: { id: string; name: string } | null;
  chooseLocal: (id: string) => void;
  loadModels: () => void;
  setModel: (id: string | null) => void;
  settingsTab: SettingsTab;
  answer: (requestId: string, answer: "once" | "session" | "deny") => void;
  approvePlan: (mode: string) => void;
  dismissPlan: () => void;
  loadItems: (items: Item[]) => void;
}

let ws: Socket | null = null;
// eventy běhu se slévají do jedné aktualizace na snímek (stream nezahltí React)
let pendingEvents: GolemEvent[] = [];
let flushScheduled = false;
let connecting = false;
let retry = 0;
let monitorTimer: ReturnType<typeof setTimeout> | null = null;
const MONITOR_HISTORY = 150;

/** V jakém stavu je hlavní model; null = zatím nevíme. */
export function modelState(m: MonitorSnapshot | null): "ready" | "loading" | "paused" | "failed" | "missing" | "off" | null {
  if (!m) return null;
  switch (m.llm.state) {
    case "stopped":
    case "starting":
    case "restarting":
      return "loading";
    case "paused":
      return "paused";
    case "failed":
    case "missing":
      return m.llm.state;
    case "disabled":
      return m.llm.up ? "ready" : "off";
    default:
      return "ready";
  }
}

/** Monitoring: s otevřeným panelem každé 2 s, jinak každých 10 s (stavový řádek). */
function scheduleMonitor(get: () => State) {
  if (monitorTimer) clearTimeout(monitorTimer);
  monitorTimer = setTimeout(
    () => {
      if (ws?.readyState === WebSocket.OPEN) wsSend({ type: "monitor" });
      scheduleMonitor(get);
    },
    get().view === "monitor" || (modelState(get().monitor) ?? "ready") !== "ready" ? 2000 : 10000,
  );
}

export type Toast = {
  id: number;
  kind: string;
  level: "info" | "warn" | "error";
  title: string;
  body: string;
  session_id: string | null;
  action?: { label: string; run: () => void };
};

let toastSeq = 0;
function pushToast(set: Set, get: Get, t: Omit<Toast, "id">) {
  const id = ++toastSeq;
  set({ toasts: [...get().toasts.slice(-3), { ...t, id }] });
  setTimeout(() => get().dismissToast(id), t.level === "error" ? 20000 : 9000);
}
/** Upozornění přímo z okna, bez démona. */
export const notify = (level: Toast["level"], title: string, body = "") => pushToast(useGolem.setState, useGolem.getState, { kind: "ui", level, title, body, session_id: null });

/** Čeká se na otevření relace vybrané uživatelem (ne na opožděnou odpověď). */
let pendingOpen = false;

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

/** Cesty z různých zdrojů porovnávat bez ohledu na lomítka. */
export const samePath = (a: string | null | undefined, b: string | null | undefined) => (a ?? "").replace(/\//g, "\\").toLowerCase() === (b ?? "").replace(/\//g, "\\").toLowerCase();

function stored<T>(key: string, fallback: T): T {
  try {
    return JSON.parse(localStorage.getItem(key) ?? "") as T;
  } catch {
    return fallback;
  }
}
/** První zpráva nového chatu čeká, až démon relaci založí. */
/** Data URL → čistý base64 pro démona. */
const base64 = (url: string) => url.slice(url.indexOf(",") + 1);

let firstMessage: { text: string; mode: string; voice: boolean; images: string[] } | null = null;

export const useGolem = create<State>((set, get) => ({
  link: "connecting",
  linkError: null,
  projects: [],
  project: localStorage.getItem("golem.project"),
  personas: [],
  persona: localStorage.getItem("golem.persona"),
  sessions: {},
  expanded: stored<string[]>("golem.expanded", []),
  toggleProject: (path, open) => {
    const has = get().expanded.some((p) => samePath(p, path));
    const want = open ?? !has;
    if (want) wsSend({ type: "list_sessions", project: path });
    if (want === has) return;
    const expanded = want ? [...get().expanded, path] : get().expanded.filter((p) => !samePath(p, path));
    localStorage.setItem("golem.expanded", JSON.stringify(expanded));
    set({ expanded });
  },
  renameSession: (id, project, title) => {
    const s = get().session;
    if (s?.id === id) set({ session: { ...s, title } });
    panel({ op: "rename_session", session_id: id, title })
      .catch((e: Error) => set({ notice: tr("Přejmenování se nepovedlo: {0}", e.message) }))
      .finally(() => wsSend({ type: "list_sessions", project }));
  },
  archiveSession: (id, project) => {
    panel({ op: "archive_session", session_id: id, archived: true })
      .then(() => {
        if (get().session?.id === id) get().newSession(project);
        const undo = () =>
          panel({ op: "archive_session", session_id: id, archived: false }).then(() => {
            wsSend({ type: "list_sessions", project });
            wsSend({ type: "list_projects" });
          });
        pushToast(set, get, { kind: "archive", level: "info", title: tr("Chat je v archivu"), body: "", session_id: null, action: { label: tr("Vrátit"), run: undo } });
      })
      .catch((e: Error) => set({ notice: tr("Archivace se nepovedla: {0}", td(e.message)) }))
      .finally(() => {
        wsSend({ type: "list_sessions", project });
        wsSend({ type: "list_projects" });
      });
  },
  removeProject: ({ path, name }) => {
    panel<{ session_ids: string[] }>({ op: "remove_project", project: path })
      .then(({ session_ids }) => {
        if (samePath(get().session?.project ?? get().project, path)) {
          const next = get().projects.find((p) => !samePath(p.path, path));
          if (!next) {
            localStorage.removeItem("golem.project");
            set({ project: null });
          }
          get().newSession(next?.path);
        }
        const undo = () =>
          panel({ op: "restore_sessions", session_ids }).then(() => {
            wsSend({ type: "list_projects" });
            wsSend({ type: "list_sessions", project: path });
          });
        pushToast(set, get, { kind: "archive", level: "info", title: tr("Projekt {0} je odstraněný ze seznamu", name), body: tr("Složka na disku zůstala."), session_id: null, action: session_ids.length ? { label: tr("Vrátit"), run: undo } : undefined });
      })
      .catch((e: Error) => set({ notice: tr("Projekt se nepovedlo odstranit: {0}", td(e.message)) }))
      .finally(() => wsSend({ type: "list_projects" }));
  },
  session: null,
  defaultMode: "ask",
  setDefaultMode: (mode) => {
    const { defaultMode, draft } = get();
    // co si uživatel u rozepsaného chatu přepnul, zůstane
    set({ defaultMode: mode, ...(draft.mode === defaultMode ? { draft: { ...draft, mode } } : {}) });
  },
  draft: { mode: "ask", model: null },
  queue: [],
  attached: [],
  attach: async (files) => {
    for (const f of files) {
      if (get().attached.length >= MAX_IMAGES) {
        set({ notice: tr("K jedné zprávě jde přiložit nejvýš {0} obrázků.", MAX_IMAGES) });
        return;
      }
      try {
        const image = await prepareImage(f);
        set({ attached: [...get().attached, image] });
      } catch (e) {
        set({ notice: (e as Error).message });
      }
    }
  },
  detach: (index) => set({ attached: get().attached.filter((_, i) => i !== index) }),
  unqueue: (index) => set({ queue: get().queue.filter((_, i) => i !== index) }),
  insert: null,
  setInsert: (insert) => set({ insert }),
  items: [],
  running: null,
  starting: null,
  approvals: [],
  planReady: false,
  stats: { prompt: 0, genTokS: 0, cached: 0 },
  notice: null,
  monitor: null,
  monitorHistory: [],
  view: "chat",
  dock: stored<DockPanel[]>("golem.dock", []),
  backupBusy: false,
  backupNote: null,
  toasts: [],
  dismissToast: (id) => set({ toasts: get().toasts.filter((t) => t.id !== id) }),
  openToast: (t) => {
    get().dismissToast(t.id);
    if (!t.session_id) return;
    const id = t.session_id;
    const project = Object.entries(get().sessions).find(([, list]) => list.some((s) => s.id === id))?.[0];
    if (project) get().openSession(id, project);
  },
  backupNow: () => {
    set({ backupBusy: true, backupNote: null });
    wsSend({ type: "backup_now" });
  },
  past: [],
  back: () => {
    const past = [...get().past];
    const view = past.pop() ?? "chat";
    get().setView(view);
    set({ past });
  },
  setView: (view) => {
    const { view: from, past } = get();
    if (view !== from) set({ view, past: view === "chat" ? [] : [...past, from].slice(-20) });
    if (view === "memory") useMemory.getState().refresh();
    if (view === "monitor") wsSend({ type: "monitor" });
    scheduleMonitor(get);
  },
  toggleDock: (p) => {
    const dock = get().dock.includes(p) ? get().dock.filter((x) => x !== p) : [...get().dock, p];
    localStorage.setItem("golem.dock", JSON.stringify(dock));
    set({ dock });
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
      set({ link: "unauthorized", linkError: tr("Chybí token démona (data/auth.token). Démon ho vytvoří při startu.") });
      setTimeout(() => get().connect(), 3000);
      return;
    }
    const sock = openSocket(conn);
    ws = sock;
    let opened = false;
    sock.onopen = () => {
      opened = true;
      retry = 0;
      set({ link: "open", linkError: null });
      wsSend({ type: "list_projects" });
      wsSend({ type: "list_personas" });
      wsSend({ type: "monitor" });
      get().loadModels();
      scheduleMonitor(get);
      reportFocus();
      if (get().view === "memory") useMemory.getState().refresh();
      const { project, session } = get();
      get().announceNext();
      if (project) get().toggleProject(project, true);
      for (const p of get().expanded) if (!samePath(p, project)) wsSend({ type: "list_sessions", project: p });
      const last = localStorage.getItem("golem.session");
      if (session) wsSend({ type: "open_session", project: session.project, session_id: session.id });
      else if (project && last) wsSend({ type: "open_session", project, session_id: last });
    };
    sock.onclose = () => {
      if (ws !== sock) return;
      // odmítnutý token a vypnutý démon vypadají pro WebSocket stejně → zeptat se, jestli port žije
      set({ starting: null, reading: null });
      if (opened || phone) set({ link: "closed" });
      else
        fetch(conn.url.replace(/^ws/, "http").replace(/\/ws$/, "/health"), { mode: "no-cors" }).then(
          () => ws === sock && get().link !== "open" && set({ link: "unauthorized" }),
          () => ws === sock && get().link !== "open" && set({ link: "closed" }),
        );
      // démon mohl jen restartovat – zkusit znovu brzy (je na tomtéž počítači)
      const delay = Math.min(4000, 500 * 2 ** retry++);
      setTimeout(() => get().connect(), delay);
    };
    sock.onmessage = (ev) => handle(JSON.parse(ev.data), set, get);
  },

  selectProject: (path) => {
    localStorage.setItem("golem.project", path);
    set({ project: path });
    get().toggleProject(path, true);
    get().announceNext();
  },

  newSession: (project) => {
    if (project) get().selectProject(project);
    localStorage.removeItem("golem.session");
    set({ draft: { ...get().draft, mode: get().defaultMode }, session: null, items: [], notice: null, planReady: false, view: "chat", past: [], stats: { prompt: 0, genTokS: 0, cached: 0 } });
  },

  selectPersona: (id) => {
    const s = get().session;
    if (s) {
      const to = id ?? get().personas.find((p) => p.default)?.id;
      if (!to || to === s.persona?.id) return;
      panel<SessionView>({ op: "set_persona", session_id: s.id, persona: to })
        .then((v) => {
          const now = get().session;
          if (now?.id === v.id) set({ session: { ...now, persona: v.persona }, notice: null });
        })
        .catch((e: Error) => set({ notice: td(e.message) }));
      return;
    }
    if (id) localStorage.setItem("golem.persona", id);
    else localStorage.removeItem("golem.persona");
    set({ persona: id });
    get().announceNext();
  },

  reading: null,
  announceNext: () => {
    const { project, persona, draft } = get();
    if (project && !draft.model) wsSend({ type: "next_chat", project, persona: persona ?? undefined });
  },

  openSession: (id, project) => {
    const path = project ?? get().project;
    if (!path) return;
    if (!samePath(path, get().project)) get().selectProject(path);
    firstMessage = null;
    pendingOpen = true;
    set({ notice: null, planReady: false, view: "chat", past: [] });
    wsSend({ type: "open_session", project: path, session_id: id });
  },

  send: (text, voice = false, images = []) => {
    const s = get().session;
    if (!text.trim() && !images.length) return;
    if (!s && firstMessage) {
      // chat se teprve zakládá
      set({ insert: text, attached: [...get().attached, ...images] });
      return;
    }
    if (s && (get().running || get().starting)) {
      set({ queue: [...get().queue, { session_id: s.id, text, voice, images }] });
      return;
    }
    if (!s) {
      // nový chat: relace vznikne teď a zpráva se odešle, jakmile ji démon založí
      const { project, persona, draft } = get();
      if (!project) return;
      firstMessage = { text, mode: draft.mode, voice, images };
      set({ items: [{ kind: "user", id: "pending-first", text, images, pending: true }], notice: null });
      wsSend({ type: "open_session", project, persona: persona ?? undefined, model: draft.model ?? undefined });
      return;
    }
    set({
      items: [...get().items, { kind: "user", id: `pending-${Date.now()}`, text, images, pending: true }],
      planReady: false,
      notice: null,
      starting: s.id,
    });
    wsSend({ type: "send_message", session_id: s.id, text, voice, images: images.map(base64) });
  },

  prepare: (text) => {
    const { session: s, project, persona, draft, running, starting } = get();
    if (running || starting || firstMessage || (s ? s.model : draft.model)) return;
    const to = s?.project ?? project;
    if (to) wsSend({ type: "prepare", session_id: s?.id, project: to, persona: persona ?? undefined, text });
  },

  branching: false,
  branch: async (at, message, files = false) => {
    const s = get().session;
    if (!s || get().branching || get().running === s.id || get().starting) return;
    set({ branching: true, notice: null });
    try {
      const r = await panel<{ session_id: string; prompt: string | null; restored: string[]; failed: string[] }>({ op: "branch_session", session_id: s.id, at, files });
      // uživatel mezitím odešel jinam: větev zůstane v seznamu
      if (get().session?.id !== s.id) return wsSend({ type: "list_sessions", project: s.project });
      get().openSession(r.session_id, s.project);
      if (message) firstMessage = { text: message.text, mode: s.mode, voice: false, images: message.images ?? [] };
      else if (s.mode !== "ask") wsSend({ type: "set_mode", session_id: r.session_id, mode: s.mode });
      if (r.failed.length) set({ notice: tr("Některé soubory se nevrátily: {0}", r.failed.join(", ")) });
      else if (files) pushToast(set, get, { kind: "branch", level: "info", title: r.restored.length ? tr("Soubory jsou vrácené") : tr("Žádný soubor se vracet nemusel"), body: r.restored.join(", "), session_id: null });
    } catch (e) {
      set({ notice: tr("Nepovedlo se to: {0}", td((e as Error).message)) });
    } finally {
      set({ branching: false });
    }
  },

  cancel: () => {
    const s = get().session;
    if (s) wsSend({ type: "cancel", session_id: s.id });
  },

  setMode: (mode) => {
    const s = get().session;
    // přepnutí platí pro tenhle chat, další začne ve výchozím režimu
    if (s) wsSend({ type: "set_mode", session_id: s.id, mode });
    else set({ draft: { ...get().draft, mode } });
  },

  models: { local: null, installed: [], ram_gb: null, cloud: [] },
  switching: null,
  loadModels: () => {
    panel<ModelsState>({ op: "models" })
      .then((m) => {
        const local = m.items.find((i) => i.id === m.running)?.name ?? null;
        const draft = get().draft;
        // odpojený účet: nový chat zpátky na lokální model
        const gone = draft.model && !m.cloud.some((c) => c.id === draft.model);
        const installed = m.items.filter((i) => i.model && i.installed).map((i) => ({ id: i.id, name: i.name, ram_gb: i.ram_gb, running: i.id === m.running }));
        if (get().switching?.id === m.running) set({ switching: null });
        set({ models: { local, installed, ram_gb: m.ram_gb, cloud: m.cloud }, ...(gone ? { draft: { ...draft, model: null } } : {}) });
      })
      .catch(() => {});
  },
  chooseLocal: (id) => {
    const target = get().models.installed.find((m) => m.id === id);
    if (!target) return;
    // chat s cloudovým modelem se vrací na lokální
    if (get().session ? get().session!.model : get().draft.model) get().setModel(null);
    if (target.running) return;
    set({ switching: { id, name: target.name }, notice: null });
    panel({ op: "model_use", id }).catch((e: Error) => {
      // spojení se restartem přeruší, to není chyba
      if (get().link === "open") set({ switching: null, notice: td(e.message) });
    });
  },
  setModel: (id) => {
    const s = get().session;
    if (!s) return set({ draft: { ...get().draft, model: id } });
    panel<SessionView>({ op: "set_model", session_id: s.id, model: id })
      .then((v) => {
        const now = get().session;
        if (now?.id === v.id) set({ session: { ...now, model: v.model, ctx_size: v.ctx_size } });
      })
      .catch((e: Error) => set({ notice: e.message }));
  },
  settingsTab: "general",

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

/** Obsazený kontext podle posledního tahu hlavního agenta v eventech. */
function usageOf(events: GolemEvent[] | null | undefined): State["stats"] | null {
  const ev = events?.findLast((e) => e.kind === "model.usage" && !(e.agent_id ?? "main").startsWith("sub:"));
  if (!ev) return null;
  const p = ev.payload as Record<string, number>;
  return { prompt: p.prompt_tokens + p.completion_tokens, genTokS: p.gen_tok_s, cached: p.cached_tokens };
}

type Set = (p: Partial<State>) => void;
type Get = () => State;

/** Odešle zprávu, která čekala, až Golem skončí. */
function sendQueued(index: number, set: Set, get: Get) {
  const q = get().queue[index];
  get().unqueue(index);
  if (q.session_id === get().session?.id) set({ items: [...get().items, { kind: "user", id: `pending-${Date.now()}`, text: q.text, images: q.images, pending: true }] });
  set({ starting: q.session_id });
  wsSend({ type: "send_message", session_id: q.session_id, text: q.text, voice: !!q.voice, images: (q.images ?? []).map(base64) });
}

// eslint-disable-next-line @typescript-eslint/no-explicit-any
type Listener = (m: any) => void;
const listeners: Listener[] = [];
/** Další posluchač zpráv démona (hlas). */
export const onServer = (l: Listener) => void listeners.push(l);

// eslint-disable-next-line @typescript-eslint/no-explicit-any
function handle(m: any, set: Set, get: Get) {
  for (const l of listeners) l(m);
  switch (m.type) {
    case "hello":
      // čekající schválení pošle démon hned po pozdravu znovu, staré žádosti už neplatí
      set({ running: m.running ?? null, approvals: [] });
      get().setDefaultMode(m.default_mode ?? "ask");
      // telefon mohl konec běhu na pozadí propásnout; co čeká ve frontě, se pošle teď
      if (phone && !m.running && get().queue.length) sendQueued(0, set, get);
      // jazyk drží konfigurace démona, okno se mu přizpůsobí (první spuštění po instalaci)
      if (m.language && applyLanguage(m.language)) return;
      break;
    case "projects": {
      // rozbalený projekt, který už v seznamu není (odstraněný), si okno nemá dál pamatovat
      const { project, expanded } = get();
      const kept = expanded.filter((x) => samePath(x, project) || (m.projects as Project[]).some((p) => samePath(p.path, x)));
      if (kept.length < expanded.length) localStorage.setItem("golem.expanded", JSON.stringify(kept));
      set({ projects: m.projects, expanded: kept });
      break;
    }
    case "notification": {
      const n = m.notification;
      // schvalování má vlastní dialog; otevřená relace v okně s fokusem nepotřebuje upozornění
      if (n.kind === "approval") break;
      if (n.session_id && n.session_id === get().session?.id && document.hasFocus() && get().view === "chat") break;
      pushToast(set, get, { kind: n.kind, level: n.level, title: td(n.title), body: td(n.body), session_id: n.session_id ?? null });
      break;
    }
    case "memory":
    case "memory_consolidated":
      useMemory.getState().receive(m);
      break;
    case "panel":
      settlePanel(m.req, m.result);
      break;
    case "backup_started":
      set({ backupBusy: true, backupNote: null });
      break;
    case "backup_finished": {
      const r = m.result;
      const mb = (b: number) => (b / 1048576).toLocaleString(LOCALE, { maximumFractionDigits: 1 });
      set({
        backupBusy: false,
        backupNote: m.ok
          ? { ok: true, text: tr("Záloha {0} hotová: {1} souborů, {2} MB za {3} s.", r.info.id, r.info.files, mb(r.info.bytes), r.elapsed_s.toLocaleString(LOCALE, { maximumFractionDigits: 1 })) }
          : { ok: false, text: tr("Záloha selhala: {0}", r.error) },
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
      {
        const cur = get().session;
        const now = cur && (m.sessions as SessionSummary[]).find((s) => s.id === cur.id);
        set({
          sessions: { ...get().sessions, [m.project]: m.sessions },
          ...(now && now.title !== cur.title ? { session: { ...cur, title: now.title } } : {}),
        });
      }
      break;
    case "session": {
      const s: SessionView = m.session;
      const prev = get().session;
      // odpověď na relaci, od které uživatel mezitím odešel na nový chat
      if (!prev && !firstMessage && !localStorage.getItem("golem.session") && !pendingOpen) break;
      pendingOpen = false;
      // snímek relace je novější než eventy čekající na snímek – ty už obsahuje
      pendingEvents = [];
      localStorage.setItem("golem.session", s.id);
      let items = fromMessages(s.messages);
      for (const ev of s.live_events ?? []) items = applyEvent(items, ev);
      // zpráva na cestě (běh ještě nezačal) v uloženém stavu není
      if (get().starting === s.id && !s.running) items = [...items, ...get().items.filter((i) => i.kind === "user" && i.pending)];
      set({
        session: s,
        items,
        running: s.running ? s.id : get().running === s.id ? null : get().running,
        stats: usageOf(s.live_events) ?? (prev?.id === s.id ? get().stats : { prompt: s.context_tokens, genTokS: 0, cached: 0 }),
      });
      if (!samePath(s.project, get().project)) get().selectProject(s.project);
      if (firstMessage) {
        const first = firstMessage;
        firstMessage = null;
        if (first.mode !== s.mode) wsSend({ type: "set_mode", session_id: s.id, mode: first.mode });
        get().send(first.text, first.voice, first.images);
        wsSend({ type: "list_projects" });
      }
      wsSend({ type: "list_sessions", project: s.project });
      break;
    }
    case "reading":
      set({ reading: m.total > 0 ? { done: m.done, total: m.total } : null });
      break;
    case "event": {
      const ev: GolemEvent = m.event;
      if (ev.session_id !== get().session?.id) break;
      if (get().reading && ev.kind.endsWith(".delta")) set({ reading: null });
      if (ev.kind === "model.usage" && !(ev.agent_id ?? "main").startsWith("sub:")) {
        set({ stats: usageOf([ev]) ?? get().stats });
      }
      // uživatel chtěl stránku vidět: ukáže se v panelu, ne v novém okně
      if (ev.kind === "tool.call.finished" && ev.payload.tool === "browser_open" && !get().dock.includes("browser"))
        panel<{ wanted: boolean }>({ op: "browser_wanted" })
          .then((r) => r.wanted && !get().dock.includes("browser") && get().toggleDock("browser"))
          .catch(() => {});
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
      set({ running: m.session_id, starting: null });
      if (m.session_id === get().session?.id) wsSend({ type: "list_sessions", project: get().session!.project });
      break;
    case "run_finished": {
      const mine = m.session_id === get().session?.id;
      set({ running: null, starting: null, reading: null, planReady: mine && !!m.outcome?.plan_ready });
      const s = get().session;
      wsSend({ type: "list_projects" });
      // po běhu načíst uložený stav (sjednotí stream s historií)
      if (mine && s) wsSend({ type: "open_session", project: s.project, session_id: s.id });
      const stop: string | undefined = m.outcome?.stop;
      if (mine && stop === "Cancelled") set({ notice: tr("Zastaveno. Rozpracovaná odpověď se neuložila.") });
      else if (mine && stop && stop !== "Completed") set({ notice: tr("Agent skončil předčasně ({0}).", stop) });
      // zprávy napsané během práce; po zastavení nebo chybě čekají na uživatele
      const next = get().queue.findIndex((q) => q.session_id !== m.session_id || stop === "Completed");
      if (next >= 0) sendQueued(next, set, get);
      break;
    }
    case "error":
      if (/^relace .*(nenalezena|neexistuje)/.test(String(m.message)) && localStorage.getItem("golem.session")) {
        // naposledy otevřený chat už není (smazaný, nebo patří jiné instalaci): začít novým, bez hlášky
        localStorage.removeItem("golem.session");
        if (!get().session && !get().items.length) break;
      }
      // po startu: složka naposledy otevřeného chatu mezitím zmizela – taky začít novým, bez hlášky
      if (/^složka .* neexistuje$/s.test(String(m.message)) && localStorage.getItem("golem.session") && !get().session && !get().items.length) {
        localStorage.removeItem("golem.session");
        break;
      }
      firstMessage = null;
      {
        // neodeslaná zpráva zpátky do pole, ať se neztratí
        const lost = get().items.filter((i) => i.kind === "user" && i.pending);
        set({
          starting: null,
          notice: td(m.message),
          items: get().items.filter((i) => !lost.includes(i)),
          ...(lost.length ? { insert: lost.map((i) => (i.kind === "user" ? i.text : "")).join("\n\n"), attached: [...lost.flatMap((i) => (i.kind === "user" ? (i.images ?? []) : [])), ...get().attached] } : {}),
        });
      }
      break;
  }
}
