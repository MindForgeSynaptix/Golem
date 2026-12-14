# GOLEM Desktop (Tauri 2 + React 19) – vznikne ve fázi F2

```powershell
pnpm create tauri-app . --template react-ts      # v této složce
pnpm add @tanstack/react-query @tanstack/react-router zustand
pnpm add -D tailwindcss @tailwindcss/vite
```

- Backend (`src-tauri`) používá crates workspace (`golem-types`, klient démona) – typy do TS přes `tauri-specta`.
- Rozložení, obrazovky a principy: [docs/12_UI_UX.md](../../docs/12_UI_UX.md).
- Komunikace s démonem: WebSocket `ws://127.0.0.1:7700/ws`, eventy podle `schemas/event.schema.json`.
