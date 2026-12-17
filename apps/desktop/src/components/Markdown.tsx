import { memo } from "react";
import ReactMarkdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { openMemory } from "../memory";

/** Rozdělí Markdown na bloky u prázdných řádků mimo bloky kódu. */
export function splitBlocks(text: string): string[] {
  const out: string[] = [];
  let cur: string[] = [];
  let fence = false;
  for (const line of text.split("\n")) {
    if (/^\s*(```|~~~)/.test(line)) fence = !fence;
    if (!fence && line.trim() === "" && cur.length) {
      out.push(cur.join("\n"));
      cur = [];
      continue;
    }
    cur.push(line);
  }
  if (cur.length) out.push(cur.join("\n"));
  return out;
}

/** Citace vzpomínek `[m:ABC123]` → odkaz na detail v panelu Paměť (mimo bloky kódu). */
export function linkCitations(text: string): string {
  if (!text.includes("[m:")) return text;
  let fence = false;
  return text
    .split("\n")
    .map((line) => {
      if (/^\s*(```|~~~)/.test(line)) fence = !fence;
      if (fence) return line;
      // mimo `inline kód`: liché úseky po rozdělení podle zpětných apostrofů jsou kód
      return line
        .split("`")
        .map((part, i) => (i % 2 ? part : part.replace(/\[m:([0-9A-Za-z]{6})\](?!\()/g, "[m:$1](#m:$1)")))
        .join("`");
    })
    .join("\n");
}

const components: Components = {
  a({ href, children, ...rest }) {
    if (href?.startsWith("#m:")) {
      const id = href.slice(3);
      return (
        <button type="button" className="cite" onClick={() => openMemory(id)} title="Otevřít vzpomínku v panelu Paměť">
          {children}
        </button>
      );
    }
    return (
      <a href={href} {...rest}>
        {children}
      </a>
    );
  },
};

const Block = memo(function Block({ text }: { text: string }) {
  return (
    <ReactMarkdown remarkPlugins={[remarkGfm]} components={components}>
      {linkCitations(text)}
    </ReactMarkdown>
  );
});

/**
 * Markdown po blocích: při streamování se znovu parsuje jen poslední (rozepsaný) blok,
 * hotové bloky zůstanou memoizované – cena snímku nezávisí na délce odpovědi.
 */
export function Markdown({ text }: { text: string }) {
  return (
    <div className="md">
      {splitBlocks(text).map((b, i) => (
        <Block key={i} text={b} />
      ))}
    </div>
  );
}
