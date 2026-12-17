// Spojení s démonem: v Tauri z příkazu `connection` (čte data/auth.token), v prohlížeči
// (vývoj) od vývojového serveru, jinak z `#token=…` v adrese nebo z localStorage.
export interface Connection {
  url: string;
  token: string;
}

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
  }
}

export async function getConnection(): Promise<Connection> {
  if (window.__TAURI_INTERNALS__) {
    const { invoke } = await import("@tauri-apps/api/core");
    return invoke<Connection>("connection");
  }
  if (import.meta.env.DEV) {
    const r = await fetch("/__golem/connection").catch(() => null);
    if (r?.ok) return r.json();
  }
  const hash = new URLSearchParams(location.hash.slice(1));
  const token = hash.get("token") ?? localStorage.getItem("golem.token") ?? "";
  if (hash.get("token")) {
    localStorage.setItem("golem.token", token);
    history.replaceState(null, "", location.pathname + location.search);
  }
  return { url: hash.get("url") ?? "ws://127.0.0.1:7700/ws", token };
}
