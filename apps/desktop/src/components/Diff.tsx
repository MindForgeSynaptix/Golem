import { tr } from "../i18n";
/** Co se v souboru mění: u úpravy staré a nové řádky, u zápisu celý nový obsah. */
export function Diff({ args }: { args: Record<string, unknown> }) {
  const str = (v: unknown) => (typeof v === "string" ? v : "");
  const before = str(args.old_text);
  const after = str(args.new_text ?? args.content);
  const a = before ? before.split("\n") : [];
  const b = after.split("\n");
  // společný začátek a konec jen jako okolí
  let head = 0;
  while (head < a.length && head < b.length && a[head] === b[head]) head++;
  let tail = 0;
  while (tail < a.length - head && tail < b.length - head && a[a.length - 1 - tail] === b[b.length - 1 - tail]) tail++;
  const rows: [string, string][] = [
    ...a.slice(0, head).map((l): [string, string] => [" ", l]),
    ...a.slice(head, a.length - tail).map((l): [string, string] => ["-", l]),
    ...b.slice(head, b.length - tail).map((l): [string, string] => ["+", l]),
    ...b.slice(b.length - tail).map((l): [string, string] => [" ", l]),
  ];
  return <DiffLines rows={rows.slice(0, 400)} more={rows.length - 400} />;
}

export function DiffLines({ rows, more = 0 }: { rows: [string, string][]; more?: number }) {
  return (
    <pre className="min-w-max py-2 leading-[1.5]">
      {rows.map(([k, l], i) => (
        <div key={i} className={`px-3 ${k === "+" ? "bg-moss/15 text-chalk" : k === "-" ? "bg-cinnabar/15 text-chalk-dim" : "text-rock-400"}`}>
          <span className="mr-2 inline-block w-2 select-none">{k}</span>
          {l || " "}
        </div>
      ))}
      {more > 0 && <div className="px-3 text-rock-400">{tr("… a dalších")} {more} {tr("řádků")}</div>}
    </pre>
  );
}
