import { TelegramSetup } from "./TelegramSetup";
import { TuneCard } from "./TuneCard";

/** Průvodce, kterého si v chatu vyžádal nástroj `golem_setup`. */
export function SetupCard({ topic }: { topic: unknown }) {
  if (topic !== "telegram" && topic !== "computer") return null;
  return <div className="my-2 rounded-2xl border border-rock-700 bg-rock-850 px-5 py-4">{topic === "telegram" ? <TelegramSetup /> : <TuneCard />}</div>;
}
