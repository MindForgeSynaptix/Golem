/** Ikony aplikace (tah 1,6; dědí barvu textu). */
const paths = {
  plus: "M12 5v14M5 12h14",
  chat: "M20 11.5a7.5 7.5 0 0 1-11 6.6L4 20l1.9-4.6A7.5 7.5 0 1 1 20 11.5Z",
  chevron: "m9 6 6 6-6 6",
  folder: "M3.5 7.5a2 2 0 0 1 2-2h3.6l2 2.2h7.4a2 2 0 0 1 2 2v7.3a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2Z",
  folderPlus: "M3.5 7.5a2 2 0 0 1 2-2h3.6l2 2.2h7.4a2 2 0 0 1 2 2v7.3a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2ZM12 11v5M9.5 13.5h5",
  clock: "M12 3.8a8.2 8.2 0 1 0 0 16.4 8.2 8.2 0 0 0 0-16.4ZM12 7.6V12l3 2",
  search: "M11 4.5a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13ZM16 16l4 4",
  clip: "m19 11.5-7.4 7.2a4.4 4.4 0 0 1-6.2-6.3l7.8-7.6a2.9 2.9 0 0 1 4.1 4.2l-7.6 7.4a1.4 1.4 0 0 1-2-2l6.7-6.5",
  more: "M6 12h.01M12 12h.01M18 12h.01",
  activity: "M3.5 12.5h4l2.5-7 4 13 2.5-6h4",
  layers: "m12 4 8 4.2-8 4.2-8-4.2ZM4.5 12.4 12 16.3l7.5-3.9M4.5 16.2 12 20l7.5-3.8",
  plug: "M9 4v4M15 4v4M6.5 8h11v3a5.5 5.5 0 0 1-11 0ZM12 16.5V20",
  list: "M9 7h11M9 12h11M9 17h11M4 7l1 1 1.6-2M4 12l1 1 1.6-2M4 17l1 1 1.6-2",
  image: "M4 6.5a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v11a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2ZM8.8 10.4h.01M4.5 17l4.7-4.4 3.3 3 3-2.6 4 3.6",
  book: "M12 6.5C10 5 7 4.6 4 5v13c3-.4 6 0 8 1.5 2-1.5 5-1.9 8-1.5V5c-3-.4-6 0-8 1.5ZM12 6.5v13",
  memory: "M12 5.5a3 3 0 0 0-5.6 1.4A3.2 3.2 0 0 0 5 12.6a3.2 3.2 0 0 0 2.6 4.9A2.6 2.6 0 0 0 12 18.6Zm0 0a3 3 0 0 1 5.6 1.4 3.2 3.2 0 0 1 1.4 5.7 3.2 3.2 0 0 1-2.6 4.9 2.6 2.6 0 0 1-4.4 1.1",
  target: "M12 3.8a8.2 8.2 0 1 0 0 16.4 8.2 8.2 0 0 0 0-16.4ZM12 8.4a3.6 3.6 0 1 0 0 7.2 3.6 3.6 0 0 0 0-7.2ZM12 12h.01",
  gauge: "M4.5 17a8.5 8.5 0 1 1 15 0M12 14l3.6-4.6",
  send: "M12 19V5.5M6 11l6-6 6 6",
  stop: "M7.5 7.5h9v9h-9Z",
  menu: "M4 7h16M4 12h16M4 17h16",
  close: "m6 6 12 12M18 6 6 18",
  check: "m5 12.5 4.5 4.5L19 7.5",
  pencil: "m5 19 .8-3.6L16.4 4.8a1.7 1.7 0 0 1 2.4 0l.4.4a1.7 1.7 0 0 1 0 2.4L8.6 18.2Z",
  archive: "M4 5h16v4H4ZM5.5 9v8.5a1.5 1.5 0 0 0 1.5 1.5h10a1.5 1.5 0 0 0 1.5-1.5V9M10 13h4",
  play: "M8 5.5v13l10.5-6.5Z",
  pause: "M8.5 6v12M15.5 6v12",
  trash: "M5 7h14M10 7V5h4v2M7 7l.8 12h8.4L17 7M10.5 10.5v5M13.5 10.5v5",
  shield: "M12 3.8 5 6.6v5c0 4.3 2.9 7.3 7 8.7 4.1-1.4 7-4.4 7-8.7v-5Z",
  back: "M19 12H5M11 18l-6-6 6-6",
  up: "M12 18V6M7 11l5-5 5 5",
  copy: "M9 9h10v10H9ZM15 9V5H5v10h4",
  down: "m6 9 6 6 6-6",
  mic: "M12 4a2.6 2.6 0 0 0-2.6 2.6v4.8a2.6 2.6 0 0 0 5.2 0V6.6A2.6 2.6 0 0 0 12 4ZM6.5 11.2a5.5 5.5 0 0 0 11 0M12 16.7V20",
  micOff: "M9.4 9.4v2a2.6 2.6 0 0 0 4.2 2M14.6 10.6v-4a2.6 2.6 0 0 0-5-1M6.5 11.2a5.5 5.5 0 0 0 8.8 4.4M17.5 11.2c0 .8-.2 1.5-.5 2.2M12 16.7V20M4.5 4.5l15 15",
  wave: "M4 10v4M8 7v10M12 4.5v15M16 8v8M20 10.5v3",
  speaker: "M4.5 9.5v5h3.2l4.3 3.8V5.7L7.7 9.5ZM15.5 9a4.2 4.2 0 0 1 0 6M18 6.5a7.8 7.8 0 0 1 0 11",
  save: "M12 4.5V15M7.5 11l4.5 4.5 4.5-4.5M5 19.5h14",
  redo: "M19.5 12a7.5 7.5 0 1 1-2.4-5.5L19.5 9M19.5 4.5V9H15",
  diff: "M12 5v8M8 9h8M8 18h8",
  sliders: "M4 7h9M17 7h3M4 17h3M11 17h9M15 4.8v4.4M9 14.8v4.4",
  cloud: "M7.5 18a4 4 0 0 1-.6-7.9 5.5 5.5 0 0 1 10.6-.6A4.3 4.3 0 0 1 17 18Z",
  chip: "M7.5 7.5h9v9h-9ZM10 4v3.5M14 4v3.5M10 16.5V20M14 16.5V20M4 10h3.5M4 14h3.5M16.5 10H20M16.5 14H20",
  branch: "M7 5v14M7 14c0-4 10-2 10-7M7 5h.01M17 7h.01",
} as const;

export type IconName = keyof typeof paths;

export function Icon({ name, size = 18, className = "" }: { name: IconName; size?: number; className?: string }) {
  return (
    <svg
      viewBox="0 0 24 24"
      width={size}
      height={size}
      fill="none"
      stroke="currentColor"
      strokeWidth={name === "more" ? 2.6 : 1.6}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      className={`shrink-0 ${className}`}
    >
      <path d={paths[name]} />
    </svg>
  );
}
