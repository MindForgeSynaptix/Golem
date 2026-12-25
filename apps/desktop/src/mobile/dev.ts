// Jen vývoj: stránka telefonu v prohlížeči nad běžným /ws místo aplikace (`mobile.html`, s `?pair` párovací obrazovka).
import { getConnection } from "../connection";
import type { LinkState, Native } from "./link";

export async function fakeNative() {
  const conn = await getConnection();
  const channel = new MessageChannel();
  const port = channel.port1;
  let ws: WebSocket | null = null;
  let state: LinkState = { phase: "off", watch: true };
  const set = (s: Partial<LinkState>, key = "state") => {
    state = { ...state, ...s };
    port.postMessage(JSON.stringify({ [key]: state }));
  };
  const link = () => {
    set({ phase: "connecting", computer: "VÝVOJ", port: 7710, addresses: ["127.0.0.1"] });
    ws = new WebSocket(`${conn.url}?token=${encodeURIComponent(conn.token)}`);
    ws.onopen = () => set({ phase: "open", pairing: false });
    ws.onmessage = (e) => port.postMessage(e.data);
    ws.onclose = () => {
      if (state.phase === "off") return;
      set({ phase: "closed" });
      setTimeout(link, 3000);
    };
  };
  const api: Native = {
    ready: () => {
      window.postMessage("golem", "*", [channel.port2]);
      if (new URLSearchParams(location.search).has("pair")) set({ phase: "off" });
      else link();
    },
    send: (t) => ws?.readyState === WebSocket.OPEN && ws.send(t),
    pair: (t) => t.startsWith("GOLEM1.") && (link(), true),
    unpair: () => {
      set({ phase: "off" });
      ws?.close();
    },
    retry: () => {},
    address: (a) => set({ addresses: [a, ...(state.addresses ?? [])] }),
    watch: (watch) => set({ watch }),
    notifications: () => {},
    open: (u) => void window.open(u, "_blank", "noreferrer"),
  };
  window.golemPhone = api;
}
