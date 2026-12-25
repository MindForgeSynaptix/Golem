import { useEffect } from "react";
import { ApprovalCard } from "../components/ApprovalCard";
import { Toasts } from "../components/Toasts";
import { useGolem } from "../store";
import { ChatScreen } from "./ChatScreen";
import { Chats } from "./Chats";
import { useLink } from "./link";
import { More } from "./More";
import { Pair } from "./Pair";
import { useScreen } from "./screen";
import { LinkBanner } from "./Status";

export function MobileApp() {
  const state = useLink((s) => s.state);
  const screen = useScreen((s) => s.screen);
  const connect = useGolem((s) => s.connect);
  useEffect(() => void connect(), [connect]);
  // první připojení: nový chat potřebuje projekt
  const first = useGolem((s) => (s.project ? null : (s.projects[0]?.path ?? null)));
  useEffect(() => {
    if (first) useGolem.getState().selectProject(first);
  }, [first]);

  if (!state) return null;
  if (state.phase === "off" || state.pairing) return <Pair />;
  return (
    <>
      {screen === "chat" ? (
        <ChatScreen />
      ) : (
        <div className="flex h-full flex-col">
          <div className="min-h-0 flex-1">{screen === "more" ? <More /> : <Chats />}</div>
          <LinkBanner />
          <ApprovalCard />
        </div>
      )}
      <Toasts />
    </>
  );
}
