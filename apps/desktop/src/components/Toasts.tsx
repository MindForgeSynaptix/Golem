import { useGolem, type Toast } from "../store";
import { tr } from "../i18n";

const accent: Record<Toast["level"], string> = {
  info: "border-l-glow",
  warn: "border-l-brass",
  error: "border-l-cinnabar",
};

/** Upozornění od démonu (konec úlohy, příkaz na pozadí, záloha, aktualizace…). */
export function Toasts() {
  const { toasts, dismissToast, openToast } = useGolem();
  if (toasts.length === 0) return null;
  return (
    <div className="pointer-events-none fixed top-14 right-4 z-30 flex w-[min(380px,calc(100vw-2rem))] flex-col gap-2" role="status" aria-live="polite">
      {toasts.map((t) => (
        <div
          key={t.id}
          className={`pointer-events-auto rounded-lg border border-rock-700 border-l-4 ${accent[t.level] ?? accent.info} bg-rock-850 px-4 py-3 shadow-xl`}
        >
          <div className="flex items-start gap-3">
            <button
              onClick={() => openToast(t)}
              className={`min-w-0 flex-1 text-left ${t.session_id ? "cursor-pointer" : "cursor-default"}`}
              title={t.session_id ? tr("Otevřít relaci") : undefined}
            >
              <p className="text-[14px] font-medium text-chalk">{t.title}</p>
              {t.body && <p className="mt-0.5 line-clamp-3 text-[13px] text-chalk-dim">{t.body}</p>}
            </button>
            {t.action && (
              <button
                onClick={() => {
                  t.action?.run();
                  dismissToast(t.id);
                }}
                className="rounded-md px-2 py-0.5 text-[13px] font-medium text-glow hover:bg-rock-800"
              >
                {t.action.label}
              </button>
            )}
            <button
              onClick={() => dismissToast(t.id)}
              className="-mr-1 rounded px-1.5 text-[16px] leading-none text-rock-400 hover:bg-rock-800 hover:text-chalk"
              aria-label={tr("Zavřít upozornění")}
            >
              ×
            </button>
          </div>
        </div>
      ))}
    </div>
  );
}
