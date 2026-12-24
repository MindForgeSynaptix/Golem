import { tr } from "../i18n";
/** Dlouhá práce na pozadí: co se děje, poslední řádek výstupu a celý průběh. */
export interface Job {
  state: "running" | "done" | "failed" | "stopped";
  log: string[];
}

export function JobCard({ job, title, onStop }: { job: Job; title: string; onStop: () => void }) {
  const running = job.state === "running";
  const last = job.log[job.log.length - 1]?.trim();
  return (
    <section aria-live="polite" className="mb-6 rounded-2xl border border-rock-700 bg-rock-850 p-5">
      <div className="flex items-center gap-3">
        <span aria-hidden className={`h-2 w-2 shrink-0 rounded-full ${running ? "animate-pulse bg-glow" : job.state === "failed" ? "bg-cinnabar" : "bg-rock-500"}`} />
        <h2 className="min-w-0 flex-1 font-medium">{title}</h2>
        {running && (
          <button type="button" onClick={onStop} className="rounded-lg px-3 py-1 text-chalk-dim hover:bg-rock-800 hover:text-cinnabar">
            {tr("Zastavit")}
          </button>
        )}
      </div>
      {last && <p className={`mt-1 truncate pl-5 text-[13.5px] ${job.state === "failed" ? "text-cinnabar" : "text-chalk-dim"}`}>{last}</p>}
      {job.log.length > 1 && (
        <details className="mt-1 pl-5 text-[13px] text-rock-400">
          <summary className="cursor-pointer hover:text-chalk">{tr("Průběh")}</summary>
          <pre className="mt-1 max-h-72 overflow-auto font-mono text-[12px] whitespace-pre-wrap">{job.log.join("\n")}</pre>
        </details>
      )}
    </section>
  );
}
