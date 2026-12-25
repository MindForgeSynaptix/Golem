import { ChatSetup } from "./ChatSetup";
import { ModuleList } from "./ModuleStore";
import { TuneCard } from "./TuneCard";

const CARDS: Record<string, () => React.ReactNode> = {
  telegram: () => <ChatSetup app="telegram" />,
  discord: () => <ChatSetup app="discord" />,
  computer: () => <TuneCard />,
  modules: () => <ModuleList />,
};

/** Průvodce, kterého si v chatu vyžádal nástroj `golem_setup`. */
export function SetupCard({ topic }: { topic: unknown }) {
  const card = typeof topic === "string" ? CARDS[topic] : undefined;
  return card ? <div className="my-2 rounded-2xl border border-rock-700 bg-rock-850 px-5 py-4">{card()}</div> : null;
}
