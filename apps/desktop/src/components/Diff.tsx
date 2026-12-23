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
  const shown = rows.slice(0, 400);
  return (
    <pre className="min-w-max py-2 leading-[1.5]">
      {shown.map(([k, l], i) => (
        <div key={i} className={`px-3 ${k === "+" ? "bg-moss/15 text-chalk" : k === "-" ? "bg-cinnabar/15 text-chalk-dim" : "text-rock-400"}`}>
          <span className="mr-2 inline-block w-2 select-none">{k}</span>
          {l || " "}
        </div>
      ))}
      {rows.length > shown.length && <div className="px-3 text-rock-400">… a dalších {rows.length - shown.length} řádků</div>}
    </pre>
  );
}
