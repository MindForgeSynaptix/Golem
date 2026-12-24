// Jazyk rozhraní. Zdrojem je čeština v kódu, angličtina je ve slovníku `en.ts` podle českého textu.
// Volba platí po znovunačtení okna, takže texty můžou být i v konstantách modulů.
import { en, enPatterns } from "./en";

export type Lang = "cs" | "en";
const KEY = "golem.lang";

function initial(): Lang {
  const saved = localStorage.getItem(KEY);
  return saved === "en" || saved === "cs" ? saved : "cs";
}
export const lang: Lang = initial();
export const LOCALE = lang === "en" ? "en-GB" : "cs-CZ";
if (typeof document !== "undefined") document.documentElement.lang = lang;

const missing = new Set<string>();
if (import.meta.env.DEV) Object.assign(window, { golemMissing: missing });

const fill = (text: string, args: unknown[]) => (args.length ? text.replace(/\{(\d)\}/g, (_, i) => String(args[Number(i)] ?? "")) : text);

/** Text rozhraní; `{0}`, `{1}` se nahradí hodnotami. */
export function tr(cs: string, ...args: unknown[]): string {
  if (lang === "cs") return fill(cs, args);
  const hit = en[cs];
  if (hit === undefined) missing.add(cs);
  return fill(hit ?? cs, args);
}

/** Text, který poslal démon: celé věty ze slovníku, věty s hodnotami podle vzorů. */
export function td<T extends string | null | undefined>(text: T): T {
  if (lang === "cs" || !text) return text;
  const hit = en[text];
  if (hit !== undefined) return hit as T;
  for (const [re, to] of enPatterns) if (re.test(text)) return text.replace(re, (...m: string[]) => to.replace(/\$(\d)/g, (_, i) => td(m[Number(i)] ?? ""))) as T;
  if (/[ěščřžýáíéúůťďň]/i.test(text)) missing.add(`démon: ${text}`);
  return text;
}

/** Uloží jazyk a znovu načte okno; `false` = nic se nemění. */
export function applyLanguage(next: string): boolean {
  if ((next !== "cs" && next !== "en") || next === lang) return false;
  localStorage.setItem(KEY, next);
  location.reload();
  return true;
}
