import { MODEL_TEXT } from "../components/Sidebar";
import { modelState, useGolem } from "../store";
import { tr } from "../i18n";
import { native, useLink } from "./link";
import { button } from "./ui";

/** Jeden řádek: co se děje s počítačem a Golemem; `chat` = ve kterém chatu řádek je. */
export function Status({ computer, chat }: { computer?: string; chat?: string }) {
  const link = useGolem((s) => s.link);
  const running = useGolem((s) => s.running);
  const asks = useGolem((s) => s.approvals.length > 0);
  const model = useGolem((s) => modelState(s.monitor));
  const phase = useLink((s) => s.state?.phase);
  const online = link === "open" && phase === "open";
  const trouble = model && MODEL_TEXT[model];
  const [dot, text] = !online
    ? phase === "closed" || phase === "denied"
      ? ["bg-cinnabar", tr("Bez spojení")]
      : ["bg-rock-400", tr("Připojuji se")]
    : asks
      ? ["bg-brass", tr("Čeká na tvoje povolení")]
      : running
        ? ["bg-glow", chat && chat !== running ? tr("Pracuje v jiném chatu") : tr("Pracuje")]
        : trouble
          ? [model === "loading" || model === "paused" ? "bg-brass" : "bg-cinnabar", trouble]
          : ["bg-moss", tr("Připravený")];
  return (
    <p className="flex min-w-0 items-center gap-1.5 text-[13px] text-rock-400">
      <span className={`h-2 w-2 shrink-0 rounded-full ${dot}`} />
      <span className="truncate">
        {text}
        {computer && `, ${computer}`}
      </span>
    </p>
  );
}

/** Proč telefon není spojený a co s tím; bez problému nic. */
export function LinkBanner() {
  const state = useLink((s) => s.state);
  if (!state || state.phase === "open" || state.phase === "off") return null;
  const box = "mx-3 mb-2 rounded-2xl border bg-rock-850 px-4 py-3";
  if (state.phase === "connecting")
    return (
      <p role="status" className={`${box} border-rock-700 text-chalk-dim`}>
        {tr("Připojuji se k počítači…")}
      </p>
    );
  if (state.phase === "denied")
    return (
      <div role="alert" className={`${box} border-cinnabar/50`}>
        {state.reason === "other_version" ? (
          <p>{tr("Aplikace a Golem v počítači mají každý jinou verzi spojení. Aktualizuj obojí.")}</p>
        ) : (
          <>
            <p>{tr("Počítač telefonu odebral přístup. Když je to omyl, spáruj ho znovu.")}</p>
            <button type="button" onClick={() => native().unpair()} className={`${button} mt-3`}>
              {tr("Spárovat znovu")}
            </button>
          </>
        )}
      </div>
    );
  return (
    <div role="alert" className={`${box} border-brass/50`}>
      <p className="font-medium">{tr("Počítač {0} neodpovídá", state.computer ?? "")}</p>
      <p className="mt-0.5 text-[14px] text-chalk-dim">
        {state.reason === "other_computer"
          ? tr("Na jeho adrese odpovídá jiné zařízení. Jsi nejspíš v cizí síti.")
          : tr("Zkouším to dál sám. Počítač musí být zapnutý a Golem na něm běžet; mimo domov zapni v telefonu Tailscale.")}
      </p>
      <button type="button" onClick={() => native().retry()} className={`${button} mt-3`}>
        {tr("Zkusit hned")}
      </button>
    </div>
  );
}
