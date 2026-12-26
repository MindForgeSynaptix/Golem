// Panel Prohlížeč: obraz stránky, se kterou Golem pracuje na pozadí, a její ovládání.
import { useCallback, useEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";
import { tr } from "../i18n";
import { panel } from "../panels";
import { useGolem } from "../store";
import { Icon, type IconName } from "./Icon";

interface View {
  state: "none" | "live" | "closed" | "window";
  url: string;
  title: string;
  errors: string[];
  playing: boolean;
  image: string | null;
}
type Input = { kind: string; [k: string]: unknown };

/** Klávesy, které patří Golemovi nebo Windows, stránka nedostane. */
const reserved = (e: KeyboardEvent) => e.ctrlKey || e.metaKey || e.altKey || e.key === "Tab" || /^F\d+$/.test(e.key);

const short = (url: string) => {
  try {
    const u = new URL(url);
    return u.protocol === "file:" ? decodeURIComponent(u.pathname.split("/").pop() ?? url) : u.host + (u.pathname === "/" ? "" : u.pathname);
  } catch {
    return url;
  }
};

export function BrowserView() {
  const link = useGolem((s) => s.link);
  const [view, setView] = useState<View | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [opening, setOpening] = useState(false);
  const touched = useRef(0);
  const chain = useRef<Promise<unknown>>(Promise.resolve());
  const wake = useRef<() => void>(() => {});
  const picture = useRef<HTMLDivElement>(null);
  const waiting = useRef<{ kind: "move" | "wheel"; input: Input } | null>(null);

  useEffect(() => {
    if (link !== "open") return;
    let alive = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let busy = false;
    const load = async () => {
      clearTimeout(timer);
      if (busy) return;
      busy = true;
      let pause = 1000;
      try {
        // schované okno se neptá, stránka se pak sama zavře
        if (!document.hidden) {
          const v = await panel<View>({ op: "browser" });
          if (!alive) return;
          setView(v);
          setError(null);
          if (v.state === "live" && (v.playing || Date.now() - touched.current < 2000)) pause = 60;
        }
      } catch (e) {
        if (alive) setError((e as Error).message);
        pause = 3000;
      } finally {
        busy = false;
      }
      if (alive) timer = setTimeout(load, pause);
    };
    wake.current = load;
    void load();
    return () => {
      alive = false;
      clearTimeout(timer);
    };
  }, [link]);

  /** Zásahy jdou po jednom, ať stisk nepředběhne puštění. */
  const send = useCallback((input: Input) => {
    touched.current = Date.now();
    const next = chain.current.then(() => panel({ op: "browser", input, quiet: true }));
    chain.current = next.then(
      () => setError(null),
      (e: Error) => setError(e.message),
    );
    wake.current();
    return chain.current;
  }, []);

  /** Pohyb myši a kolečko: posílá se jen poslední, víc by se hromadilo. */
  const stream = useCallback(
    (kind: "move" | "wheel", input: Input) => {
      const free = !waiting.current;
      const dy = waiting.current?.kind === "wheel" && kind === "wheel" ? Number(waiting.current.input.dy) : 0;
      waiting.current = { kind, input: kind === "wheel" ? { ...input, dy: Number(input.dy) + dy } : input };
      if (free)
        chain.current.then(() => {
          const w = waiting.current;
          waiting.current = null;
          if (w) void send(w.input);
        });
    },
    [send],
  );

  const at = (e: { clientX: number; clientY: number }) => {
    const r = picture.current!.getBoundingClientRect();
    return { x: (e.clientX - r.left) / r.width, y: (e.clientY - r.top) / r.height };
  };

  // React poslouchá kolečko pasivně, posouval by se i panel
  const live = view?.state === "live";
  useEffect(() => {
    const el = picture.current;
    if (!el || !live) return;
    const wheel = (e: WheelEvent) => {
      if (document.activeElement !== el) return;
      e.preventDefault();
      stream("wheel", { kind: "wheel", ...at(e), dy: e.deltaY });
    };
    el.addEventListener("wheel", wheel, { passive: false });
    return () => el.removeEventListener("wheel", wheel);
  }, [live, stream]);

  if (!view) return <p className={error ? "text-cinnabar" : "text-rock-400"}>{error ?? tr("Stránka se načítá…")}</p>;
  if (view.state === "none") return <p className="text-rock-400">{error ?? tr("Až Golem otevře stránku, uvidíš ji tady. Pracuje s ní na pozadí, takže ti nic nevyskočí.")}</p>;
  if (view.state === "window") return <p className="text-rock-400">{tr("Stránka je otevřená v okně na ploše.")}</p>;

  const reopen = () => {
    setOpening(true);
    void send({ kind: "reopen" }).finally(() => setOpening(false));
  };
  const button = (icon: IconName, label: string, input: Input) => (
    <button type="button" onClick={() => void send(input)} title={label} aria-label={label} className="rounded-md p-1 text-rock-400 hover:bg-rock-800 hover:text-chalk">
      <Icon name={icon} size={15} />
    </button>
  );
  const pointer = (phase: "down" | "up") => (e: PointerEvent) => {
    if (!live || e.button !== 0) return;
    if (phase === "down") {
      picture.current?.focus();
      e.currentTarget.setPointerCapture(e.pointerId);
    }
    void send({ kind: "mouse", phase, ...at(e) });
  };
  const key = (down: boolean) => (e: KeyboardEvent) => {
    if (!live || reserved(e)) return;
    e.preventDefault();
    if (!e.repeat || e.key.length > 1) void send({ kind: "key", key: e.key, down });
  };

  return (
    <div>
      <div className="mb-1.5 flex items-center gap-0.5">
        <p className="min-w-0 flex-1 truncate text-[13px] text-rock-400" title={view.url}>
          {view.title && <span className="text-chalk-dim">{view.title} </span>}
          {short(view.url)}
        </p>
        {live && (
          <>
            {button(view.playing ? "pause" : "play", view.playing ? tr("Pozastavit animace") : tr("Spustit animace"), { kind: "play", on: !view.playing })}
            {button("redo", tr("Načíst znovu"), { kind: "reload" })}
            {button("trash", tr("Zavřít stránku"), { kind: "close" })}
          </>
        )}
        {view.url && button("scan", tr("Otevřít v okně"), { kind: "window" })}
      </div>
      <div
        ref={picture}
        role="application"
        aria-label={tr("Stránka, se kterou Golem pracuje. Klikni do ní a můžeš ji ovládat.")}
        tabIndex={live ? 0 : -1}
        onPointerDown={pointer("down")}
        onPointerUp={pointer("up")}
        onPointerMove={(e) => live && document.activeElement === picture.current && stream("move", { kind: "mouse", phase: "move", ...at(e) })}
        onKeyDown={key(true)}
        onKeyUp={key(false)}
        className={`touch-none overflow-hidden rounded-lg border border-rock-700 bg-rock-950 focus:border-glow focus:outline-none ${live ? "" : "opacity-55"}`}
      >
        {view.image ? (
          <img src={view.image} alt="" draggable={false} className="block w-full select-none" />
        ) : (
          <p className="px-3 py-10 text-center text-rock-400">{tr("Stránka se načítá…")}</p>
        )}
      </div>
      {view.state === "closed" && (
        <div className="mt-2 flex items-center gap-3">
          <p className="min-w-0 flex-1 text-rock-400">{opening ? tr("Stránka se načítá…") : tr("Zavřená, ať nezabírá paměť. Tohle je poslední obraz.")}</p>
          <button type="button" disabled={opening} onClick={reopen} className="shrink-0 rounded-lg border border-rock-600 px-2.5 py-1 text-chalk-dim hover:text-chalk disabled:opacity-50">
            {tr("Otevřít znovu")}
          </button>
        </div>
      )}
      {view.errors.length > 0 && (
        <details className="mt-2">
          <summary className="cursor-pointer text-cinnabar">
            {tr("Chyby na stránce")}: {view.errors.length}
          </summary>
          <ul className="mt-1 space-y-1 font-mono text-[12px] break-words text-chalk-dim">
            {view.errors.map((e, i) => (
              <li key={i}>{e}</li>
            ))}
          </ul>
        </details>
      )}
      {error && <p className="mt-2 text-cinnabar">{error}</p>}
    </div>
  );
}
