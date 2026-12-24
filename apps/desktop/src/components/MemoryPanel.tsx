import { useEffect, useMemo, useRef, useState } from "react";
import { useGolem } from "../store";
import {
  ACCESS_LABEL,
  EDGE_KIND_NAME,
  EDGE_LABEL,
  KIND_FORMS,
  KIND_LABEL,
  KIND_PLURAL,
  plural,
  STATUS_LABEL,
  RECORDS,
  scopeLabel,
  useMemory,
  type ConsolidationReport,
  type MemoryEdge,
  type MemoryItem,
  type MemoryNode,
  type MemoryOverview,
  type MemoryRecord,
} from "../memory";
import { LOCALE, tr } from "../i18n";

const nf = (v: number, d = 0) => v.toLocaleString(LOCALE, { maximumFractionDigits: d, minimumFractionDigits: d });
const date = (iso: string) => new Date(iso).toLocaleDateString(LOCALE, { day: "numeric", month: "numeric", year: "numeric" });
const dateTime = (iso: string) =>
  new Date(iso).toLocaleString(LOCALE, { day: "numeric", month: "numeric", hour: "2-digit", minute: "2-digit" });
/** Jen slovo ve správném tvaru (číslo je zvlášť). */
const word = (n: number, forms: [string, string, string]) => plural(n, forms).replace(/^\S+ /, "");
const sum = (o: Record<string, number>) => Object.values(o).reduce((a, b) => a + b, 0);

function kindBreakdown(kinds: Record<string, number>) {
  return Object.entries(kinds)
    .sort((a, b) => b[1] - a[1])
    .map(([k, n]) => plural(n, KIND_FORMS[k] ?? [k, k, k]))
    .join(", ");
}

// ——— přehled ———

function Figure({ value, label, note }: { value: string; label: string; note?: string }) {
  return (
    <div className="min-w-0">
      <div className="font-display text-[22px] leading-tight font-semibold tabular-nums">{value}</div>
      <div className="text-[13px] text-chalk-dim">{label}</div>
      {note && <div className="truncate text-[12.5px] text-rock-400" title={note}>{note}</div>}
    </div>
  );
}

/** Nové vzpomínky po dnech: jedna řada, popisek při najetí, tabulka jako text pro čtečky. */
function Timeline({ days }: { days: MemoryOverview["timeline"] }) {
  const [hover, setHover] = useState<number | null>(null);
  const totals = days.map((d) => sum(d.kinds));
  const max = Math.max(1, ...totals);
  const W = 600;
  const H = 64;
  const slot = W / days.length;
  const bar = Math.max(2, slot - 2);
  const h = hover == null ? null : days[hover];
  const label = (day: string) => new Date(day + "T12:00:00").toLocaleDateString(LOCALE, { day: "numeric", month: "numeric" });
  const total = totals.reduce((a, b) => a + b, 0);
  return (
    <div className="relative">
      <div className="mb-1 flex items-baseline justify-between text-[13px] text-chalk-dim">
        <span>{tr("Nové vzpomínky za")} {days.length} {tr("dní:")} {nf(total)}</span>
        <span className="text-rock-400 tabular-nums">{tr("nejvíc")} {nf(max)} {tr("za den")}</span>
      </div>
      <svg
        viewBox={`0 0 ${W} ${H}`}
        preserveAspectRatio="none"
        className="block h-16 w-full"
        role="img"
        aria-label={tr("Nové vzpomínky po dnech, celkem {0}", total)}
        onMouseLeave={() => setHover(null)}
      >
        <line x1={0} x2={W} y1={H - 1} y2={H - 1} className="stroke-rock-700" strokeWidth={1} vectorEffect="non-scaling-stroke" />
        {days.map((d, i) => {
          const v = totals[i];
          const bh = v ? Math.max(3, (v / max) * (H - 6)) : 0;
          return (
            <g key={d.day} onMouseEnter={() => setHover(i)}>
              <rect x={i * slot} y={0} width={slot} height={H} fill="transparent" />
              {v > 0 && (
                <rect
                  x={i * slot + (slot - bar) / 2}
                  y={H - 1 - bh}
                  width={bar}
                  height={bh}
                  rx={2}
                  className={hover === i ? "fill-glow" : "fill-glow-dim"}
                />
              )}
            </g>
          );
        })}
      </svg>
      <div className="mt-0.5 flex justify-between text-[12px] text-rock-400 tabular-nums">
        <span>{label(days[0].day)}</span>
        <span>{tr("dnes")}</span>
      </div>
      {h && (
        <div
          className="pointer-events-none absolute top-5 z-10 rounded border border-rock-700 bg-rock-950 px-2 py-1 text-[12.5px] whitespace-nowrap shadow-lg"
          style={{ left: `min(calc(${((hover! + 0.5) / days.length) * 100}% + 8px), calc(100% - 14rem))` }}
        >
          <span className="text-chalk-dim">{label(h.day)}:</span> {sum(h.kinds) ? kindBreakdown(h.kinds) : tr("nic nového")}
        </div>
      )}
      <table className="sr-only">
        <caption>{tr("Nové vzpomínky po dnech")}</caption>
        <tbody>
          {days.map((d) => (
            <tr key={d.day}>
              <th>{d.day}</th>
              <td>{kindBreakdown(d.kinds) || "0"}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function Overview({ o }: { o: MemoryOverview }) {
  const active = o.stats.status.active ?? 0;
  const retrieved = o.usage.access.retrieved?.count ?? 0;
  const used = o.usage.access.used?.count ?? 0;
  const c = o.consolidation;
  const last = c.last_report;
  return (
    <section aria-label={tr("Přehled paměti")} className="border-b border-rock-700 px-4 py-4 min-[760px]:px-6">
      <div className="grid grid-cols-2 gap-x-6 gap-y-3 min-[760px]:grid-cols-4">
        <Figure value={nf(active)} label={word(active, [tr("aktivní vzpomínka"), tr("aktivní vzpomínky"), tr("aktivních vzpomínek")])} note={kindBreakdown(o.stats.kind)} />
        <Figure
          value={o.usage.cite_rate == null ? "–" : `${nf(o.usage.cite_rate * 100)} %`}
          label={tr("vybavených agent použil")}
          note={tr("za 7 dní vybaveno {0}×, citováno {1}×", nf(retrieved), nf(used))}
        />
        <Figure
          value={nf(o.stats.edges)}
          label={word(o.stats.edges, [tr("vazba v grafu"), tr("vazby v grafu"), tr("vazeb v grafu")])}
          note={[plural(o.stats.pinned, [tr("připnutá"), tr("připnuté"), tr("připnutých")]), o.stats.status.archived ? tr("{0} v archivu", nf(o.stats.status.archived)) : null].filter(Boolean).join(", ")}
        />
        <Figure
          value={c.last ? dateTime(c.last) : tr("zatím ne")}
          label={tr("poslední konsolidace")}
          note={
            last
              ? tr("{0}, {1}, {2} do archivu", plural(last.reflections.length, [tr("reflexe"), tr("reflexe"), tr("reflexí")]), plural(last.contradictions.length, [tr("rozpor"), tr("rozpory"), tr("rozporů")]), last.archived.length)
              : c.cron
                ? tr("démon ji spustí po {0} min nečinnosti", c.idle_min)
                : tr("jen ručně (consolidation_cron je prázdný)")
          }
        />
      </div>
      {(o.stats.missing_vectors > 0 || !o.embedder) && (
        <p className="mt-3 text-[13px] text-brass">
          ▲{" "}
          {!o.embedder
            ? tr("Embedding server je vypnutý: vybavování jede jen přes fulltext.")
            : tr("Bez vektoru: {0} – doplní je konsolidace.", nf(o.stats.missing_vectors))}
        </p>
      )}
      <div className="mt-4">
        <Timeline days={o.timeline} />
      </div>
    </section>
  );
}

// ——— konsolidace ———

function ConsolidationResult({ r }: { r: ConsolidationReport }) {
  const select = useMemory((s) => s.select);
  const Id = ({ id }: { id: string }) => (
    <button onClick={() => select(id)} className="font-mono text-[12.5px] text-glow hover:underline">
      {tr("m:")}{id.slice(-6)}
    </button>
  );
  return (
    <div className="space-y-1 text-[13.5px]">
      <p>
        {r.dry_run ? tr("Náhled (nic se nezměnilo): ") : tr("Hotovo: ")}
        {plural(r.clusters.length, [tr("shluk"), tr("shluky"), tr("shluků")])} {tr("k zobecnění")}
        {!r.dry_run &&
          `, ${plural(r.reflections.length, [tr("nová reflexe"), tr("nové reflexe"), tr("nových reflexí")])}, ${plural(r.skipped, [tr("zahozená"), tr("zahozené"), tr("zahozených")])}`}
        , {r.archived.length} {tr("do archivu")}
        {!!r.expired_records && tr(", {0} rozhovorů", plural(r.expired_records, [tr("prošlý záznam"), tr("prošlé záznamy"), tr("prošlých záznamů")]))}
        {r.reembedded > 0 && tr(", doplněno {0}", plural(r.reembedded, [tr("vektor"), tr("vektory"), tr("vektorů")]))}
        {r.dry_run && r.missing_vectors > 0 && tr(", {0} bez vektoru", r.missing_vectors)}.
      </p>
      {r.reflections.length > 0 && (
        <p className="flex flex-wrap gap-x-2">
          {tr("Reflexe:")} {r.reflections.map((id) => <Id key={id} id={id} />)}
        </p>
      )}
      {r.superseded?.map(([old, now]) => (
        <p key={old}>
          {tr("Změna:")} <Id id={now} /> {tr("nahradila")} <Id id={old} />
        </p>
      ))}
      {r.contradictions.map((k, i) => (
        <p key={i} className="text-brass">
          {tr("▲ Rozpor")} {k.ids.map((id) => <Id key={id} id={id} />)}: <span className="text-chalk">{k.description}</span>
        </p>
      ))}
      {r.errors.map((e, i) => (
        <p key={i} className="text-rock-400">{e}</p>
      ))}
    </div>
  );
}

// ——— výpis ———

function Filters({ o }: { o: MemoryOverview | null }) {
  const { filter, setFilter } = useMemory();
  const scopes = Object.keys(o?.stats.scope ?? {});
  const kinds = Object.keys(KIND_LABEL);
  const records = filter.status === RECORDS;
  const sel = "rounded border border-rock-700 bg-rock-900 px-1.5 py-1 text-[13px] text-chalk";
  return (
    <div className="flex flex-wrap items-center gap-2 border-b border-rock-700 px-3 py-2">
      <input
        type="search"
        value={filter.text}
        onChange={(e) => setFilter({ text: e.target.value })}
        placeholder={tr("Hledat ve vzpomínkách…")}
        aria-label={tr("Hledat ve vzpomínkách")}
        className="min-w-0 flex-1 basis-40 rounded border border-rock-700 bg-rock-900 px-2 py-1 text-[13.5px] placeholder:text-rock-500"
      />
      <select value={filter.scope} onChange={(e) => setFilter({ scope: e.target.value })} aria-label={tr("Rozsah")} className={sel}>
        <option value="">{tr("všechny rozsahy")}</option>
        {scopes.map((s) => (
          <option key={s} value={s} title={s}>
            {scopeLabel(s)}
          </option>
        ))}
      </select>
      {!records && <select value={filter.kind} onChange={(e) => setFilter({ kind: e.target.value })} aria-label={tr("Druh")} className={sel}>
        <option value="">{tr("všechny druhy")}</option>
        {kinds.map((k) => (
          <option key={k} value={k}>
            {KIND_PLURAL[k]}
          </option>
        ))}
      </select>}
      <select value={filter.status} onChange={(e) => setFilter({ status: e.target.value })} aria-label={tr("Stav")} className={sel}>
        <option value="active">{tr("aktivní")}</option>
        <option value="archived">{tr("archiv")}</option>
        <option value="superseded">{tr("nahrazené")}</option>
        <option value="all">{tr("všechny")}</option>
        <option value={RECORDS}>{tr("rozhovory bez vzpomínky")}{o?.stats.records ? ` (${nf(o.stats.records)})` : ""}</option>
      </select>
      {!records && <label className="flex items-center gap-1.5 text-[13px] text-chalk-dim">
        <input type="checkbox" checked={filter.pinned} onChange={(e) => setFilter({ pinned: e.target.checked })} className="accent-glow" />
        {tr("připnuté")}
      </label>}
    </div>
  );
}

function Row({ m, active, onPick }: { m: MemoryItem; active: boolean; onPick: () => void }) {
  return (
    <li>
      <button
        onClick={onPick}
        aria-current={active || undefined}
        className={`block w-full border-l-2 px-3 py-2 text-left ${active ? "border-glow bg-rock-800" : "border-transparent hover:bg-rock-850"}`}
      >
        <div className="flex items-baseline gap-2 text-[12.5px] text-rock-400">
          <span className={m.kind === "reflection" ? "text-glow" : "text-chalk-dim"}>{KIND_LABEL[m.kind] ?? m.kind}</span>
          <span className="truncate" title={m.scope}>{scopeLabel(m.scope)}</span>
          <span className="ml-auto shrink-0 tabular-nums">{date(m.created_at)}</span>
        </div>
        <div className={`mt-0.5 line-clamp-2 text-[13.5px] ${m.status === "active" ? "" : "text-chalk-dim line-through decoration-rock-500"}`}>
          {m.content}
        </div>
        <div className="mt-0.5 flex gap-3 text-[12px] text-rock-400">
          <span className="font-mono">{tr("m:")}{m.short}</span>
          {m.pinned && <span className="text-brass">{tr("připnutá")}</span>}
          {m.status !== "active" && <span>{STATUS_LABEL[m.status]}</span>}
          {m.uses > 0 && <span>{tr("použita")} {m.uses}×</span>}
        </div>
      </button>
    </li>
  );
}

// ——— rozhovory bez vzpomínky ———

function Trust({ r }: { r: MemoryRecord }) {
  return r.origin === "tools" ? <span className="text-glow">{tr("zjištěno nástrojem")}</span> : <span className="text-brass">{tr("▲ neověřeno")}</span>;
}

function RecordRow({ r, active, onPick }: { r: MemoryRecord; active: boolean; onPick: () => void }) {
  const [question, ...answer] = r.text.split("\n");
  return (
    <li>
      <button
        onClick={onPick}
        aria-current={active || undefined}
        className={`block w-full border-l-2 px-3 py-2 text-left ${active ? "border-glow bg-rock-800" : "border-transparent hover:bg-rock-850"}`}
      >
        <div className="flex items-baseline gap-2 text-[12.5px] text-rock-400">
          <Trust r={r} />
          {r.scope && <span className="truncate" title={r.scope}>{scopeLabel(r.scope)}</span>}
          <span className="ml-auto shrink-0 tabular-nums">{date(r.created_at)}</span>
        </div>
        <div className={`mt-0.5 line-clamp-1 text-[13.5px] ${r.hidden ? "text-chalk-dim line-through decoration-rock-500" : ""}`}>
          {question.replace(/^Uživatel: /, "")}
        </div>
        <div className="line-clamp-2 text-[13px] text-chalk-dim">{answer.join(" ").replace(/^Agent \(závěr\): /, "")}</div>
        <div className="mt-0.5 flex gap-3 text-[12px] text-rock-400">
          <span className="font-mono">{tr("m:")}{r.short}</span>
          {r.hidden && <span>{tr("agent ho nepoužívá")}</span>}
          {r.uses > 0 && <span>{tr("použit")} {r.uses}×</span>}
        </div>
      </button>
    </li>
  );
}

function RecordDetail({ r }: { r: MemoryRecord }) {
  const forgetRecord = useMemory((s) => s.forgetRecord);
  return (
    <article className="max-w-[70ch] space-y-4">
      <div className="flex items-baseline gap-3 text-[13px]">
        <Trust r={r} />
        <span className="font-mono text-rock-400">{tr("m:")}{r.short}</span>
        <span className="ml-auto text-rock-400">{dateTime(r.created_at)}</span>
      </div>
      <p className="text-[14.5px] leading-relaxed break-words whitespace-pre-wrap">{r.text}</p>
      <p className="text-[13px] text-chalk-dim">
        {r.origin === "tools" ? (
          <>{tr("Údaj z odpovědi stál ve výstupu nástroje")}{r.source && <>: <code className="font-mono text-[12.5px] break-all text-chalk">{r.source}</code></>}.</>
        ) : (
          tr("Agent odpověděl bez podkladu. Dostane ji jen s upozorněním, že je neověřená.")
        )}{" "}
        {r.hidden && tr("Agent záznam označil za chybný a už ho nepoužívá. ")}
        {tr("Do kontextu jde, jen když na dotaz sedí líp než vzpomínky.")}
      </p>
      <button
        onClick={forgetRecord}
        className="rounded border border-rock-700 px-2 py-1 text-[13px] hover:bg-rock-800"
        title={tr("Smaže jen záznam v paměti, relace zůstane")}
      >
        {tr("Smazat záznam")}
      </button>
    </article>
  );
}

// ——— detail ———

function edgeClass(kind: string) {
  if (kind === "contradicts") return { stroke: "stroke-cinnabar", text: "text-cinnabar", dash: "5 4" };
  if (kind === "supersedes") return { stroke: "stroke-brass", text: "text-brass", dash: undefined };
  if (kind === "derived_from") return { stroke: "stroke-glow", text: "text-glow", dash: undefined };
  return { stroke: "stroke-rock-500", text: "text-chalk-dim", dash: undefined };
}

function edgeLabel(e: MemoryEdge) {
  const l = EDGE_LABEL[e.kind];
  return l ? l[e.direction === "out" ? 0 : 1] : e.kind;
}

/** Sousedé vzpomínky v grafu (1 krok): síla vazby = tloušťka čáry, druh = barva + popisek. */
function EgoGraph({ node, onPick }: { node: MemoryNode; onPick: (id: string) => void }) {
  const [hover, setHover] = useState<number | null>(null);
  const edges = node.edges.slice(0, 12);
  if (!edges.length) return <p className="text-[13px] text-rock-400">{tr("Zatím žádné vazby na jiné vzpomínky.")}</p>;
  const W = 360;
  const H = 220;
  const cx = W / 2;
  const cy = H / 2;
  const pos = edges.map((_, i) => {
    const a = -Math.PI / 2 + (i / edges.length) * Math.PI * 2;
    return { x: cx + Math.cos(a) * 130, y: cy + Math.sin(a) * 76 };
  });
  const kinds = [...new Set(edges.map((e) => e.kind))];
  const h = hover == null ? null : edges[hover];
  return (
    <div>
      <div className="relative">
        <svg viewBox={`0 0 ${W} ${H}`} className="block h-auto w-full max-w-[400px]" role="img" aria-label={tr("Graf vazeb: {0} sousedů", edges.length)}>
          {edges.map((e, i) => {
            const c = edgeClass(e.kind);
            return (
              <line
                key={i}
                x1={cx}
                y1={cy}
                x2={pos[i].x}
                y2={pos[i].y}
                className={c.stroke}
                strokeWidth={1 + e.weight * 2.5}
                strokeDasharray={c.dash}
                opacity={hover == null || hover === i ? 1 : 0.35}
              />
            );
          })}
          <circle cx={cx} cy={cy} r={11} className="fill-glow stroke-rock-900" strokeWidth={2} />
          {edges.map((e, i) => (
            <g
              key={i}
              tabIndex={0}
              role="button"
              aria-label={`${edgeLabel(e)}: ${e.other.content}`}
              className="cursor-pointer outline-none"
              onMouseEnter={() => setHover(i)}
              onMouseLeave={() => setHover(null)}
              onFocus={() => setHover(i)}
              onBlur={() => setHover(null)}
              onClick={() => onPick(e.other.id)}
              onKeyDown={(ev) => (ev.key === "Enter" || ev.key === " ") && onPick(e.other.id)}
            >
              <circle cx={pos[i].x} cy={pos[i].y} r={14} fill="transparent" />
              <circle
                cx={pos[i].x}
                cy={pos[i].y}
                r={7}
                className={`${e.other.status === "active" ? "fill-chalk-dim" : "fill-rock-500"} stroke-rock-900 ${hover === i ? "stroke-glow" : ""}`}
                strokeWidth={2}
              />
              <text x={pos[i].x} y={pos[i].y + (pos[i].y >= cy ? 24 : -14)} textAnchor="middle" className="fill-rock-400 font-mono text-[14px]">
                {e.other.short}
              </text>
            </g>
          ))}
        </svg>
        {h && (
          <div className="pointer-events-none absolute inset-x-0 bottom-0 rounded border border-rock-700 bg-rock-950/95 px-2 py-1 text-[12.5px]">
            <span className={edgeClass(h.kind).text}>{edgeLabel(h)}</span> · {KIND_LABEL[h.other.kind] ?? h.other.kind}: {h.other.content}
          </div>
        )}
      </div>
      <ul className="mt-1 flex flex-wrap gap-x-4 gap-y-1 text-[12.5px]" aria-label={tr("Legenda vazeb")}>
        {kinds.map((k) => {
          const c = edgeClass(k);
          return (
            <li key={k} className="flex items-center gap-1.5">
              <svg width="18" height="6" aria-hidden>
                <line x1="0" x2="18" y1="3" y2="3" className={c.stroke} strokeWidth={2} strokeDasharray={c.dash ? "4 3" : undefined} />
              </svg>
              <span className={c.text}>{EDGE_KIND_NAME[k] ?? k}</span>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

function Detail({ d }: { d: MemoryNode }) {
  const { select, pin, forget, restore, revise } = useMemory();
  const [editing, setEditing] = useState(false);
  const [text, setText] = useState(d.content);
  useEffect(() => {
    setEditing(false);
    setText(d.content);
  }, [d.id, d.content]);
  const prov = d.provenance as { author?: string; revised_from?: string; imported_at?: string; derived_from?: string[] };
  const author =
    { user: tr("uživatel (ručně)"), consolidation: tr("konsolidace"), encoder: tr("enkodér po běhu"), tool: tr("agent nástrojem memory"), import: "import" }[prov.author ?? ""] ??
    prov.author ??
    "–";
  const supersededBy = d.edges.find((e) => e.kind === "supersedes" && e.direction === "in");
  const counts = Object.entries(d.access.counts)
    .map(([k, n]) => `${ACCESS_LABEL[k] ?? k} ${n}×`)
    .join(", ");
  const btn = "rounded border border-rock-700 px-2.5 py-1 text-[13px] hover:bg-rock-800 disabled:opacity-50";
  return (
    <article className="space-y-5" aria-label={tr("Vzpomínka m:{0}", d.short)}>
      <div>
        <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1 text-[13px] text-chalk-dim">
          <span className={d.kind === "reflection" ? "text-glow" : ""}>{KIND_LABEL[d.kind] ?? d.kind}</span>
          <span title={d.scope}>{scopeLabel(d.scope)}</span>
          <span className="font-mono text-rock-400">{tr("m:")}{d.short}</span>
          {d.status !== "active" && <span className="text-brass">{STATUS_LABEL[d.status]}</span>}
          {d.pinned && <span className="text-brass">{tr("připnutá")}</span>}
        </div>
        {editing ? (
          <form
            className="mt-2"
            onSubmit={(e) => {
              e.preventDefault();
              revise(text);
            }}
          >
            <textarea
              value={text}
              onChange={(e) => setText(e.target.value)}
              rows={Math.min(10, Math.max(3, Math.ceil(text.length / 70)))}
              aria-label={tr("Opravený obsah vzpomínky")}
              className="w-full rounded border border-glow-dim bg-rock-900 px-2 py-1.5 text-[14.5px] leading-relaxed"
              autoFocus
            />
            <p className="mt-1 text-[12.5px] text-rock-400">{tr("Uloží se jako nová verze; původní zůstane v historii jako nahrazená.")}</p>
            <div className="mt-2 flex gap-2">
              <button type="submit" disabled={!text.trim() || text.trim() === d.content} className="rounded bg-glow px-3 py-1 text-[13px] font-medium text-rock-950 disabled:opacity-50">
                {tr("Uložit opravu")}
              </button>
              <button type="button" onClick={() => setEditing(false)} className={btn}>
                {tr("Zrušit")}
              </button>
            </div>
          </form>
        ) : (
          <p className="mt-2 max-w-[70ch] text-[15.5px] leading-relaxed whitespace-pre-wrap">{d.content}</p>
        )}
        {supersededBy && (
          <p className="mt-2 text-[13px] text-brass">
            {tr("▲ Nahrazena novější verzí")}{" "}
            <button onClick={() => select(supersededBy.other.id)} className="font-mono text-glow hover:underline">
              {tr("m:")}{supersededBy.other.short}
            </button>
          </p>
        )}
        {!editing && (
          <div className="mt-3 flex flex-wrap gap-2">
            {d.status === "active" && (
              <>
                <button onClick={() => setEditing(true)} className={btn}>
                  {tr("Opravit")}
                </button>
                <button onClick={() => pin(!d.pinned)} className={btn} title={tr("Připnutá vzpomínka se nikdy nezapomene")}>
                  {d.pinned ? tr("Odepnout") : tr("Připnout")}
                </button>
                <button onClick={forget} className={btn} title={tr("Z vybavování zmizí, z disku ne – jde obnovit")}>
                  {tr("Archivovat")}
                </button>
              </>
            )}
            {d.status === "archived" && (
              <button onClick={restore} className={btn}>
                {tr("Obnovit z archivu")}
              </button>
            )}
          </div>
        )}
      </div>

      <dl className="grid grid-cols-[9rem_1fr] gap-x-4 gap-y-1 text-[13px]">
        <dt className="text-rock-400">{tr("Vznikla")}</dt>
        <dd>{dateTime(d.created_at)}</dd>
        <dt className="text-rock-400">{tr("Zdroj")}</dt>
        <dd>
          {author}
          {prov.revised_from && (
            <>
              {" "}
              {tr("· oprava")}{" "}
              <button onClick={() => select(prov.revised_from!)} className="font-mono text-glow hover:underline">
                {tr("m:")}{prov.revised_from.slice(-6)}
              </button>
            </>
          )}
        </dd>
        <dt className="text-rock-400">{tr("Důležitost / jistota")}</dt>
        <dd className="tabular-nums">
          {nf(d.importance, 2)} / {nf(d.confidence, 2)} {tr("· síla")} {nf(d.strength, 1)}
        </dd>
        {d.entities.length > 0 && (
          <>
            <dt className="text-rock-400">{tr("Entity")}</dt>
            <dd>{d.entities.join(", ")}</dd>
          </>
        )}
        {d.tags.length > 0 && (
          <>
            <dt className="text-rock-400">{tr("Štítky")}</dt>
            <dd>{d.tags.join(", ")}</dd>
          </>
        )}
        <dt className="text-rock-400">{tr("Přístupy")}</dt>
        <dd>{counts || "–"}</dd>
        {d.last_access && (
          <>
            <dt className="text-rock-400">{tr("Naposledy")}</dt>
            <dd>{dateTime(d.last_access)}</dd>
          </>
        )}
        {!d.has_vector && (
          <>
            <dt className="text-rock-400">{tr("Vektor")}</dt>
            <dd className="text-brass">{tr("▲ chybí (najde se jen fulltextem)")}</dd>
          </>
        )}
      </dl>

      {!!d.episodes?.length && (
        <section>
          <h3 className="mb-2 font-display text-[14px] font-semibold">{tr("Původní záznam")}</h3>
          {d.episodes.map((e, i) => (
            <details key={e.id} open={i === 0} className="mb-2 text-[13px]">
              <summary className="cursor-pointer text-chalk-dim">{dateTime(e.created_at)}</summary>
              <p className="mt-1 max-h-72 max-w-[70ch] overflow-y-auto border-l border-rock-700 pl-3 leading-relaxed break-words whitespace-pre-wrap">{e.text}</p>
            </details>
          ))}
        </section>
      )}

      <section>
        <h3 className="mb-2 font-display text-[14px] font-semibold">{tr("Vazby")}</h3>
        <EgoGraph node={d} onPick={select} />
        {d.edges.length > 0 && (
          <ul className="mt-3 space-y-1.5 text-[13px]">
            {d.edges.map((e, i) => (
              <li key={i} className="grid grid-cols-[8.5rem_1fr] gap-3">
                <span className={edgeClass(e.kind).text}>{edgeLabel(e)}</span>
                <button onClick={() => select(e.other.id)} className="text-left hover:text-glow">
                  <span className="font-mono text-rock-400">{tr("m:")}{e.other.short}</span>{" "}
                  <span className={e.other.status === "active" ? "" : "text-chalk-dim line-through decoration-rock-500"}>{e.other.content}</span>
                </button>
              </li>
            ))}
          </ul>
        )}
      </section>
    </article>
  );
}

// ——— panel ———

export function MemoryPanel() {
  const link = useGolem((s) => s.link);
  const { overview, filter, records, record, items, next, loading, selected, detail, error, consolidating, consolidation, select, loadMore, consolidate, dismissConsolidation } = useMemory();
  const listRef = useRef<HTMLUListElement>(null);
  const [narrowDetail, setNarrowDetail] = useState(false);
  useEffect(() => setNarrowDetail(!!selected), [selected]);
  const showRecords = filter.status === RECORDS;
  const count = showRecords ? records.length : items.length;
  const empty = useMemo(() => !loading && count === 0, [loading, count]);

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <header className="flex shrink-0 flex-wrap items-end gap-x-4 gap-y-3 px-4 pt-6 pb-2 min-[760px]:px-6">
        <div className="min-w-0 flex-1 basis-64">
          <h1 className="font-display text-2xl font-semibold">{tr("Paměť")}</h1>
          <p className="mt-1 text-chalk-dim">{tr("Co si Golem pamatuje z rozhovorů a odkud to ví.")}</p>
        </div>
        <div className="flex items-center gap-2">
          <button
            onClick={() => consolidate(true)}
            disabled={!!consolidating || link !== "open"}
            className="rounded-lg px-3 py-1.5 text-chalk-dim hover:bg-rock-800 disabled:opacity-50"
            title={tr("Ukáže, co by konsolidace udělala – bez modelu a bez zápisu")}
          >
            {consolidating === "dry" ? tr("Počítám náhled…") : tr("Náhled konsolidace")}
          </button>
          <button
            onClick={() => consolidate(false)}
            disabled={!!consolidating || link !== "open"}
            className="rounded-lg bg-glow px-3.5 py-1.5 font-medium text-rock-950 hover:brightness-110 disabled:opacity-50"
            title={tr("Shluky → reflexe, rozpory, archivace starých (běží i v noci sama)")}
          >
            {consolidating === "run" ? tr("Konsoliduji…") : tr("Konsolidovat teď")}
          </button>
        </div>
      </header>

      {(consolidation || consolidating === "run") && (
        <div className="border-b border-rock-700 bg-rock-850 px-4 py-3 min-[760px]:px-6" role="status">
          <div className="flex items-start gap-3">
            <div className="min-w-0 flex-1">
              {consolidating === "run" && <p className="text-[13.5px] text-chalk-dim">{tr("Konsoliduji – s modelem to trvá zhruba minutu.")}</p>}
              {consolidation?.ok && consolidation.report && <ConsolidationResult r={consolidation.report} />}
              {consolidation && !consolidation.ok && <p className="text-[13.5px] text-cinnabar">{tr("Konsolidace selhala:")} {consolidation.error}</p>}
            </div>
            {consolidation && (
              <button onClick={dismissConsolidation} className="shrink-0 rounded px-2 text-chalk-dim hover:bg-rock-800" aria-label={tr("Zavřít výsledek konsolidace")}>
                ×
              </button>
            )}
          </div>
        </div>
      )}

      <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
        {overview ? <Overview o={overview} /> : !error && <p className="px-6 py-4 text-chalk-dim">{tr("Načítám…")}</p>}
        {error && !detail && !record && <p className="px-6 py-3 text-[13.5px] text-cinnabar">{error}</p>}

        <div className="grid flex-1 grid-cols-1 min-[900px]:grid-cols-[minmax(320px,420px)_minmax(0,1fr)]">
          <section aria-label={tr("Vzpomínky")} className={`border-rock-700 min-[900px]:border-r ${narrowDetail ? "hidden min-[900px]:block" : ""}`}>
            <Filters o={overview} />
            {empty ? (
              <p className="px-3 py-4 text-[13.5px] text-chalk-dim">{showRecords ? tr("Žádný takový rozhovor. Přibývají samy, když se na něco zeptáš a nic z toho nestojí za vzpomínku.") : tr("Žádná vzpomínka neodpovídá filtru.")}</p>
            ) : (
              <ul ref={listRef} className={loading ? "opacity-60" : ""}>
                {showRecords
                  ? records.map((r) => <RecordRow key={r.id} r={r} active={r.id === selected} onPick={() => select(r.id)} />)
                  : items.map((m) => <Row key={m.id} m={m} active={m.id === selected} onPick={() => select(m.id)} />)}
              </ul>
            )}
            {next != null && (
              <button onClick={loadMore} className="m-3 rounded px-2 py-1 text-[13px] text-glow hover:bg-rock-800">
                {tr("Načíst starší")}
              </button>
            )}
          </section>
          <section
            aria-label={tr("Detail vzpomínky")}
            className={`px-4 py-4 min-[760px]:px-6 min-[900px]:sticky min-[900px]:top-0 min-[900px]:max-h-[calc(100dvh-5.25rem)] min-[900px]:self-start min-[900px]:overflow-y-auto ${narrowDetail ? "" : "hidden min-[900px]:block"}`}
          >
            <button onClick={() => select(null)} className="mb-3 rounded px-2 py-1 text-[13px] text-chalk-dim hover:bg-rock-800 min-[900px]:hidden">
              {tr("Zpět na seznam")}
            </button>
            {error && (detail || record) && <p className="mb-3 text-[13.5px] text-cinnabar">{error}</p>}
            {detail ? (
              <Detail d={detail} />
            ) : record ? (
              <RecordDetail r={record} />
            ) : (
              <p className="max-w-[52ch] text-[13.5px] text-chalk-dim">
                {selected ? tr("Načítám…") : showRecords ? tr("Vyber rozhovor vlevo: uvidíš celé znění a z čeho agent vycházel.") : tr("Vyber vzpomínku vlevo: uvidíš, odkud pochází, jak často ji agent použil a s čím souvisí. Opravit ji můžeš přímo tady.")}
              </p>
            )}
          </section>
        </div>
      </div>
    </div>
  );
}
