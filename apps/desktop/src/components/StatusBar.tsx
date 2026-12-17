import { useGolem } from "../store";

const modes = [
  { id: "ask", label: "Ptát se" },
  { id: "plan", label: "Jen plán" },
  { id: "accept-edits", label: "Úpravy bez ptaní" },
  { id: "auto", label: "Automaticky" },
];

function k(n: number) {
  return n >= 1000 ? `${(n / 1000).toFixed(1)}K` : String(n);
}

/** VRAM a teplota GPU; klik otevře Monitoring. Stav nese i slovo, ne jen barva. */
function MachineChip() {
  const { monitor, monitorOpen, setMonitorOpen } = useGolem();
  const g = monitor?.gpus[0];
  const vram = g && g.vram_total_mib ? (g.vram_used_mib / g.vram_total_mib) * 100 : null;
  const temp = g?.temp_c ?? null;
  const hot = temp != null && temp >= 83;
  const full = vram != null && vram >= 92;
  const nf = (v: number, d = 1) => v.toLocaleString("cs-CZ", { maximumFractionDigits: d, minimumFractionDigits: d });
  return (
    <button
      onClick={() => setMonitorOpen(!monitorOpen)}
      className={`flex shrink-0 items-center gap-2 rounded px-1.5 py-0.5 hover:bg-clay-800 ${monitorOpen ? "bg-clay-800 text-parchment" : ""}`}
      title="Monitoring: GPU, paměť, model a agent"
    >
      {g ? (
        <>
          <span className={full ? "text-brass" : ""}>
            VRAM {nf(g.vram_used_mib / 1024)}/{nf(g.vram_total_mib / 1024)} GB{full && " ▲"}
          </span>
          {temp != null && <span className={hot ? "text-brass" : ""}>{nf(temp, 0)} °C{hot && " ▲"}</span>}
        </>
      ) : (
        "Monitoring"
      )}
    </button>
  );
}

export function StatusBar() {
  const { link, session, running, stats, setMode } = useGolem();
  const ctx = session?.ctx_size ?? null;
  const used = stats.prompt || session?.context_tokens || 0;
  const pct = ctx ? Math.min(100, (used / ctx) * 100) : 0;
  const linkText = { open: "Připojeno k démonovi", connecting: "Připojuji…", closed: "Démon neběží", unauthorized: "Bez přístupu (token)" }[link];

  return (
    <footer className="flex h-9 shrink-0 items-center gap-5 overflow-hidden border-t border-clay-700 bg-clay-850 px-4 font-display text-[13px] whitespace-nowrap text-parchment-dim">
      <span className="flex items-center gap-2">
        <span className={`h-2 w-2 rounded-full ${link === "open" ? "bg-verdigris" : link === "connecting" ? "bg-clay-400" : "bg-cinnabar"}`} />
        {linkText}
      </span>
      {session && (
        <>
          <label className="flex items-center gap-2">
            Režim
            <select
              value={session.mode}
              onChange={(e) => setMode(e.target.value)}
              disabled={running === session.id}
              className="rounded border border-clay-700 bg-clay-900 px-1.5 py-0.5 text-parchment"
            >
              {modes.map((m) => (
                <option key={m.id} value={m.id}>
                  {m.label}
                </option>
              ))}
            </select>
          </label>
          <span className="hidden items-center gap-2 min-[760px]:flex" title="Obsazené okno kontextu">
            {used > 0 ? `Kontext ${k(used)}${ctx ? ` z ${k(ctx)}` : ""}` : ctx ? `Okno kontextu ${k(ctx)}` : ""}
            {ctx && used > 0 && (
              <span className="inline-block h-1.5 w-20 overflow-hidden rounded bg-clay-700">
                <span className={`block h-full ${pct > 75 ? "bg-brass" : "bg-verdigris-dim"}`} style={{ width: `${pct}%` }} />
              </span>
            )}
          </span>
          {stats.genTokS > 0 && <span>{stats.genTokS.toFixed(1)} tok/s</span>}
          <span className="ml-auto">{running === session.id ? "Agent pracuje – Esc zastaví" : running ? "Agent pracuje v jiné relaci" : "Připraveno"}</span>
        </>
      )}
      {link === "open" && (
        <span className={session ? "" : "ml-auto"}>
          <MachineChip />
        </span>
      )}
    </footer>
  );
}
