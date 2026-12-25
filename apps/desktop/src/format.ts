import { LOCALE } from "./i18n";

/** Velikost souboru v GB. */
export const gb = (b: number) => `${(b / 1e9).toLocaleString(LOCALE, { maximumFractionDigits: b < 1e10 ? 1 : 0 })} GB`;
