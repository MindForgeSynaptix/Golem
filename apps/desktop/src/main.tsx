import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { openLinksOutside } from "./links";
import { useGolem } from "./store";
import { levels, useVoice } from "./voice";
import "./styles.css";

openLinksOutside();

// vývoj: store v konzoli (window.golem.getState())
if (import.meta.env.DEV) Object.assign(window, { golem: useGolem, golemVoice: useVoice, golemLevels: levels });

// ?demo=N – syntetická relace pro výkonový test (bez démona)
const demo = Number(new URLSearchParams(location.search).get("demo"));
if (demo > 0) {
  import("./demo").then(({ demoItems, measureScroll }) => {
    useGolem.setState({
      link: "open",
      project: "C:/demo",
      session: { id: "demo", project: "C:/demo", persona: null, title: `Výkonový test – ${demo} zpráv`, parent_id: null, mode: "ask", running: false, context_tokens: 0, ctx_size: 65536, model: null, messages: [] },
      items: demoItems(demo),
    });
    (window as unknown as { golemPerf: () => unknown }).golemPerf = () => {
      const el = document.querySelector("main .overflow-y-auto") as HTMLElement;
      return measureScroll(el);
    };
  });
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
