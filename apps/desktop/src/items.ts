import { tr } from "./i18n";
// Převod zpráv relace a eventů agenta na položky chatu. Odpověď agenta na jednu zprávu
// uživatele je jeden „tah“: posloupnost kroků (přemýšlení, text, nástroje) na jedné stopě.

export type ToolStatus = "running" | "ok" | "failed" | "denied";

export type Step =
  | { kind: "reasoning"; text: string }
  | { kind: "text"; text: string }
  | {
      kind: "tool";
      id: string;
      tool: string;
      args: unknown;
      status: ToolStatus;
      preview?: string;
      images?: string[];
      ms?: number;
      agent?: string;
      /** Relace subagentů, které krok spustil (jejich průběh jde otevřít). */
      subs?: string[];
    };

export type Item =
  | { kind: "user"; id: string; text: string; images?: string[]; pending?: boolean; at?: number }
  | { kind: "turn"; id: string; steps: Step[]; live: boolean; rev: number };

export interface UiMessage {
  role: "user" | "assistant" | "tool" | "system";
  text: string;
  reasoning?: string | null;
  tool_calls?: { id: string; name: string; arguments: unknown }[];
  tool_call_id?: string | null;
  images?: string[];
  /** Zadání, od kterého jde udělat větev chatu (místo v historii). */
  at?: number;
}

/** Relace subagentů z výsledku nástroje (`… · relace <id>`). */
const subSessions = (text: string) => [...text.matchAll(/^Subagent .* · relace ([0-9A-Z]{26})$/gm)].map((m) => m[1]);

let seq = 0;
const nid = (p: string) => `${p}-${++seq}`;

/** Text zprávy uživatele bez bloků, které přidává runtime (jako `user_prompt_text`). */
export function userPromptText(text: string): string {
  const blocks = text.split("\n\n");
  while (blocks.length && /^(<prostředí>|\[runtime\]|<hlas>|<jazyk>)/.test(blocks[0])) blocks.shift();
  const skill = blocks.findIndex((b) => /^(<skill name=|<vzpomínky>|<hlas>|<obrázky>)/.test(b));
  if (skill >= 0) blocks.length = skill;
  if (blocks.length && blocks[blocks.length - 1].startsWith("(Skill @")) blocks.pop();
  const prompt = blocks.join("\n\n").trim();
  // pokyn ke schválení plánu (plan::approved_message) jako krátká značka
  return prompt.startsWith("Plán je schválený") ? tr("✓ Plán schválen – proveď ho.") : prompt;
}

/** Kroky z nástroje `todo` k poslední zprávě uživatele; seznam dřívějšího úkolu se k nové nepočítá. */
export function planSteps(items: Item[]): { text: string; status: string }[] {
  for (let i = items.length - 1; i >= 0; i--) {
    const t = items[i];
    if (t.kind === "user") {
      // zpráva ve frontě ještě nezačala, platí dosavadní práce
      if (t.pending) continue;
      return [];
    }
    for (let k = t.steps.length - 1; k >= 0; k--) {
      const s = t.steps[k];
      const list = s.kind === "tool" && s.tool === "todo" && !s.agent ? (s.args as { items?: { text: string; status: string }[] })?.items : null;
      if (Array.isArray(list)) return list;
    }
  }
  return [];
}

function statusOf(text: string): ToolStatus {
  if (text.startsWith("ZAMÍTNUTO")) return "denied";
  if (text.startsWith("CHYBA")) return "failed";
  return "ok";
}

export function fromMessages(messages: UiMessage[]): Item[] {
  const items: Item[] = [];
  let turn: Extract<Item, { kind: "turn" }> | null = null;
  const tools = new Map<string, Extract<Step, { kind: "tool" }>>();
  for (const m of messages) {
    if (m.role === "user") {
      items.push({ kind: "user", id: nid("u"), text: userPromptText(m.text), images: m.images, at: m.at });
      turn = null;
      continue;
    }
    if (!turn) {
      turn = { kind: "turn", id: nid("t"), steps: [], live: false, rev: 0 };
      items.push(turn);
    }
    if (m.role === "assistant") {
      if (m.reasoning) turn.steps.push({ kind: "reasoning", text: m.reasoning });
      if (m.text.trim()) turn.steps.push({ kind: "text", text: m.text });
      for (const c of m.tool_calls ?? []) {
        const step = { kind: "tool" as const, id: c.id, tool: c.name, args: c.arguments, status: "ok" as ToolStatus };
        tools.set(c.id, step);
        turn.steps.push(step);
      }
    } else if (m.role === "tool" && m.tool_call_id) {
      const step = tools.get(m.tool_call_id);
      if (step) {
        step.preview = m.text.slice(0, 600);
        step.images = m.images;
        if (step.tool === "task" || step.tool === "team") step.subs = subSessions(m.text);
        step.status = statusOf(m.text);
      }
    }
  }
  return items;
}

export interface GolemEvent {
  seq: number;
  session_id?: string | null;
  agent_id?: string | null;
  kind: string;
  payload: Record<string, unknown>;
}

/** Aplikuje event běžící relace na položky (vrací nové pole jen při změně). */
export function applyEvent(items: Item[], ev: GolemEvent): Item[] {
  const p = ev.payload;
  const agent = ev.agent_id ?? "main";
  const sub = agent.startsWith("sub:") ? agent.slice(4) : undefined;
  const lastTurn = (): Extract<Item, { kind: "turn" }> => {
    const last = items[items.length - 1];
    if (last?.kind === "turn" && last.live) return last;
    const t = { kind: "turn" as const, id: nid("t"), steps: [], live: true, rev: 0 };
    items = [...items, t];
    return t;
  };
  const touch = (t: Extract<Item, { kind: "turn" }>) => {
    const copy = { ...t, rev: t.rev + 1 };
    items = items.map((i) => (i === t ? copy : i));
    return copy;
  };
  switch (ev.kind) {
    case "message.user": {
      if (sub) return items;
      const text = userPromptText(String(p.text ?? "")) || tr("✓ Plán schválen – proveď ho.");
      const pending = items.findIndex((i) => i.kind === "user" && i.pending);
      const user = { kind: "user" as const, id: nid("u"), text, images: p.images as string[] | undefined };
      items = pending >= 0 ? items.map((i, k) => (k === pending ? user : i)) : [...items, user];
      // dosavadní živé tahy uzavřít
      items = items.map((i) => (i.kind === "turn" && i.live ? { ...i, live: false } : i));
      return items;
    }
    case "message.reasoning.delta":
    case "message.assistant.delta": {
      if (sub) return items;
      const kind = ev.kind === "message.assistant.delta" ? "text" : "reasoning";
      const t = touch(lastTurn());
      const last = t.steps[t.steps.length - 1];
      if (last && last.kind === kind) {
        t.steps = [...t.steps.slice(0, -1), { kind, text: last.text + String(p.text ?? "") }];
      } else {
        t.steps = [...t.steps, { kind, text: String(p.text ?? "") }];
      }
      return items;
    }
    case "model.retry": {
      // přerušený pokus tahu: zahodit, co z něj už přišlo, ať se text po opakování nezdvojí
      if (sub || p.live === false) return items;
      const last = items[items.length - 1];
      if (last?.kind !== "turn" || !last.live) return items;
      const d = (p.discard ?? {}) as { text_chars?: number; reasoning_chars?: number };
      const budget = { text: Number(d.text_chars ?? 0), reasoning: Number(d.reasoning_chars ?? 0) };
      const t = touch(last);
      const steps = [...t.steps];
      while (steps.length) {
        const s = steps[steps.length - 1];
        if ((s.kind !== "text" && s.kind !== "reasoning") || budget[s.kind] <= 0) break;
        const chars = Array.from(s.text);
        if (budget[s.kind] >= chars.length) {
          budget[s.kind] -= chars.length;
          steps.pop();
        } else {
          steps[steps.length - 1] = { kind: s.kind, text: chars.slice(0, chars.length - budget[s.kind]).join("") };
          break;
        }
      }
      t.steps = steps;
      return items;
    }
    case "message.assistant.corrected": {
      // opravený pravopis: konec právě napsaného textu se nahradí
      if (sub) return items;
      const live = items[items.length - 1];
      const step = live?.kind === "turn" && live.live ? live.steps[live.steps.length - 1] : undefined;
      if (live?.kind !== "turn" || step?.kind !== "text") return items;
      const t = touch(live);
      const chars = Array.from(step.text);
      const kept = chars.slice(0, Math.max(0, chars.length - Number(p.replace_chars ?? 0))).join("");
      t.steps = [...t.steps.slice(0, -1), { kind: "text", text: kept + String(p.text ?? "") }];
      return items;
    }
    case "tool.call.requested": {
      if (items.some((i) => i.kind === "turn" && i.steps.some((s) => s.kind === "tool" && s.id === p.id))) return items;
      const t = touch(lastTurn());
      t.steps = [
        ...t.steps,
        { kind: "tool", id: String(p.id), tool: String(p.tool), args: p.args, status: "running", agent: sub },
      ];
      return items;
    }
    case "subagent.started": {
      const t = items.findLast((i) => i.kind === "turn") as Extract<Item, { kind: "turn" }> | undefined;
      const step = t?.steps.findLast((s) => s.kind === "tool" && (s.tool === "task" || s.tool === "team"));
      if (!t || !step || typeof p.session !== "string") return items;
      const session = p.session;
      const c = touch(t);
      c.steps = c.steps.map((s) => (s === step && s.kind === "tool" ? { ...s, subs: [...(s.subs ?? []), session] } : s));
      return items;
    }
    case "tool.call.finished":
    case "tool.call.failed":
    case "tool.call.denied": {
      const t = items.find(
        (i) => i.kind === "turn" && i.steps.some((s) => s.kind === "tool" && s.id === p.id),
      ) as Extract<Item, { kind: "turn" }> | undefined;
      if (!t) return items;
      const c = touch(t);
      c.steps = c.steps.map((s) => {
        if (s.kind !== "tool" || s.id !== p.id) return s;
        if (ev.kind === "tool.call.finished")
          return { ...s, status: p.ok ? "ok" : "failed", preview: String(p.preview ?? ""), images: p.images as string[] | undefined, ms: Number(p.duration_ms ?? 0) };
        if (ev.kind === "tool.call.failed") return { ...s, status: "failed", preview: String(p.error ?? "") };
        return { ...s, status: "denied", preview: String(p.reason ?? "") };
      });
      return items;
    }
    case "agent.finished": {
      if (sub) return items;
      return items.map((i) => (i.kind === "turn" && i.live ? { ...i, live: false, rev: i.rev + 1 } : i));
    }
    default:
      return items;
  }
}

/** Uložený průběh subagenta jako jeden tah (v eventech jsou celé texty, ne kousky). */
export function subagentTurn(events: GolemEvent[]): { task: string; turn: Extract<Item, { kind: "turn" }>; done: boolean } {
  let items: Item[] = [{ kind: "turn", id: nid("t"), steps: [], live: true, rev: 0 }];
  let task = "";
  let done = false;
  for (const ev of events) {
    const text = String(ev.payload.text ?? "");
    if (ev.kind === "message.user") {
      task ||= userPromptText(text).replace(/^Zadání od hlavního agenta:\n/, "").replace(/\n\nAž budeš hotov, odpověz shrnutím[\s\S]*$/, "").trim();
    } else if (ev.kind === "message.assistant.done") {
      if (text.trim()) items = applyEvent(items, { ...ev, agent_id: null, kind: "message.assistant.delta" });
    } else {
      done ||= ev.kind === "agent.finished";
      items = applyEvent(items, { ...ev, agent_id: null });
    }
  }
  return { task, turn: items[0] as Extract<Item, { kind: "turn" }>, done };
}
