import { useState } from "react";
import logo from "../assets/golem.webp";
import { ApprovalCard } from "../components/ApprovalCard";
import { Chat } from "../components/Chat";
import { Composer } from "../components/Composer";
import { Icon } from "../components/Icon";
import { Menu } from "../components/Menu";
import { PlanBar } from "../components/PlanBar";
import { useGolem } from "../store";
import { tr } from "../i18n";
import { RenameDialog } from "./RenameDialog";
import { go } from "./screen";
import { LinkBanner, Status } from "./Status";
import { folder, iconButton } from "./ui";

export function ChatScreen() {
  const { session, notice, newSession, archiveSession, project, draft } = useGolem();
  const items = useGolem((s) => s.items.length);
  const [rename, setRename] = useState(false);
  const title = session?.title?.trim() || tr("Nová relace");
  const place = session?.project ?? project;
  return (
    <div className="flex h-full flex-col">
      <header className="flex items-center gap-1 px-2 pt-2 pb-1">
        <button type="button" onClick={() => go("list")} aria-label={tr("Zpět na chaty")} className={iconButton}>
          <Icon name="back" size={22} />
        </button>
        <div className="min-w-0 flex-1 leading-tight">
          <h1 className="truncate font-medium">{title}</h1>
          <Status computer={place ? folder(place) : undefined} chat={session?.id} />
        </div>
        {session && (
          <Menu
            place="below-end"
            label={tr("Možnosti chatu {0}", title)}
            className={iconButton}
            items={[
              { id: "new", label: tr("Nová relace"), icon: <Icon name="plus" size={18} />, onSelect: () => newSession(session.project) },
              { id: "rename", label: tr("Přejmenovat"), icon: <Icon name="pencil" size={18} />, onSelect: () => setRename(true) },
              {
                id: "archive",
                label: tr("Archivovat"),
                icon: <Icon name="archive" size={18} />,
                onSelect: () => {
                  archiveSession(session.id, session.project);
                  go("list");
                },
              },
            ]}
          >
            <Icon name="more" size={20} />
          </Menu>
        )}
      </header>
      {session || items > 0 ? (
        <Chat key={session?.id ?? "new"} />
      ) : (
        <div className="flex min-h-0 flex-1 flex-col justify-center overflow-y-auto px-6">
          <img src={logo} alt="" className="head awake mb-4 h-[min(130px,18vh)] w-auto self-start" />
          <h2 className="font-display text-2xl font-semibold">{tr("Na čem budeme pracovat?")}</h2>
          <p className="mt-1.5 text-chalk-dim">{draft.mode === "auto" ? tr("Golem pracuje na počítači ve složce projektu sám a na nic se neptá. Jiný režim zvolíš u pole pro zprávu.") : tr("Golem pracuje na počítači ve složce projektu a před změnami se podle zvoleného režimu zeptá.")}</p>
        </div>
      )}
      <LinkBanner />
      {notice && (
        <p role="alert" className="mx-3 mb-2 rounded-xl bg-cinnabar/12 px-4 py-2 text-[14px] text-cinnabar">
          {notice}
        </p>
      )}
      <PlanBar />
      <ApprovalCard />
      <Composer />
      {rename && session && <RenameDialog id={session.id} project={session.project} title={title} onClose={() => setRename(false)} />}
    </div>
  );
}
