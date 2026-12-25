export const primary = "min-h-12 w-full rounded-xl bg-glow px-4 font-medium text-rock-950 active:brightness-90 disabled:opacity-50";
export const button = "min-h-11 rounded-xl border border-rock-600 px-4 active:bg-rock-800 disabled:opacity-50";
export const iconButton = "flex h-11 w-11 shrink-0 items-center justify-center rounded-xl text-chalk-dim active:bg-rock-800";
/** Poslední část cesty ke složce. */
export const folder = (path: string) => path.split(/[\\/]/).filter(Boolean).pop() ?? path;
