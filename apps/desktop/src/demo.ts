// Výkonový test (docs/14 akceptace „UI 60 fps při 2 000 zprávách“): `?demo=2000` načte
// syntetickou relaci a `window.golemPerf()` projede seznam od začátku do konce a změří snímky.
import { fromMessages, type UiMessage } from "./items";

export function demoMessages(n: number): UiMessage[] {
  const out: UiMessage[] = [];
  for (let i = 0; out.length < n; i++) {
    out.push({ role: "user", text: `Úkol ${i + 1}: oprav padající test v modulu parser_${i % 17}.rs a spusť testy.` });
    out.push({
      role: "assistant",
      text: "",
      reasoning: "Nejdřív si přečtu soubor a najdu, kde se liší očekávaný výstup. ".repeat(3),
      tool_calls: [{ id: `c${i}`, name: "read", arguments: { path: `src/parser_${i % 17}.rs` } }],
    });
    out.push({ role: "tool", text: "1\tfn parse(input: &str) -> Result<Ast, Error> {\n2\t    …", tool_call_id: `c${i}` });
    out.push({
      role: "assistant",
      text: `Chyba byla v ošetření prázdného vstupu. Upravil jsem \`parse\`:\n\n\`\`\`rust\nif input.trim().is_empty() {\n    return Err(Error::Empty);\n}\n\`\`\`\n\n| test | stav |\n|---|---|\n| parse_empty | ✓ |\n| parse_nested | ✓ |\n\nVšech **48 testů** prošlo.`,
    });
  }
  return out.slice(0, n);
}

export function demoItems(n: number) {
  return fromMessages(demoMessages(n));
}

/** Projede scroll kontejner od začátku do konce za `ms` a vrátí statistiku snímků. */
export function measureScroll(el: HTMLElement, ms = 6000): Promise<{ frames: number; fps: number; p95: number; worst: number }> {
  return new Promise((resolve) => {
    el.scrollTop = 0;
    const times: number[] = [];
    let start = 0;
    let last = 0;
    const step = (t: number) => {
      if (!start) start = last = t;
      else times.push(t - last);
      last = t;
      const k = Math.min(1, (t - start) / ms);
      el.scrollTop = k * (el.scrollHeight - el.clientHeight);
      if (k < 1) requestAnimationFrame(step);
      else {
        const sorted = [...times].sort((a, b) => a - b);
        resolve({
          frames: times.length,
          fps: Math.round((times.length / (t - start)) * 1000),
          p95: Math.round(sorted[Math.floor(sorted.length * 0.95)] * 10) / 10,
          worst: Math.round(sorted[sorted.length - 1] * 10) / 10,
        });
      }
    };
    requestAnimationFrame(step);
  });
}
