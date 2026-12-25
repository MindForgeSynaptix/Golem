import { tr } from "./i18n";
// České popisky nástrojů agenta (v chatu, u schvalování).
const LABELS: Record<string, string> = {
  read: tr("Čtení"),
  write: tr("Zápis"),
  edit: tr("Úprava"),
  shell: tr("Příkaz"),
  shell_job: tr("Příkaz na pozadí"),
  grep: tr("Hledání v textu"),
  glob: tr("Hledání souborů"),
  web: "Web",
  task: "Subagent",
  advisor: tr("Poradce"),
  golem_setup: tr("Nastavení Golema"),
  team: tr("Tým agentů"),
  todo: tr("Postup"),
  skill: tr("Dovednost"),
  memory: tr("Paměť"),
  kb: tr("Dokumenty"),
  git_status: tr("Stav gitu"),
  git_diff: tr("Změny v gitu"),
  git_log: tr("Historie gitu"),
  image_generate: tr("Obrázek"),
  music_generate: tr("Hudba"),
  sfx_generate: tr("Zvukový efekt"),
  tts_speak: tr("Namluvení"),
  video_look: tr("Rozbor videa"),
  video_make: tr("Skládání videa"),
  subagent_merge: tr("Převzetí práce"),
  screen_apps: tr("Programy na počítači"),
  screen_look: tr("Čtení okna"),
  screen_click: tr("Kliknutí v okně"),
  screen_type: tr("Psaní do okna"),
  screen_key: tr("Klávesa v okně"),
  screen_scroll: tr("Posun okna"),
  screen_drag: tr("Tažení myší"),
};

export function toolLabel(tool: string): string {
  if (LABELS[tool]) return LABELS[tool];
  if (tool.startsWith("browser_")) return tr("Prohlížeč: {0}", tool.slice(8));
  if (tool.startsWith("lsp_")) return tr("Kód: {0}", tool.slice(4));
  // nástroj připojeného programu: mcp__video-prepis__video_info
  const mcp = /^mcp__(.+?)__(.+)$/.exec(tool);
  if (mcp) return `${mcp[1]}: ${mcp[2].replace(/_/g, " ")}`;
  return tool;
}

/** Cesta uvnitř projektu relativně k němu; mimo projekt beze změny. */
export function relPath(path: string, project?: string | null): string {
  if (!project) return path;
  const norm = (p: string) => p.replace(/^\\\\\?\\/, "").replace(/\\/g, "/").replace(/\/+$/, "");
  const p = norm(path);
  const root = norm(project);
  if (p.toLowerCase() === root.toLowerCase()) return tr("složka projektu");
  return p.toLowerCase().startsWith(root.toLowerCase() + "/") ? p.slice(root.length + 1) : path;
}
