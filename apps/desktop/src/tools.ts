// České popisky nástrojů agenta (v chatu, u schvalování).
const LABELS: Record<string, string> = {
  read: "Čtení",
  write: "Zápis",
  edit: "Úprava",
  shell: "Příkaz",
  shell_job: "Příkaz na pozadí",
  grep: "Hledání v textu",
  glob: "Hledání souborů",
  web: "Web",
  task: "Subagent",
  team: "Tým agentů",
  todo: "Postup",
  skill: "Dovednost",
  memory: "Paměť",
  kb: "Dokumenty",
  git_status: "Stav gitu",
  git_diff: "Změny v gitu",
  git_log: "Historie gitu",
  image_generate: "Obrázek",
  music_generate: "Hudba",
  sfx_generate: "Zvukový efekt",
  tts_speak: "Namluvení",
  video_look: "Rozbor videa",
  video_make: "Skládání videa",
  subagent_merge: "Převzetí práce",
  screen_apps: "Programy na počítači",
  screen_look: "Čtení okna",
  screen_click: "Kliknutí v okně",
  screen_type: "Psaní do okna",
  screen_key: "Klávesa v okně",
  screen_scroll: "Posun okna",
  screen_drag: "Tažení myší",
};

export function toolLabel(tool: string): string {
  if (LABELS[tool]) return LABELS[tool];
  if (tool.startsWith("browser_")) return `Prohlížeč: ${tool.slice(8)}`;
  if (tool.startsWith("lsp_")) return `Kód: ${tool.slice(4)}`;
  return tool;
}

/** Cesta uvnitř projektu relativně k němu; mimo projekt beze změny. */
export function relPath(path: string, project?: string | null): string {
  if (!project) return path;
  const norm = (p: string) => p.replace(/^\\\\\?\\/, "").replace(/\\/g, "/").replace(/\/+$/, "");
  const p = norm(path);
  const root = norm(project);
  if (p.toLowerCase() === root.toLowerCase()) return "složka projektu";
  return p.toLowerCase().startsWith(root.toLowerCase() + "/") ? p.slice(root.length + 1) : path;
}
