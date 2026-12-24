// Panel Paměť (docs/12, docs/06 kap. 9): stav a komunikace s démonem (zprávy `memory`
// a `memory_consolidate`). Odpovědi se párují přes `req`; zastaralé výpisy se zahodí.
import { create } from "zustand";
import { useGolem, wsSend } from "./store";
import { LOCALE, lang, tr } from "./i18n";

export interface MemoryItem {
  rid: number;
  id: string;
  short: string;
  kind: string;
  scope: string;
  content: string;
  importance: number;
  confidence: number;
  strength: number;
  valence: string;
  pinned: boolean;
  status: "active" | "archived" | "superseded";
  created_at: string;
  tags: string[];
  uses: number;
  last_access: string | null;
}
/** Rozhovor, ze kterého nevznikla vzpomínka: údaj zjištěný nástrojem, nebo jen tvrzení agenta. */
export interface MemoryRecord {
  rid: number;
  id: string;
  short: string;
  session_id: string | null;
  text: string;
  created_at: string;
  scope: string | null;
  origin: "tools" | "claim";
  source: string | null;
  used_at: string | null;
  uses: number;
  hidden: boolean;
}
export interface MemoryEdge {
  kind: string;
  weight: number;
  direction: "in" | "out";
  other: { id: string; short: string; kind: string; status: string; content: string; scope: string };
}
export interface MemoryNode extends MemoryItem {
  summary: string | null;
  updated_at: string;
  valid_from: string | null;
  valid_to: string | null;
  session_id: string | null;
  provenance: Record<string, unknown>;
  entities: string[];
  has_vector: boolean;
  /** Původní znění rozhovorů, ze kterých vzpomínka vychází (nejnovější první). */
  episodes?: { id: string; session_id: string | null; text: string; created_at: string }[];
  edges: MemoryEdge[];
  access: { counts: Record<string, number>; recent: { at: string; kind: string }[] };
}
export interface ConsolidationReport {
  since: string;
  dry_run: boolean;
  missing_vectors: number;
  reembedded: number;
  clusters: { scope: string; ids: string[] }[];
  reflections: string[];
  reinforced: string[];
  skipped: number;
  contradictions: { ids: string[]; description: string }[];
  archived: string[];
  /** [stará, nová] – změny nalezené až při porovnání ve spánku. */
  superseded?: [string, string][];
  llm_calls: number;
  errors: string[];
  /** Prošlé záznamy rozhovorů. */
  expired_records?: number;
}
export interface MemoryOverview {
  stats: {
    records?: number;
    status: Record<string, number>;
    kind: Record<string, number>;
    scope: Record<string, number>;
    edges: number;
    pinned: number;
    indexed: number;
    missing_vectors: number;
  };
  timeline: { day: string; kinds: Record<string, number> }[];
  usage: { days: number; access: Record<string, { count: number; memories: number }>; cite_rate: number | null };
  embedder: boolean;
  consolidation: { cron: string | null; idle_min: number; last: string | null; last_report: ConsolidationReport | null; next: string | null };
}
export interface MemoryFilter {
  text: string;
  scope: string;
  kind: string;
  status: string;
  pinned: boolean;
}

type Pending = "overview" | "browse" | "more" | "node" | "edit" | "forget_record" | "cite";

/** Hodnota filtru Stav, která místo vzpomínek vypíše záznamy rozhovorů. */
export const RECORDS = "records";

interface MemoryState {
  overview: MemoryOverview | null;
  filter: MemoryFilter;
  items: MemoryItem[];
  next: number | null;
  loading: boolean;
  selected: string | null;
  detail: MemoryNode | null;
  records: MemoryRecord[];
  record: MemoryRecord | null;
  error: string | null;
  /** Citace z odpovědí: `false` = taková vzpomínka v paměti není. */
  cites: Record<string, boolean>;
  checkCite: (id: string) => void;
  consolidating: "dry" | "run" | null;
  consolidation: { ok: boolean; report: ConsolidationReport | null; error?: string } | null;
  refresh: () => void;
  setFilter: (f: Partial<MemoryFilter>) => void;
  loadMore: () => void;
  select: (id: string | null) => void;
  pin: (pinned: boolean) => void;
  forget: () => void;
  forgetRecord: () => void;
  restore: () => void;
  revise: (content: string) => void;
  consolidate: (dryRun: boolean) => void;
  dismissConsolidation: () => void;
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  receive: (m: any) => void;
}

const EMPTY: MemoryFilter = { text: "", scope: "", kind: "", status: "active", pinned: false };
let seq = 0;
const pending = new Map<number, Pending>();
const citing = new Map<number, string>();
let lastBrowse = 0;
let textTimer: ReturnType<typeof setTimeout> | null = null;

function request(kind: Pending, request: object) {
  const req = ++seq;
  pending.set(req, kind);
  if (kind === "browse") lastBrowse = req;
  wsSend({ type: "memory", req, request });
  return req;
}

function filterArgs(f: MemoryFilter, before?: number | null) {
  return {
    text: f.text.trim() || undefined,
    scope: f.scope || undefined,
    kind: f.kind || undefined,
    status: f.status,
    pinned: f.pinned ? true : undefined,
    before: before ?? undefined,
    limit: 50,
  };
}

function listArgs(f: MemoryFilter, before?: number | null) {
  return f.status === RECORDS
    ? { op: "records", text: f.text.trim() || undefined, scope: f.scope || undefined, before: before ?? undefined }
    : { op: "browse", filter: filterArgs(f, before) };
}

export const useMemory = create<MemoryState>((set, get) => ({
  overview: null,
  filter: EMPTY,
  items: [],
  next: null,
  loading: false,
  selected: null,
  detail: null,
  records: [],
  record: null,
  cites: {},
  checkCite: (id) => {
    if (id in get().cites || [...citing.values()].includes(id)) return;
    citing.set(request("cite", { op: "show", id }), id);
  },
  error: null,
  consolidating: null,
  consolidation: null,

  refresh: () => {
    request("overview", { op: "overview", days: 30 });
    set({ loading: true });
    request("browse", listArgs(get().filter));
    const sel = get().selected;
    if (sel) request("node", { op: "show", id: sel });
  },

  setFilter: (f) => {
    set({ filter: { ...get().filter, ...f } });
    const go = () => {
      set({ loading: true });
      request("browse", listArgs(get().filter));
    };
    // psaní do hledání: dotaz až po krátké pauze
    if (textTimer) clearTimeout(textTimer);
    if ("text" in f) textTimer = setTimeout(go, 220);
    else go();
  },

  loadMore: () => {
    const { next, filter } = get();
    if (next == null) return;
    request("more", listArgs(filter, next));
  },

  select: (id) => {
    set({
      selected: id,
      detail: id && get().detail?.id === id ? get().detail : null,
      record: id && get().record?.id === id ? get().record : null,
      error: null,
    });
    if (id) request("node", { op: "show", id });
  },

  pin: (pinned) => {
    const d = get().detail;
    if (d) request("edit", { op: "pin", id: d.id, pinned });
  },
  forget: () => {
    const d = get().detail;
    if (d) request("edit", { op: "forget", id: d.id });
  },
  forgetRecord: () => {
    const r = get().record;
    if (r) request("forget_record", { op: "forget_record", id: r.id });
  },
  restore: () => {
    const d = get().detail;
    if (d) request("edit", { op: "restore", id: d.id });
  },
  revise: (content) => {
    const d = get().detail;
    if (d && content.trim()) request("edit", { op: "revise", id: d.id, content });
  },

  consolidate: (dryRun) => {
    set({ consolidating: dryRun ? "dry" : "run", consolidation: null });
    wsSend({ type: "memory_consolidate", dry_run: dryRun });
  },
  dismissConsolidation: () => set({ consolidation: null }),

  receive: (m) => {
    if (m.type === "memory_consolidated") {
      set({
        consolidating: null,
        consolidation: m.ok ? { ok: true, report: m.report } : { ok: false, report: null, error: m.report?.error },
      });
      if (m.ok && !m.dry_run) get().refresh();
      return;
    }
    const kind = pending.get(m.req);
    pending.delete(m.req);
    const r = m.result ?? {};
    if (kind === "cite") {
      const id = citing.get(m.req);
      citing.delete(m.req);
      // jiná chyba než „neexistuje“ o citaci nic neříká
      if (id && (!r.error || /neexistuje/.test(r.error))) set({ cites: { ...get().cites, [id]: !r.error } });
      return;
    }
    if (r.error) {
      set({ error: r.error, loading: kind === "browse" ? false : get().loading });
      return;
    }
    switch (kind) {
      case "overview":
        if (r.stats && r.timeline) set({ overview: r });
        break;
      case "browse":
        if (m.req !== lastBrowse || !Array.isArray(r.items)) break;
        set({ ...(get().filter.status === RECORDS ? { records: r.items } : { items: r.items }), next: r.next ?? null, loading: false, error: null });
        break;
      case "more":
        if (get().filter.status === RECORDS) set({ records: [...get().records, ...r.items], next: r.next ?? null });
        else set({ items: [...get().items, ...r.items], next: r.next ?? null });
        break;
      case "forget_record":
        set({ record: null, selected: null, error: null });
        get().refresh();
        break;
      case "node":
      case "edit": {
        if (r.record) {
          set({ record: r.record, detail: null, selected: r.record.id, error: null });
          break;
        }
        const node: MemoryNode | null = r.node;
        if (!node) {
          set({ detail: null, error: tr("Vzpomínka nenalezena.") });
          break;
        }
        set({ detail: node, record: null, selected: node.id, error: null });
        // úprava (nová verze, archiv, připnutí) → obnovit výpis a čísla
        if (kind === "edit") {
          request("overview", { op: "overview", days: 30 });
          request("browse", listArgs(get().filter));
        }
        break;
      }
    }
  },
}));

/** Otevře panel Paměť (volitelně rovnou na vzpomínce – klik na citaci `[m:id]`). */
export function openMemory(id?: string) {
  useGolem.getState().setView("memory");
  if (id) useMemory.getState().select(id);
}

// ——— popisky ———

export const KIND_LABEL: Record<string, string> = {
  episodic: tr("epizoda"),
  semantic: tr("fakt"),
  procedural: tr("postup"),
  preference: tr("preference"),
  entity: tr("entita"),
  reflection: tr("reflexe"),
  working: tr("pracovní"),
};

/** České tvary podle počtu: 1 / 2–4 / 0 a 5+. */
export function plural(n: number, forms: [string, string, string]) {
  const w = n === 1 ? forms[0] : lang === "cs" && n >= 2 && n <= 4 ? forms[1] : forms[2];
  return `${n.toLocaleString(LOCALE)} ${w}`;
}

export const KIND_FORMS: Record<string, [string, string, string]> = {
  episodic: [tr("epizoda"), tr("epizody"), tr("epizod")],
  semantic: [tr("fakt"), tr("fakty"), tr("faktů")],
  procedural: [tr("postup"), tr("postupy"), tr("postupů")],
  preference: [tr("preference"), tr("preference"), tr("preferencí")],
  entity: [tr("entita"), tr("entity"), tr("entit")],
  reflection: [tr("reflexe"), tr("reflexe"), tr("reflexí")],
  working: [tr("pracovní"), tr("pracovní"), tr("pracovních")],
};

export const KIND_PLURAL: Record<string, string> = {
  episodic: tr("epizody"),
  semantic: tr("fakty"),
  procedural: tr("postupy"),
  preference: lang === "en" ? "preferences" : "preference",
  entity: tr("entity"),
  reflection: lang === "en" ? "reflections" : "reflexe",
  working: tr("pracovní"),
};

export const EDGE_LABEL: Record<string, [string, string]> = {
  // [směr ven, směr dovnitř]
  temporal_next: [tr("následuje po ní"), tr("předchází jí")],
  causal: [tr("způsobila"), tr("příčina")],
  semantic: [tr("souvisí"), tr("souvisí")],
  coactivation: [tr("použity spolu"), tr("použity spolu")],
  derived_from: [tr("zobecňuje"), tr("zobecněno v")],
  contradicts: [tr("v rozporu"), tr("v rozporu")],
  supersedes: [tr("nahrazuje"), tr("nahrazena touto")],
  part_of: [tr("součást"), tr("obsahuje")],
  about: [tr("týká se"), tr("zmíněno v")],
  solved_by: [tr("vyřešeno"), tr("řeší")],
  caused_error: [tr("způsobila chybu"), tr("chyba z")],
};

/** Název druhu vazby bez směru (legenda grafu). */
export const EDGE_KIND_NAME: Record<string, string> = {
  temporal_next: tr("časová posloupnost"),
  causal: tr("příčina"),
  semantic: tr("souvislost"),
  coactivation: tr("použity spolu"),
  derived_from: tr("zobecnění"),
  contradicts: tr("rozpor"),
  supersedes: tr("nahrazení"),
  part_of: tr("součást"),
  about: tr("entita"),
  solved_by: tr("řešení"),
  caused_error: tr("chyba"),
};

export const STATUS_LABEL: Record<string, string> = { active: tr("aktivní"), archived: tr("archiv"), superseded: tr("nahrazená") };

export const ACCESS_LABEL: Record<string, string> = {
  written: tr("zapsáno"),
  retrieved: tr("vybaveno"),
  used: tr("citováno"),
  reinforced: tr("posíleno"),
};

export function scopeLabel(scope: string) {
  if (scope === "global") return tr("obecné");
  if (scope === "user") return tr("o uživateli");
  const [k, ...rest] = scope.split(":");
  const v = rest.join(":");
  if (k === "project") return tr("projekt {0}", v.split(/[\\/]/).filter(Boolean).pop() ?? v);
  if (k === "persona") return tr("persona {0}", v);
  if (k === "agent") return tr("agent {0}", v);
  return scope;
}
