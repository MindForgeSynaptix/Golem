// Odkazy ven z aplikace. Okno samo nic neotevírá (nové okno by zahodilo), proto je předá Windows:
// do výchozího prohlížeče, nebo rovnou do nainstalovaného programu, když ho odkaz nabízí v `data-app`.

/** Atributy odkazu do Telegramu: aplikace, když je v počítači, jinak stránka t.me. */
export function telegram(user: string, params: Record<string, string> = {}) {
  const query = (p: Record<string, string>) => Object.entries(p).map(([k, v]) => `${k}=${encodeURIComponent(v)}`).join("&");
  const q = query(params);
  return {
    href: `https://t.me/${user}${q && `?${q}`}`,
    "data-app": `tg://resolve?${query({ domain: user, ...params })}`,
    target: "_blank",
    rel: "noreferrer",
  };
}

export function openLinksOutside() {
  if (!("__TAURI_INTERNALS__" in window)) return;
  document.addEventListener("click", (e) => {
    const a = (e.target as Element | null)?.closest?.("a[href]") as HTMLAnchorElement | null;
    if (!a || a.download || e.defaultPrevented || !/^https?:$/.test(a.protocol) || a.origin === location.origin) return;
    e.preventDefault();
    void import("@tauri-apps/api/core").then(({ invoke }) => invoke("open_link", { url: a.href, app: a.dataset.app ?? null })).catch(console.error);
  });
}
