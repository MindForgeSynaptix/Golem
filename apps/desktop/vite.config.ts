import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

// Jen vývoj v prohlížeči: spojení s démonem stejně jako v Tauri (token ze souboru GOLEMu),
// aby se token nemusel kopírovat do adresy. Server poslouchá jen na 127.0.0.1.
function golemConnection(): Plugin {
  return {
    name: "golem-connection",
    configureServer(server) {
      server.middlewares.use("/__golem/connection", (_req, res) => {
        const home = process.env.GOLEM_HOME ?? resolve(__dirname, "../..");
        let token = "";
        try {
          token = readFileSync(resolve(home, "data/auth.token"), "utf8").trim();
        } catch {
          /* démon ještě token nevytvořil */
        }
        // port démona z [server] port konfigurace (jiný GOLEM_HOME = jiný démon)
        let port = 7700;
        for (const file of ["config/golem.toml", "config/local.toml"]) {
          try {
            const m = /^\[server\][^[]*?^port\s*=\s*(\d+)/ms.exec(readFileSync(resolve(home, file), "utf8"));
            if (m) port = Number(m[1]);
          } catch {
            /* místní nastavení být nemusí */
          }
        }
        res.setHeader("Content-Type", "application/json");
        res.setHeader("Cache-Control", "no-store");
        res.end(JSON.stringify({ url: `ws://127.0.0.1:${port}/ws`, token }));
      });
    },
  };
}

// Jediná verze Golema je v hlavním Cargo.toml.
const version = /^version = "(.+)"$/m.exec(readFileSync(resolve(__dirname, "../../Cargo.toml"), "utf8"))?.[1] ?? "";

// Tauri očekává pevný port a nesmí se přepnout na jiný.
export default defineConfig({
  plugins: [react(), tailwindcss(), golemConnection()],
  define: { __APP_VERSION__: JSON.stringify(version) },
  clearScreen: false,
  // src-tauri (hlavně target/) nehlídat – build Rustu by vývojový server shodil
  server: { port: 1420, strictPort: true, host: "127.0.0.1", watch: { ignored: ["**/src-tauri/**"] } },
  build: { target: "es2022", outDir: "dist" },
});
