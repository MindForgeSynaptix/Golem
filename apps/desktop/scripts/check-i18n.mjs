// Kontrola překladu rozhraní: každý text v `tr("…")` musí být ve slovníku src/en.ts.
import { readFileSync, readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";

const src = join(dirname(fileURLToPath(import.meta.url)), "../src");
const parse = (f) => ts.createSourceFile(f, readFileSync(f, "utf8"), ts.ScriptTarget.Latest, true, f.endsWith("x") ? ts.ScriptKind.TSX : ts.ScriptKind.TS);
const walk = (n, f) => (f(n), ts.forEachChild(n, (c) => walk(c, f)));

const known = new Set();
walk(parse(join(src, "en.ts")), (n) => {
  if (ts.isPropertyAssignment(n)) known.add(n.name.text);
});
// stejné v obou jazycích
const SAME = /^[\s,.:·–\-\d{}]*(GB|MB|MB\/s|ms|USD|VRAM|RAM|KV cache|Prefill|Agent|p95 \(ms\)|°C|\{0\} tok\/s|A|N|S|m:|Subagent( \{0\})?|Golem v[\d.]+|\.golem\/mcp\.json|llama-server|K|p\. b\.)?[\s,.:]*$/;
const used = new Map();
const files = [...readdirSync(src), ...["components", "mobile"].flatMap((d) => readdirSync(join(src, d)).map((f) => `${d}/${f}`))].filter((f) => /\.tsx?$/.test(f) && !/(^|\/)(i18n|en|demo)\.tsx?$/.test(f));
for (const f of files)
  walk(parse(join(src, f)), (n) => {
    if (ts.isCallExpression(n) && ts.isIdentifier(n.expression) && n.expression.text === "tr" && n.arguments[0] && ts.isStringLiteralLike(n.arguments[0])) used.set(n.arguments[0].text, f);
  });
const missing = [...used].filter(([k]) => !known.has(k) && !SAME.test(k));
for (const [k, f] of missing) console.log(`${f}: ${JSON.stringify(k)}`);
console.log(`${used.size} textů, chybí ${missing.length}`);
if (process.argv.includes("--unused")) for (const k of known) if (!used.has(k)) console.log("nepoužitý:", JSON.stringify(k));
process.exit(missing.length ? 1 : 0);
