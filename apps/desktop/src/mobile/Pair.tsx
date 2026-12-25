import { useEffect, useRef, useState } from "react";
import logo from "../assets/golem.webp";
import { Icon } from "../components/Icon";
import { tr } from "../i18n";
import { native, useLink } from "./link";
import { button, primary } from "./ui";

const WHY: Record<string, string> = {
  unreachable: tr("Počítač neodpovídá. Je telefon na stejné Wi-Fi a běží na počítači Golem? Připojení může blokovat i brána firewall ve Windows."),
  other_computer: tr("Na téhle adrese odpovídá někdo jiný než počítač z kódu. Zkontroluj, jestli jsi na správné Wi-Fi, a naskenuj nový kód."),
  other_version: tr("Aplikace a Golem v počítači mají každý jinou verzi spojení. Aktualizuj obojí."),
  bad_code: tr("Tenhle kód už neplatí. V počítači si nech ukázat nový."),
  code_expired: tr("Tenhle kód už neplatí. V počítači si nech ukázat nový."),
  not_saved: tr("Počítači se nepovedlo telefon uložit. Zkus to znovu, příčina je v jeho záznamech."),
};

/** Kamera se čtečkou QR kódu. Obraz zůstává v telefonu a nikam se neukládá. */
function Scanner({ onText, onFail }: { onText: (t: string) => boolean; onFail: (why: string) => void }) {
  const video = useRef<HTMLVideoElement>(null);
  useEffect(() => {
    let alive = true;
    let stream: MediaStream | null = null;
    let timer: ReturnType<typeof setTimeout>;
    const canvas = document.createElement("canvas");
    const g = canvas.getContext("2d", { willReadFrequently: true })!;
    const start = async () => {
      const { default: jsQR } = await import("jsqr");
      stream = await navigator.mediaDevices.getUserMedia({ video: { facingMode: "environment", width: { ideal: 1280 } }, audio: false });
      const el = video.current;
      if (!alive || !el) return stream.getTracks().forEach((t) => t.stop());
      el.srcObject = stream;
      await el.play();
      const look = () => {
        if (!alive) return;
        if (el.videoWidth) {
          const scale = Math.min(1, 800 / Math.max(el.videoWidth, el.videoHeight));
          canvas.width = Math.round(el.videoWidth * scale);
          canvas.height = Math.round(el.videoHeight * scale);
          g.drawImage(el, 0, 0, canvas.width, canvas.height);
          const hit = jsQR(g.getImageData(0, 0, canvas.width, canvas.height).data, canvas.width, canvas.height, { inversionAttempts: "dontInvert" });
          if (hit && onText(hit.data)) return;
        }
        timer = setTimeout(look, 120);
      };
      look();
    };
    start().catch((e: Error) => {
      if (alive) onFail(e.name === "NotAllowedError" ? tr("Aplikace nemá povolenou kameru. Povol ji v nastavení telefonu, nebo vlož kód jako text.") : tr("Kameru se nepovedlo zapnout. Vlož kód jako text."));
    });
    return () => {
      alive = false;
      clearTimeout(timer);
      stream?.getTracks().forEach((t) => t.stop());
    };
  }, []); // eslint-disable-line react-hooks/exhaustive-deps
  return (
    <div className="relative mx-auto aspect-square w-full max-w-[420px] overflow-hidden rounded-2xl bg-rock-950">
      <video ref={video} muted playsInline className="h-full w-full object-cover" />
      <div aria-hidden className="absolute inset-[14%] rounded-2xl border-2 border-glow/80" />
    </div>
  );
}

export function Pair() {
  const state = useLink((s) => s.state)!;
  const [scan, setScan] = useState(false);
  // po delší době na pozadí obraz zamrzne, kamera se po návratu pustí znovu
  const [turn, setTurn] = useState(0);
  useEffect(() => {
    const back = () => document.visibilityState === "visible" && setTurn((t) => t + 1);
    document.addEventListener("visibilitychange", back);
    return () => document.removeEventListener("visibilitychange", back);
  }, []);
  const [text, setText] = useState("");
  const [failed, setFailed] = useState<string | null>(null);
  const working = state.phase === "connecting";
  const why = failed ?? (state.phase === "denied" ? (WHY[state.reason ?? ""] ?? tr("Počítač telefon nepřijal. Nech si v něm ukázat nový kód a zkus to znovu.")) : null);
  const pair = (t: string) => {
    if (!native().pair(t)) return false;
    setFailed(null);
    setScan(false);
    return true;
  };
  return (
    <div className="flex h-full flex-col overflow-y-auto px-6 pt-8 pb-6">
      {scan ? (
        <>
          <h1 className="mb-1 font-display text-2xl font-semibold">{tr("Namiř na kód")}</h1>
          <p className="mb-4 text-chalk-dim">{tr("Kód je v Golemovi na počítači: Nastavení, Aplikace v telefonu.")}</p>
          <Scanner
            key={turn}
            onText={pair}
            onFail={(w) => {
              setFailed(w);
              setScan(false);
            }}
          />
          <button type="button" onClick={() => setScan(false)} className={`${button} mt-5`}>
            {tr("Zrušit")}
          </button>
        </>
      ) : (
        <>
          <img src={logo} alt="" className={`head mb-5 h-[min(150px,22vh)] w-auto self-start ${working ? "awake" : ""}`} />
          <h1 className="font-display text-2xl font-semibold">{tr("Připoj se ke svému Golemovi")}</h1>
          <p className="mt-2 text-chalk-dim">{tr("Golem běží na tvém počítači, telefon ho ovládá na dálku.")}</p>
          <ol className="mt-4 list-decimal space-y-1.5 pl-5">
            <li>{tr("Na počítači otevři Golema a v Nastavení část Aplikace v telefonu.")}</li>
            <li>{tr("Zapni Povolit připojení telefonu. Ukáže se kód.")}</li>
            <li>{tr("Připoj telefon na stejnou Wi-Fi a kód naskenuj.")}</li>
          </ol>
          {why && !working && (
            <p role="alert" className="mt-4 rounded-xl bg-cinnabar/12 px-4 py-3 text-cinnabar">
              {why}
            </p>
          )}
          <button type="button" disabled={working} onClick={() => setScan(true)} className={`${primary} mt-6 flex items-center justify-center gap-2`}>
            <Icon name="scan" size={20} />
            {working ? tr("Připojuji se k počítači…") : tr("Naskenovat kód")}
          </button>
          <details className="mt-4 text-chalk-dim">
            <summary className="py-2">{tr("Vložit kód jako text")}</summary>
            <form
              className="mt-1 flex gap-2"
              onSubmit={(e) => {
                e.preventDefault();
                if (pair(text)) setText("");
                else setFailed(tr("Tohle není kód z Golema. Začíná na GOLEM1."));
              }}
            >
              <input
                value={text}
                onChange={(e) => setText(e.target.value)}
                autoCapitalize="off"
                autoComplete="off"
                spellCheck={false}
                placeholder="GOLEM1.…"
                aria-label={tr("Kód z počítače")}
                className="min-w-0 flex-1 rounded-xl border border-rock-600 bg-rock-850 px-3 py-2.5 text-chalk"
              />
              <button type="submit" disabled={working || !text.trim()} className={button}>
                {tr("Připojit")}
              </button>
            </form>
          </details>
        </>
      )}
    </div>
  );
}
