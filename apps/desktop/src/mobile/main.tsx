import "./lang";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { useGolem } from "../store";
import { MobileApp } from "./MobileApp";
import { native, startLink } from "./link";
import "../styles.css";
import "./mobile.css";

if (import.meta.env.DEV) {
  if (!window.golemPhone) await import("./dev").then((d) => d.fakeNative());
  Object.assign(window, { golem: useGolem });
}

// odkazy z odpovědí otevírá prohlížeč telefonu
document.addEventListener("click", (e) => {
  const a = (e.target as Element | null)?.closest?.("a[href]") as HTMLAnchorElement | null;
  if (!a || e.defaultPrevented) return;
  e.preventDefault();
  if (/^https?:$/.test(a.protocol) && a.origin !== location.origin) native().open(a.href);
});

startLink();
createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <MobileApp />
  </StrictMode>,
);
