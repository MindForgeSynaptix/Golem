import { useGolem } from "../store";
import { tr } from "../i18n";

/** Hotový plán: pustit se do něj, nebo ho připomínkovat. */
export function PlanBar() {
  const { planReady, approvePlan, dismissPlan } = useGolem();
  if (!planReady) return null;
  return (
    <div className="px-3 min-[760px]:px-6">
      <div className="unfold mx-auto mb-2.5 flex max-w-[860px] flex-wrap items-center gap-2 rounded-2xl border border-glow-dim bg-rock-850 px-4 py-3">
        <span className="mr-auto font-medium">{tr("Plán je hotový. Pustit se do něj?")}</span>
        <button type="button" onClick={dismissPlan} className="rounded-lg px-3 py-1.5 text-chalk-dim hover:bg-rock-800">
          {tr("Napíšu připomínky")}
        </button>
        <button type="button" onClick={() => approvePlan("ask")} className="rounded-lg border border-rock-600 px-3 py-1.5 hover:bg-rock-800">
          {tr("Ano, změny potvrdím")}
        </button>
        <button type="button" onClick={() => approvePlan("accept-edits")} className="rounded-lg bg-glow px-3 py-1.5 font-medium text-rock-950 hover:brightness-110">
          {tr("Ano, bez ptaní")}
        </button>
      </div>
    </div>
  );
}
