import { create } from "zustand";
import { useGolem } from "../store";

export type Screen = "list" | "chat" | "more";
export const useScreen = create<{ screen: Screen }>(() => ({ screen: "list" }));
export const go = (screen: Screen) => useScreen.setState({ screen });

// otevření chatu odkudkoli (seznam, upozornění, žádost o povolení) ukáže chat
const { openSession } = useGolem.getState();
useGolem.setState({
  openSession: (id, project) => {
    openSession(id, project);
    go("chat");
  },
});

/** Zpět: nejdřív zavře nabídku nebo okno, pak se vrátí na seznam; false = odejít z aplikace. */
window.golemBack = () => {
  const dialogs = document.querySelectorAll("dialog[open]");
  if (dialogs.length) {
    dialogs[dialogs.length - 1].dispatchEvent(new Event("cancel", { cancelable: true }));
    return true;
  }
  if (document.querySelector("[role=menu]")) {
    document.body.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
    return true;
  }
  if (useScreen.getState().screen === "list") return false;
  go("list");
  return true;
};
