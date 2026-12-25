import { useEffect, useRef, useState } from "react";
import { panel, type Folder } from "../panels";
import { useGolem } from "../store";
import { Dialog } from "./Dialog";
import { Icon } from "./Icon";
import { tr } from "../i18n";

interface Choice {
  title: string;
  hint: string;
  /** Text tlačítka před názvem složky. */
  action: string;
  onChoose: (path: string) => void;
}

/** Výběr (nebo založení) složky; bez `choice` založí nový projekt, ve kterém bude agent pracovat. */
export function FolderPicker({ onClose, choice }: { onClose: () => void; choice?: Choice }) {
  const newSession = useGolem((s) => s.newSession);
  const [at, setAt] = useState<Folder | null>(null);
  const [path, setPath] = useState("");
  const [name, setName] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const list = useRef<HTMLUListElement>(null);

  const go = (p?: string) =>
    panel<Folder>({ op: "browse", path: p })
      .then((f) => {
        setAt(f);
        setPath(f.path);
        setError(null);
        list.current?.scrollTo(0, 0);
      })
      .catch((e: Error) => setError(e.message));
  useEffect(() => {
    if (choice) return void go();
    // začít vedle posledního projektu, tam další nejspíš bude taky
    const last = useGolem.getState().project;
    const parent = last?.replace(/[\\/][^\\/]+[\\/]?$/, "");
    void go(parent ? (/^[A-Za-z]:$/.test(parent) ? parent + "\\" : parent) : undefined);
  }, []); // eslint-disable-line react-hooks/exhaustive-deps

  const join = (dir: string) => `${at!.path.replace(/[\\/]$/, "")}\\${dir}`;
  const create = async () => {
    if (!at || !name?.trim()) return;
    try {
      const made = await panel<{ path: string }>({ op: "make_dir", path: at.path, name });
      setName(null);
      await go(made.path);
    } catch (e) {
      setError((e as Error).message);
    }
  };

  return (
    <Dialog title={choice?.title ?? tr("Nový projekt")} onClose={onClose}>
      <p className="px-5 pb-3 text-chalk-dim">{choice?.hint ?? tr("Vyber složku, ve které má Golem pracovat.")}</p>
      <form
        className="flex gap-2 px-5"
        onSubmit={(e) => {
          e.preventDefault();
          void go(path);
        }}
      >
        <button
          type="button"
          disabled={!at?.parent}
          onClick={() => go(at?.parent ?? undefined)}
          aria-label={tr("O složku výš")}
          title={tr("O složku výš")}
          className="rounded-lg border border-rock-600 px-2 text-chalk-dim hover:bg-rock-800 disabled:opacity-40"
        >
          <Icon name="up" />
        </button>
        <input
          value={path}
          onChange={(e) => setPath(e.target.value)}
          aria-label={tr("Cesta ke složce")}
          spellCheck={false}
          className="min-w-0 flex-1 rounded-lg border border-rock-600 bg-rock-900 px-3 py-1.5 font-mono text-[13px]"
        />
        {at && at.roots.length > 1 && (
          <select
            aria-label={tr("Disk")}
            value={at.roots.find((r) => at.path.toUpperCase().startsWith(r.toUpperCase())) ?? ""}
            onChange={(e) => go(e.target.value)}
            className="rounded-lg border border-rock-600 bg-rock-900 px-2 text-[13px]"
          >
            {at.roots.map((r) => (
              <option key={r}>{r}</option>
            ))}
          </select>
        )}
      </form>
      <ul ref={list} className="mx-5 mt-3 h-[300px] overflow-y-auto rounded-xl border border-rock-700 bg-rock-900 p-1">
        {at?.dirs.map((d) => (
          <li key={d}>
            <button type="button" onClick={() => go(join(d))} className="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left hover:bg-rock-800">
              <Icon name="folder" size={17} className="text-rock-400" />
              <span className="min-w-0 flex-1 truncate">{d}</span>
              <Icon name="chevron" size={14} className="text-rock-500" />
            </button>
          </li>
        ))}
        {at && at.dirs.length === 0 && <li className="px-3 py-2 text-rock-400">{tr("Žádné podsložky.")}</li>}
      </ul>
      {error && (
        <p role="alert" className="px-5 pt-3 text-cinnabar">
          {error}
        </p>
      )}
      <div className="flex flex-wrap items-center gap-2 px-5 py-4">
        {name === null ? (
          <button type="button" onClick={() => setName("")} disabled={!at} className="flex items-center gap-2 rounded-lg px-3 py-1.5 text-chalk-dim hover:bg-rock-800">
            <Icon name="folderPlus" /> {tr("Nová složka")}
          </button>
        ) : (
          <form
            className="flex min-w-0 flex-1 gap-2"
            onSubmit={(e) => {
              e.preventDefault();
              void create();
            }}
          >
            <input
              autoFocus
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder={tr("Název složky")}
              aria-label={tr("Název nové složky")}
              className="min-w-0 flex-1 rounded-lg border border-rock-600 bg-rock-900 px-3 py-1.5"
            />
            <button type="submit" disabled={!name.trim()} className="rounded-lg border border-rock-600 px-3 text-chalk hover:bg-rock-800 disabled:opacity-40">
              {tr("Vytvořit")}
            </button>
          </form>
        )}
        <button
          type="button"
          disabled={!at}
          onClick={() => {
            if (choice) choice.onChoose(at!.path);
            else newSession(at!.path);
            onClose();
          }}
          className="ml-auto max-w-full truncate rounded-lg bg-glow px-4 py-1.5 font-medium text-rock-950 hover:brightness-110 disabled:opacity-40"
        >
          {choice?.action ?? tr("Otevřít")} {at ? at.path.split(/[\\/]/).filter(Boolean).pop() : ""}
        </button>
      </div>
    </Dialog>
  );
}
