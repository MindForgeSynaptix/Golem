import { LOCALE } from "./i18n";

/** Velikost souboru v GB, malého v MB. */
export const gb = (b: number) =>
  b > 0 && b < 5e7
    ? `${(b / 1e6).toLocaleString(LOCALE, { maximumFractionDigits: 1 })} MB`
    : `${(b / 1e9).toLocaleString(LOCALE, { maximumFractionDigits: b < 1e10 ? 1 : 0 })} GB`;
