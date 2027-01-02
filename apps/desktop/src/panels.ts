// Dotazy panelů na démona (`panel` na /ws) a jejich typy.
import { useEffect, useRef, useState } from "react";
import { useGolem, wsSend } from "./store";
import { td, tr } from "./i18n";

type Waiting = { ok: (v: unknown) => void; fail: (e: Error) => void; timer: ReturnType<typeof setTimeout> };
const waiting = new Map<number, Waiting>();
let seq = 0;

/** Pošle dotaz a počká na odpověď; chyba démona = vyhozená výjimka s jeho textem. */
export function panel<T>(request: { op: string; [k: string]: unknown }): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const req = ++seq;
    const timer = setTimeout(() => {
      waiting.delete(req);
      reject(new Error(tr("démon neodpověděl")));
    }, 20000);
    waiting.set(req, { ok: resolve as (v: unknown) => void, fail: reject, timer });
    wsSend({ type: "panel", req, request });
  });
}

export function settlePanel(req: number, result: { error?: string }) {
  const w = waiting.get(req);
  if (!w) return;
  waiting.delete(req);
  clearTimeout(w.timer);
  if (result && typeof result.error === "string") w.fail(new Error(td(result.error)));
  else w.ok(result);
}

export type Tune = {
  machine: { gpus: [string, number][]; cpu: string; cores: number; ram_gb: number; disk_free: number | null };
  model: { id: string; name: string; installed: boolean; missing_bytes: number } | null;
  /** Název modelu, který je zvolený teď. */
  current: string | null;
  /** Rychlejší model, který by se musel nejdřív stáhnout. */
  better: { id: string; name: string; missing_bytes: number } | null;
  changes: { path: string; from: string | number | boolean; to: string | number | boolean }[];
  warnings: string[];
  /** Ještě se nepoužilo, nebo se změnil počítač. */
  wanted: boolean;
  applied: string | null;
  restart: boolean;
  download: ModelsState["download"];
};

export type ModuleItem = {
  id: string;
  name: string;
  about: string;
  /** Verze v nabídce. */
  version: string;
  homepage: string;
  license: string;
  download: number;
  disk: number;
  examples: string[];
  options: { id: string; name: string; about: string; bytes: number }[];
  /** Nainstalovaná verze. */
  installed: string | null;
  enabled: boolean;
  tools: number | null;
  chosen: string[] | null;
  /** Uživatel si ho zapojil sám, mimo obchod. */
  own: boolean;
  /** Složka s výsledky, když už existuje. */
  output: string | null;
};

export type ModulesState = {
  items: ModuleItem[];
  disk_free: number | null;
  /** Instalace, která běží nebo skončila naposledy. */
  job: { id: string; progress: ModelsState["download"] } | null;
};

/** Komunikátor, přes který jde Golemovi psát. */
export type ChatApp = "telegram" | "discord";

export type ChatLink = {
  token: boolean;
  bot: string | null;
  /** ID bota a aplikace, jen Discord. */
  bot_id: string;
  app_id: string;
  enabled: boolean;
  running: boolean;
  users: { id: string; name: string | null }[];
  /** Jednorázový kód, dokud se čeká na spárování. */
  code: string | null;
  /** Kdo botovi stiskl Start bez kódu a čeká na potvrzení. */
  asking: { id: string; name: string }[];
  project: string | null;
  error: string | null;
};

/** Aplikace v telefonu: spojení, spárované telefony a kód pro další. */
export type PhoneState = {
  enabled: boolean;
  running: boolean;
  error: string | null;
  computer: string;
  port: number;
  /** Mezi adresami je Tailscale. */
  vpn: boolean;
  addresses: string[];
  devices: { id: string; name: string; added: string; last_seen: string | null; online: boolean }[];
  qr: { text: string; left_s: number } | null;
};

export type UpdateState = {
  version: string;
  /** source = složka z gitu, setup = z instalátoru */
  kind: "source" | "setup" | "other";
  checked_at: string | null;
  latest: { version: string; url: string } | null;
  behind: number;
  commits: string[];
  busy: "check" | "install" | null;
  error: string | null;
};

/** Data panelu, která se sama obnovují, dokud je panel otevřený. */
export function usePanel<T>(request: { op: string; [k: string]: unknown } | null, everyMs: number, deps: unknown[] = []) {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  const link = useGolem((s) => s.link);
  const key = JSON.stringify(request);
  const again = useRef<() => void>(() => {});
  useEffect(() => {
    if (link !== "open" || key === "null") return;
    let alive = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const load = () => {
      clearTimeout(timer);
      panel<T>(JSON.parse(key))
        .then((d) => alive && (setData(d), setError(null)))
        .catch((e: Error) => alive && setError(e.message))
        .finally(() => {
          if (alive && everyMs > 0) timer = setTimeout(load, everyMs);
        });
    };
    again.current = load;
    load();
    return () => {
      alive = false;
      clearTimeout(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, everyMs, link, ...deps]);
  return { data, error, reload: () => again.current(), setData };
}

export interface ShellJob {
  id: string;
  session_id: string;
  command: string;
  running: boolean;
  state: string;
  elapsed_s: number;
  tail: string;
}
export interface Processes {
  running_session: string | null;
  shell: ShellJob[];
  agents: { id: string; session_id: string; label: string }[];
  gpu: {
    lease: { kind: string; owner: string; ready: boolean; held_s: number } | null;
    queue: { id: number; kind: string; owner: string }[];
    evicted: string[];
    restoring: boolean;
  } | null;
}
export interface FileChange {
  path: string;
  state: "added" | "modified" | "deleted";
  note?: string;
  added?: number;
  removed?: number;
  lines?: [string, string][];
  cut?: boolean;
}
export interface SubagentInfo {
  session: string;
  agent: string;
  started: string;
  finished: string | null;
  stop: string | null;
}
export interface ContextInfo {
  busy?: boolean;
  tokens: number;
  parts: { kind: string; tokens: number }[];
  tool_names: string[];
  messages: number;
  compactions: number;
  tainted: boolean;
  files: string[];
}
export interface Connector {
  id?: string;
  name: string;
  state: "on" | "off" | "setup" | "error";
  detail: string;
}
export interface Connectors {
  items: Connector[];
  mcp: Connector[];
  skills: { name: string; description: string }[];
}
export interface Routine {
  id: string;
  name: string | null;
  active: boolean;
  schedule: string;
  prompt: string;
  project: string;
  mode: string;
  workflow: string | null;
  next_run: string | null;
  last_run: string | null;
  last_status: string | null;
}
export interface SkillInfo {
  name: string;
  description: string;
  version: number;
  origin: string;
  state: "waiting" | "active" | "external";
  ab: { tasks: number; with_skill: number; without: number; delta: number; ci: [number, number] } | null;
  blocked: string[];
  usage: { count: number; last: string | null };
  chars: number;
  /** Jen pro tyhle modely; prázdné = pro všechny. */
  models: string[];
}
export interface Gap {
  topic: string;
  kind: "kb" | "web" | "skill";
  count: number;
  last: string;
}
export interface SkillsData {
  skills: SkillInfo[];
  gaps: Gap[];
  job: { name: string; topic: string; started: string; log: string[]; state: "running" | "done" | "failed" | "stopped" } | null;
}
export interface EvolveVariant {
  id: string;
  parent: string | null;
  level: string;
  target: string;
  weakness: string;
  hypothesis: string;
  risk: string;
  diff: string;
  state: "testing" | "rejected" | "proposed" | "canary" | "active" | "rolled_back";
  reason: string;
  created_at: string;
  canary: { with: [number, number]; without: [number, number] };
  outcome: {
    tasks: number;
    before: number;
    after: number;
    delta_pp: number;
    ci_pp: [number, number];
    safety: number;
    regression: number;
    cost_ratio: number;
    holdout_delta_pp: number | null;
  } | null;
}
export interface EvolveData {
  variants: EvolveVariant[];
  round: { label: string; started: string; state: "running" | "done" | "failed" | "stopped"; log: string[] } | null;
  nightly: boolean;
  cron: string | null;
  holdout: boolean;
}
export interface KbDoc {
  id: string;
  source: string;
  scope: string;
  title: string;
  bytes: number;
  trust: string;
  updated_at: string;
}
export interface KbHit {
  id: string;
  title: string;
  context: string;
  content: string;
  start_line: number;
  end_line: number;
}
export interface KbData {
  documents: KbDoc[];
  total: number;
  /** Úseky, které zatím jde najít jen podle slov. */
  missing: number;
  import: { state: "running" | "done"; now: string; indexing: boolean; page: [number, number] | null; added: number; updated: number; unchanged: number; problems: [string, string][] } | null;
}
export interface TrainScore {
  correct: number;
  total: number;
  ms: number;
}
export interface TrainRun {
  id: string;
  state: "running" | "failed" | "stopped" | "candidate" | "active" | "archived";
  created_at: string;
  dataset: string;
  elapsed_s: number;
  vram_mib: number | null;
  model_bytes: number | null;
  error: string | null;
  measured: { base: TrainScore; tuned: TrainScore; main: TrainScore | null; delta: number; ci: [number, number] } | null;
  curve: { train: [number, number][]; val: [number, number][] };
}
export interface TrainData {
  specialists: {
    name: string;
    error?: string;
    base_model: string;
    labels: string[];
    test: number;
    datasets: { id: string; train: number; val: number; created_at: string }[];
    runs: TrainRun[];
  }[];
  job: { label: string; started: string; state: "running" | "done" | "failed" | "stopped"; log: string[] } | null;
  /** Co doinstalovat, aby šlo trénovat. */
  ready: string | null;
}
export interface Folder {
  path: string;
  parent: string | null;
  dirs: string[];
  roots: string[];
}
export interface MediaItem {
  file: string;
  /** Jen nahrávky a videa; obrázek druh nemá. */
  kind?: "speech" | "music" | "sfx" | "video";
  lyrics?: string;
  seconds?: number;
  prompt: string;
  model: string;
  width: number;
  height: number;
  seed: number;
  elapsed_s: number;
  created_at: string;
}
export interface SettingField {
  path: string;
  kind: "bool" | "int" | "float" | "text" | "list";
  value: boolean | number | string | (string | number)[];
  default: boolean | number | string | (string | number)[];
  help: string;
}
export interface SettingsState {
  fields: SettingField[];
  restart: boolean;
}
export interface CloudModel {
  id: string;
  name: string;
  provider: string;
  context: number;
  input_usd: number | null;
  output_usd: number | null;
}
interface Spending {
  today: number;
  month: number;
  limit: number | null;
}
export interface CloudState {
  providers: { id: string; name: string; connected: boolean; models: number }[];
  models: CloudModel[];
  chat: Spending;
  advisor: Spending;
}
export interface ModelItem {
  id: string;
  name: string;
  about: string;
  model: boolean;
  ram_gb: number;
  required: boolean;
  recommended: boolean;
  bytes: number;
  missing_bytes: number;
  installed: boolean;
  /** Přidaný z Hugging Face. */
  custom: boolean;
  licenses: string[];
  /** Jen u modelů, které umí i Stratu. `ready` = má připravené soubory (`bytes`). */
  engine: { chosen: "auto" | "llama.cpp" | "strata"; installed: boolean; ready: boolean; bytes: number } | null;
}
export interface FoundModel {
  repo: string;
  downloads: number;
  likes: number;
  updated: string;
  params: number | null;
  context: number | null;
  license: string | null;
  vision: boolean;
  tools: boolean;
  gated: boolean;
}
export interface ModelQuants extends FoundModel {
  quants: { id: string; label: string; bytes: number; fit: "gpu" | "mixed" | "big"; recommended: boolean; added: string | null }[];
}
export interface ModelsState {
  items: ModelItem[];
  ram_gb: number | null;
  recommended: string | null;
  selected: string | null;
  running: string | null;
  /** Engine běžícího modelu a proč to případně není zvolená Strata. */
  engine: { name?: string; fallback?: string } | null;
  disk_free: number | null;
  download: { state: "running" | "done" | "error" | "canceled"; item: string; file: string; step: string; done: number; total: number; bytes_per_s: number; error: string | null } | null;
  cloud: CloudModel[];
}
