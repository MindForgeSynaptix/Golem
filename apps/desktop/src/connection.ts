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

let current: Connection | null = null;

/** Adresa souboru z knihovny médií (`2026-12/….png`) na serveru démona. */
export function mediaUrl(file: string): string {
  if (!current) return "";
  const base = current.url.replace(/^ws/, "http").replace(/\/ws$/, "");
  return `${base}/api/media/${file.split("/").map(encodeURIComponent).join("/")}?token=${encodeURIComponent(current.token)}`;
}

/** Obrázek z chatu: uložený (`b3:…`) na serveru démona, čerstvě přiložený je data URL. */
export function imageUrl(src: string): string {
  if (!src.startsWith("b3:")) return src.startsWith("data:image/") ? src : "";
  if (!current) return "";
  const base = current.url.replace(/^ws/, "http").replace(/\/ws$/, "");
  return `${base}/api/image/${src.slice(3)}?token=${encodeURIComponent(current.token)}`;
}

/** WebSocket se zvukem na serveru démona. */
export function voiceUrl(): string {
  return current ? `${current.url.replace(/\/ws$/, "/api/voice")}?token=${encodeURIComponent(current.token)}` : "";
}

export async function getConnection(): Promise<Connection> {
  current = await load();
  return current;
}

async function load(): Promise<Connection> {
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
