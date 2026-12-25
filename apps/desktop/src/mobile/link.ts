// Spojení s počítačem drží aplikace (Golem-Android, Link.java); stránka od ní dostává zprávy démona
// a stav. Pro `store.ts` se to tváří jako WebSocket.
import { create } from "zustand";
import { usePhone, type Socket } from "../connection";
import { onServer, useGolem, wsSend } from "../store";

/** Co stránce nabízí aplikace (`MainActivity.Bridge`). */
export interface Native {
  ready(): void;
  send(json: string): void;
  /** Text z QR kódu; false = není to kód Golema. */
  pair(text: string): boolean;
  unpair(): void;
  retry(): void;
  address(host: string): void;
  watch(on: boolean): void;
  notifications(): void;
  open(url: string): void;
}

declare global {
  interface Window {
    golemPhone?: Native;
    /** Tlačítko Zpět: true = stránka něco zavřela. */
    golemBack?: () => boolean;
  }
}

export interface LinkState {
  phase: "off" | "connecting" | "open" | "closed" | "denied";
  /** Hlídat Golema na pozadí. */
  watch: boolean;
  reason?: string;
  computer?: string;
  port?: number;
  addresses?: string[];
  /** Právě se páruje (kód ještě není vyměněný za klíč). */
  pairing?: boolean;
}

export const useLink = create<{ state: LinkState | null; wanted: string | null }>(() => ({ state: null, wanted: null }));
export const native = () => window.golemPhone!;

class Bridge {
  readyState: number = WebSocket.CONNECTING;
  onopen: (() => void) | null = null;
  onclose: (() => void) | null = null;
  onmessage: ((e: { data: string }) => void) | null = null;
  send(text: string) {
    // které okno má uživatel před sebou, zajímá jen oznámení ve Windows
    if (!text.startsWith('{"type":"ui_focus"')) native().send(text);
  }
}
let sock: Bridge | null = null;

function greet() {
  if (!sock) return;
  sock.readyState = WebSocket.OPEN;
  sock.send('{"type":"sync"}');
  sock.onopen?.();
}

/** `back` = okno se vrátilo z pozadí a zprávy mezitím šly do oznámení: stav se načte znovu. */
function apply(state: LinkState, back: boolean) {
  useLink.setState({ state });
  if (!sock) return;
  if (state.phase === "open") {
    if (sock.readyState === WebSocket.OPEN && !back) return;
    if (back) useGolem.setState({ starting: null, reading: null });
    greet();
  } else if (sock.readyState === WebSocket.OPEN) {
    sock.readyState = WebSocket.CLOSED;
    sock.onclose?.();
  }
}

function receive(text: string) {
  if (text.startsWith('{"type"')) {
    if (sock?.readyState === WebSocket.OPEN) sock.onmessage?.({ data: text });
    return;
  }
  const m = JSON.parse(text) as { state?: LinkState; resume?: LinkState; open?: string };
  if (m.resume) apply(m.resume, true);
  else if (m.state) apply(m.state, false);
  else if (m.open) {
    useLink.setState({ wanted: m.open });
    openWanted();
  }
}

/** Chat z oznámení: aplikace zná jen jeho id, projekt se dohledá v seznamech. */
function openWanted() {
  const { wanted } = useLink.getState();
  if (!wanted) return;
  const project = Object.entries(useGolem.getState().sessions).find(([, l]) => l.some((s) => s.id === wanted))?.[0];
  if (project) {
    useLink.setState({ wanted: null });
    useGolem.getState().openSession(wanted, project);
  } else loadChats();
}

/** Chaty všech projektů pro úvodní seznam. */
export function loadChats() {
  for (const p of useGolem.getState().projects) wsSend({ type: "list_sessions", project: p.path });
}

const images = new Map<string, Promise<string>>();
const waiting = new Map<string, { ok: (url: string) => void; fail: (e: Error) => void }>();

function image(src: string): Promise<string> {
  const hash = src.slice(3);
  const known = images.get(hash);
  if (known) return known;
  const p = new Promise<string>((ok, fail) => {
    waiting.set(hash, { ok, fail });
    setTimeout(() => fail(new Error("timeout")), 30_000);
    wsSend({ type: "image", hash });
  });
  images.set(hash, p);
  // co se nenačetlo, zkusí se příště znovu
  p.catch(() => images.delete(hash)).finally(() => waiting.delete(hash));
  if (images.size > 40) images.delete(images.keys().next().value!);
  return p;
}

export function startLink() {
  usePhone({
    open: () => {
      sock = new Bridge();
      if (useLink.getState().state?.phase === "open") queueMicrotask(greet);
      return sock as unknown as Socket;
    },
    image,
  });
  onServer((m) => {
    if (m.type === "image") {
      const w = waiting.get(m.hash);
      if (m.data) w?.ok(m.data);
      else w?.fail(new Error("gone"));
    } else if (m.type === "projects" || m.type === "sessions") queueMicrotask(openWanted);
  });
  window.addEventListener("message", (e) => {
    const port = e.ports[0];
    if (e.data !== "golem" || !port) return;
    port.onmessage = (m) => receive(String(m.data));
  });
  native().ready();
}
