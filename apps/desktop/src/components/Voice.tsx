import { useEffect, useRef } from "react";
import { notify, useGolem } from "../store";
import { levels, useVoice, voiceLevel } from "../voice";
import { Icon } from "./Icon";
import { Menu } from "./Menu";
import { td, tr } from "../i18n";

/** Vlna hlasu: světlá, když mluví uživatel, modrá, když mluví Golem. */
function Wave() {
  const ref = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    const el = ref.current;
    const g = el?.getContext("2d");
    if (!el || !g) return;
    const css = getComputedStyle(document.documentElement);
    const color = (n: string) => css.getPropertyValue(`--color-${n}`).trim();
    const [rest, user, golem] = [color("rock-600"), color("chalk"), color("glow")];
    const history: { v: number; who: string }[] = [];
    let frame = 0;
    let last = 0;
    const draw = (t: number) => {
      frame = requestAnimationFrame(draw);
      if (t - last < 40) return;
      last = t;
      const { hearing, speaking, muted } = useVoice.getState();
      const own = speaking ? voiceLevel() : 0;
      const v = own > 0.004 ? own : muted ? 0 : levels.mic;
      history.push({ v: Math.min(1, Math.sqrt(v) * 1.7), who: own > 0.004 ? golem : hearing ? user : rest });
      const dpr = window.devicePixelRatio || 1;
      const [w, h] = [el.clientWidth, el.clientHeight];
      if (el.width !== Math.round(w * dpr)) {
        el.width = Math.round(w * dpr);
        el.height = Math.round(h * dpr);
      }
      g.setTransform(dpr, 0, 0, dpr, 0, 0);
      g.clearRect(0, 0, w, h);
      const n = Math.floor(w / 5);
      history.splice(0, Math.max(0, history.length - n));
      history.forEach((b, i) => {
        const x = w - (history.length - i) * 5;
        const bar = Math.max(2, b.v * h);
        g.fillStyle = b.who;
        // starší tahy blednou k levému okraji
        g.globalAlpha = Math.min(1, 0.15 + x / (w * 0.4));
        g.beginPath();
        g.roundRect(x, (h - bar) / 2, 2.5, bar, 1.25);
        g.fill();
      });
    };
    frame = requestAnimationFrame(draw);
    return () => cancelAnimationFrame(frame);
  }, []);
  return <canvas ref={ref} aria-hidden="true" className="h-9 min-w-16 flex-1" />;
}

/** Proužek nad polem zprávy: co Golem slyší nebo právě říká. */
export function VoiceStrip() {
  const { mode, opening, muted, hearing, partial, saying, speaking, wakeOnly, headphones, error, info, voice, stop, finish, setMuted, setWakeOnly, setHeadphones, setVoice, hush } = useVoice();
  const working = useGolem((s) => s.session !== null && (s.running === s.session.id || s.starting === s.session.id));
  const asks = useGolem((s) => s.approvals.length > 0);
  if (error)
    return (
      <div role="alert" className="unfold flex items-center gap-2 border-b border-rock-700 px-4 py-2 text-[13.5px] text-cinnabar">
        <span className="flex-1">{td(error)}</span>
        <button type="button" onClick={() => useVoice.setState({ error: null })} aria-label={tr("Zavřít")} className="rounded p-0.5 text-rock-400 hover:text-chalk">
          <Icon name="close" size={15} />
        </button>
      </div>
    );
  if (mode === "off" && !speaking) return null;
  const said = speaking ? saying : partial;
  const state = opening
    ? tr("Zapínám mikrofon")
    : speaking
      ? tr("Golem mluví")
      : muted
        ? tr("Mikrofon je ztlumený")
        : hearing
          ? tr("Poslouchám")
          : asks
            ? tr("Řekni „ano, povoluji“, nebo „ne“")
            : working
              ? tr("Golem pracuje")
              : mode === "dictate"
                ? tr("Diktuj, text se píše do zprávy")
                : wakeOnly
                  ? tr("Čekám na oslovení „Goleme“")
                  : tr("Mluv, poslouchám");
  const voices = info?.voices ?? [];
  const btn = "rounded-lg p-1.5 text-rock-400 hover:bg-rock-700 hover:text-chalk";
  return (
    <div className="unfold border-b border-rock-700 px-3 pt-2 pb-2">
      <div className="flex items-center gap-2">
        <span role="status" className={`shrink-0 pl-1 text-[13.5px] ${speaking ? "text-glow" : hearing ? "text-chalk" : "text-chalk-dim"}`}>
          {state}
        </span>
        <Wave />
        {speaking && (
          <button type="button" onClick={hush} title={tr("Umlčet")} aria-label={tr("Umlčet Golema")} className={btn}>
            <Icon name="stop" size={18} />
          </button>
        )}
        {mode === "talk" && (
          <>
            <button type="button" onClick={() => setMuted(!muted)} aria-pressed={muted} title={muted ? tr("Zapnout mikrofon") : tr("Ztlumit mikrofon")} aria-label={muted ? tr("Zapnout mikrofon") : tr("Ztlumit mikrofon")} className={btn}>
              <Icon name={muted ? "micOff" : "mic"} size={18} className={muted ? "text-cinnabar" : ""} />
            </button>
            <Menu
              place="above"
              title={tr("Nastavení hlasu")}
              label={tr("Nastavení hlasu")}
              className={btn}
              items={[
                { id: "always", label: tr("Reagovat na všechno"), selected: !wakeOnly, onSelect: () => setWakeOnly(false) },
                { id: "wake", label: tr("Jen po oslovení „Goleme“"), hint: tr("Po odpovědi jde chvíli navázat i bez něj"), selected: wakeOnly, onSelect: () => setWakeOnly(true) },
                { id: "phones", label: tr("Mám sluchátka"), hint: tr("Golem tě uslyší, i když zrovna mluví"), selected: headphones, onSelect: () => setHeadphones(!headphones) },
                ...voices.map((v) => ({ id: v.id, label: tr("Hlas {0}", v.id), hint: td(v.about), selected: v.id === (voice ?? info?.default_voice), onSelect: () => setVoice(v.id) })),
              ]}
            >
              <Icon name="more" size={18} />
            </Menu>
          </>
        )}
        {mode !== "off" && (
          <button
            type="button"
            onClick={mode === "dictate" ? finish : stop}
            className="ml-1 rounded-lg bg-rock-700 px-2.5 py-1 text-[13px] hover:bg-rock-600"
          >
            {mode === "dictate" ? tr("Hotovo") : tr("Ukončit")}
          </button>
        )}
      </div>
      {said && <p className="mt-0.5 line-clamp-2 px-1 text-[15px] text-chalk-dim">{said}</p>}
    </div>
  );
}

export function VoiceButtons({ disabled }: { disabled: boolean }) {
  const { info, mode, start, finish, stop } = useVoice();
  if (info?.state !== "on" || !navigator.mediaDevices) return null;
  const btn = "shrink-0 rounded-lg p-1.5 text-chalk-dim hover:bg-rock-800 hover:text-chalk disabled:text-rock-600 aria-pressed:bg-rock-700 aria-pressed:text-glow";
  return (
    <>
      <button
        type="button"
        disabled={disabled}
        aria-pressed={mode === "dictate"}
        onClick={() => (mode === "dictate" ? finish() : void start("dictate"))}
        title={tr("Diktovat do zprávy")}
        aria-label={tr("Diktovat do zprávy")}
        className={btn}
      >
        <Icon name="mic" size={19} />
      </button>
      <button
        type="button"
        disabled={disabled}
        aria-pressed={mode === "talk"}
        onClick={() => (mode === "talk" ? stop() : void start("talk"))}
        title={tr("Mluvit s Golemem{0}", info.push_to_talk ? tr(" (podržet {0})", info.push_to_talk) : "")}
        aria-label={tr("Mluvit s Golemem")}
        className={btn}
      >
        <Icon name="wave" size={19} />
      </button>
    </>
  );
}

let hotkeyChecked = false;
/** Když zkratku drží jiný program, řekne to jednou po startu. */
async function checkHotkey() {
  if (hotkeyChecked) return;
  hotkeyChecked = true;
  const { invoke } = await import("@tauri-apps/api/core");
  const busy = await invoke<string | null>("busy_hotkey");
  if (busy) notify("warn", tr("Zkratku {0} už používá jiný program", busy), tr("Mluvit můžeš tlačítkem mikrofonu. Jinou zkratku zvolíš v Nastavení, Klávesa pro mluvení."));
}

/** Zkratka „podržet a mluvit“; v aplikaci ji hlásí systém i mimo okno. */
export function usePushToTalk() {
  const { info, load } = useVoice();
  const link = useGolem((s) => s.link);
  const key = info?.state === "on" ? info.push_to_talk : null;
  useEffect(() => {
    if (link === "open") void load();
  }, [link, load]);
  useEffect(() => {
    if (!key) return;
    const down = () => useVoice.getState().mode === "off" && useGolem.getState().project && void useVoice.getState().start("hold");
    const up = () => useVoice.getState().mode === "hold" && useVoice.getState().finish();
    if (window.__TAURI_INTERNALS__) {
      void checkHotkey();
      const off = import("@tauri-apps/api/event").then(({ listen }) => listen<boolean>("push-to-talk", (e) => (e.payload ? down() : up())));
      return () => void off.then((f) => f());
    }
    const parts = key.toLowerCase().split("+");
    const main = parts[parts.length - 1];
    const is = (e: KeyboardEvent) => (e.code.toLowerCase() === main || e.key.toLowerCase() === main) && e.ctrlKey === parts.includes("ctrl") && e.altKey === parts.includes("alt") && e.shiftKey === parts.includes("shift");
    const onDown = (e: KeyboardEvent) => {
      if (!is(e)) return;
      e.preventDefault();
      if (!e.repeat) down();
    };
    // puštění kterékoli klávesy zkratky
    const onUp = () => up();
    window.addEventListener("keydown", onDown);
    window.addEventListener("keyup", onUp);
    window.addEventListener("blur", onUp);
    return () => {
      window.removeEventListener("keydown", onDown);
      window.removeEventListener("keyup", onUp);
      window.removeEventListener("blur", onUp);
    };
  }, [key]);
}

/** Přečíst jednu odpověď nahlas. */
export function ReadAloud({ text }: { text: string }) {
  const on = useVoice((s) => s.info?.state === "on");
  if (!on) return null;
  return (
    <button type="button" onClick={() => useVoice.getState().read(text)} title={tr("Přečíst nahlas")} aria-label={tr("Přečíst nahlas")} className="rounded p-1 text-rock-400 hover:bg-rock-800 hover:text-chalk">
      <Icon name="speaker" size={16} />
    </button>
  );
}
