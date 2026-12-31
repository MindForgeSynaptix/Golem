import { useEffect, useRef, useState } from "react";
import { modelState, useGolem, type LocalModel } from "../store";
import { phone } from "../connection";
import { imageFiles } from "../images";
import { ChatImages } from "./ChatImages";
import { kilo } from "./Dock";
import { Icon, type IconName } from "./Icon";
import { Menu } from "./Menu";
import { VoiceButtons, VoiceStrip } from "./Voice";
import { LOCALE, td, tr } from "../i18n";

/** První odpověď čeká, než si model přečte zadání; ať je vidět, že se něco děje. */
function Reading() {
  const reading = useGolem((s) => s.reading);
  if (!reading) return null;
  const pct = Math.min(100, Math.round((100 * reading.done) / reading.total));
  return (
    <div className="unfold border-b border-rock-700 px-4 py-2 text-[13.5px] text-chalk-dim" title={tr("Model si před odpovědí čte pokyny, nástroje a rozhovor. U nového chatu se to dělá jen jednou pro každý model a osobnost.")}>
      <div className="flex justify-between">
        <span role="status">{tr("Golem si čte zadání…")}</span>
        <span className="tabular-nums">{pct} %</span>
      </div>
      <div className="mt-1.5 h-1 overflow-hidden rounded-full bg-rock-700">
        <div className="h-full rounded-full bg-glow transition-[width] duration-500" style={{ width: `${pct}%` }} />
      </div>
    </div>
  );
}

export const MODES: { id: string; label: string; hint: string; icon: IconName }[] = [
  { id: "ask", label: tr("Ptát se"), hint: tr("Před změnami a příkazy si vyžádá souhlas"), icon: "shield" },
  { id: "accept-edits", label: tr("Úpravy bez ptaní"), hint: tr("Soubory mění sám, na příkazy se ptá"), icon: "pencil" },
  { id: "plan", label: tr("Jen plán"), hint: tr("Nic nemění, navrhne postup ke schválení"), icon: "list" },
  { id: "auto", label: tr("Automaticky"), hint: tr("Neptá se na nic, ani na mazání a příkazy mimo projekt"), icon: "play" },
];

/** Prstenec s obsazeným kontextem; klik otevře panel Kontext. */
function ContextRing() {
  const { session, stats, toggleDock } = useGolem();
  const size = session?.ctx_size ?? 0;
  const used = stats.prompt || session?.context_tokens || 0;
  if (!size || !used) return null;
  const pct = Math.min(1, used / size);
  const c = 2 * Math.PI * 7;
  return (
    <button
      type="button"
      onClick={() => toggleDock("context")}
      title={tr("Kontext: {0} z {1} tokenů", kilo(used), kilo(size))}
      aria-label={tr("Kontext obsazený z {0} procent", Math.round(pct * 100))}
      className="flex shrink-0 items-center gap-1.5 rounded-lg px-1.5 py-1 text-[13px] whitespace-nowrap text-rock-400 tabular-nums hover:bg-rock-800 hover:text-chalk"
    >
      <svg viewBox="0 0 18 18" width="17" height="17" aria-hidden="true" className="-rotate-90">
        <circle cx="9" cy="9" r="7" fill="none" strokeWidth="2.4" className="stroke-rock-600" />
        <circle cx="9" cy="9" r="7" fill="none" strokeWidth="2.4" strokeLinecap="round" strokeDasharray={`${pct * c} ${c}`} className={pct > 0.75 ? "stroke-brass" : "stroke-glow"} />
      </svg>
      <span className="hidden @[420px]:inline">{Math.round(pct * 100)} %</span>
    </button>
  );
}

const chip = "flex w-full min-w-0 items-center gap-1.5 rounded-lg px-2 py-1 text-[13px] text-chalk-dim hover:bg-rock-800 hover:text-chalk disabled:hover:bg-transparent aria-expanded:bg-rock-800 aria-expanded:text-chalk";

const arrow = <Icon name="down" size={13} className="hidden shrink-0 text-rock-500 @[420px]:block" />;

/** Kdo v tomhle chatu odpovídá: lokální model, nebo některý z připojených cloudových. */
function ModelPicker({ disabled }: { disabled: boolean }) {
  const { session, draft, models, loadModels, setModel, setView, switching, chooseLocal, running } = useGolem();
  const current = session ? session.model : draft.model;
  const cloud = models.cloud.find((m) => m.id === current);
  const local = models.local ? td(models.local) : tr("Lokální model");
  const price = (m: (typeof models.cloud)[number]) => (m.input_usd === null ? m.provider : tr("{0}, {1} / {2} USD za milion tokenů", m.provider, m.input_usd.toLocaleString(LOCALE), (m.output_usd ?? 0).toLocaleString(LOCALE)));
  const localHint = (m: LocalModel) => {
    if (m.running) return phone ? tr("Běží na počítači") : tr("Běží na tomhle počítači");
    if (running) return tr("Přepneš, až Golem skončí");
    if (models.ram_gb && m.ram_gb > models.ram_gb + 1) return tr("Potřebuje {0} GB paměti RAM, počítač má {1} GB", m.ram_gb, Math.round(models.ram_gb));
    return tr("Přepne model pro všechny chaty, načtení chvíli trvá");
  };
  const settings = (tab: "models" | "cloud") => {
    useGolem.setState({ settingsTab: tab });
    setView("settings");
  };
  const shown = switching ? tr("Načítá se {0}", td(switching.name)) : (cloud?.name ?? current?.split("/").pop() ?? local);
  return (
    <Menu
      place="above"
      disabled={disabled || switching !== null}
      title={tr("Model")}
      label={tr("Model: {0}", cloud?.name ?? current ?? local)}
      className={chip}
      panelClass="max-h-[60vh] max-w-[340px] overflow-y-auto"
      onOpenChange={(open) => open && loadModels()}
      items={[
        ...(models.installed.some((m) => m.running) ? [] : [{ id: "local", label: local, hint: phone ? tr("Běží na počítači") : tr("Běží na tomhle počítači"), icon: <Icon name="chip" size={17} />, selected: !current, onSelect: () => setModel(null) }]),
        ...models.installed.map((m) => ({ id: m.id, label: td(m.name), hint: localHint(m), icon: <Icon name="chip" size={17} />, selected: !current && m.running, onSelect: () => chooseLocal(m.id) })),
        ...models.cloud.map((m) => ({ id: m.id, label: m.name, hint: price(m), icon: <Icon name="cloud" size={17} />, selected: m.id === current, onSelect: () => setModel(m.id) })),
        // modely a účty se spravují jen na počítači
        ...(phone
          ? []
          : [
              { id: "+local", label: tr("Stáhnout další model"), icon: <Icon name="plus" size={17} />, onSelect: () => settings("models") },
              { id: "+cloud", label: models.cloud.length ? tr("Spravovat účty") : tr("Připojit Claude nebo OpenAI"), icon: <Icon name="plus" size={17} />, onSelect: () => settings("cloud") },
            ]),
      ]}
    >
      <Icon name={current ? "cloud" : "chip"} size={16} className={`shrink-0 ${current ? "text-brass" : ""}`} />
      <span className="hidden truncate @[560px]:block">{shown}</span>
      {arrow}
    </Menu>
  );
}

/** Lokální model není stažený a jiný není vybraný. */
function MissingModel() {
  const missing = useGolem((s) => modelState(s.monitor) === "missing" && !(s.session ? s.session.model : s.draft.model));
  if (!missing) return null;
  const open = (settingsTab: "models" | "cloud") => () => {
    useGolem.setState({ settingsTab });
    useGolem.getState().setView("settings");
  };
  const button = "rounded-lg border border-rock-600 px-3 py-1 hover:bg-rock-700";
  return (
    <div className="mb-2 flex flex-wrap items-center gap-2 rounded-2xl border border-brass/50 bg-rock-850 px-4 py-2.5">
      <p className="min-w-[200px] flex-1">{tr("Lokální model ještě není stažený.")}</p>
      {phone ? (
        <p className="text-chalk-dim">{tr("Stáhneš ho v počítači v Nastavení.")}</p>
      ) : (
        <>
          <button type="button" onClick={open("models")} className={button}>
            {tr("Stáhnout model")}
          </button>
          <button type="button" onClick={open("cloud")} className={button}>
            {tr("Připojit Claude nebo OpenAI")}
          </button>
        </>
      )}
    </div>
  );
}

export function Composer() {
  const { session, running, starting, send, cancel, draft, setMode, project, projects, newSession, personas, persona, selectPersona, link, insert, setInsert, queue, unqueue, approvals, attached, attach, detach } = useGolem();
  const [text, setText] = useState("");
  const [dropping, setDropping] = useState(false);
  const ref = useRef<HTMLTextAreaElement>(null);
  const picker = useRef<HTMLInputElement>(null);
  const busy = session !== null && (running === session.id || starting === session.id);
  const otherBusy = running !== null && !busy;
  const mode = MODES.find((m) => m.id === (session?.mode ?? draft.mode)) ?? MODES[0];
  const waiting = queue.map((q, i) => ({ ...q, i })).filter((q) => q.session_id === session?.id);
  const ready = link === "open" && (session !== null || project !== null);

  useEffect(() => {
    // v telefonu by se s každým chatem vysunula klávesnice
    if (!approvals.length && !phone) ref.current?.focus();
  }, [session?.id]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    // ze stavu, ne z vykreslení: při dvojím spuštění efektu by se text vložil dvakrát
    const insert = useGolem.getState().insert;
    if (insert === null) return;
    setText((t) => (t.trim() ? `${t.trimEnd()} ${insert}` : insert));
    setInsert(null);
    requestAnimationFrame(() => {
      const el = ref.current;
      el?.focus();
      el?.setSelectionRange(el.value.length, el.value.length);
    });
  }, [insert, setInsert]);

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = Math.min(el.scrollHeight, 260) + "px";
    el.style.overflowY = el.scrollHeight > 260 ? "auto" : "hidden";
  }, [text]);

  // obrázek jde pustit kamkoli do okna
  useEffect(() => {
    const files = (e: DragEvent) => e.dataTransfer?.types.includes("Files");
    const over = (e: DragEvent) => {
      if (!files(e)) return;
      e.preventDefault();
      setDropping(true);
    };
    const leave = (e: DragEvent) => e.relatedTarget === null && setDropping(false);
    const drop = (e: DragEvent) => {
      if (!files(e)) return;
      e.preventDefault();
      setDropping(false);
      attach(imageFiles(e.dataTransfer));
    };
    window.addEventListener("dragover", over);
    window.addEventListener("dragleave", leave);
    window.addEventListener("drop", drop);
    return () => {
      window.removeEventListener("dragover", over);
      window.removeEventListener("dragleave", leave);
      window.removeEventListener("drop", drop);
    };
  }, [attach]);

  const sendable = ready && (text.trim() !== "" || attached.length > 0);
  const submit = () => {
    if (!sendable) return;
    useGolem.setState({ attached: [] });
    send(text.trim(), false, attached);
    setText("");
  };

  return (
    <div className="px-3 pb-3 min-[760px]:px-6 min-[760px]:pb-4">
      <div className="mx-auto max-w-[860px]">
        {waiting.map((q) => (
          <div key={q.i} className="unfold mb-1.5 flex items-center gap-2 rounded-lg bg-rock-800 px-3 py-1.5 text-[13.5px]">
            <span className="shrink-0 text-rock-400">{tr("Pošle se potom:")}</span>
            <span className="min-w-0 flex-1 truncate">{q.text || tr("Obrázek")}</span>
            <button type="button" onClick={() => unqueue(q.i)} aria-label={tr("Zrušit čekající zprávu")} className="rounded p-0.5 text-rock-400 hover:text-chalk">
              <Icon name="close" size={15} />
            </button>
          </div>
        ))}
        <MissingModel />
        <div className={`composer ${busy ? "working" : ""} ${dropping ? "dropping" : ""}`}>
          {!phone && <VoiceStrip />}
          {busy && <Reading />}
          {dropping && <p className="px-4 pt-3.5 text-[15px] text-glow">{tr("Pusť obrázek a Golem se na něj podívá")}</p>}
          {attached.length > 0 && (
            <div className="px-4 pt-3.5">
              <ChatImages images={attached} size={64} onRemove={detach} />
            </div>
          )}
          <textarea
            ref={ref}
            rows={1}
            value={text}
            disabled={!ready}
            onChange={(e) => setText(e.target.value)}
            onPaste={(e) => {
              const files = imageFiles(e.clipboardData);
              if (!files.length) return;
              e.preventDefault();
              attach(files);
            }}
            onKeyDown={(e) => {
              if (e.nativeEvent.isComposing) return;
              // v telefonu Enter píše nový řádek, posílá se tlačítkem
              if (e.key === "Enter" && !e.shiftKey && !phone) {
                e.preventDefault();
                submit();
              } else if (e.key === "Escape" && busy) {
                cancel();
              } else if (e.key === "Tab" && e.shiftKey && !busy) {
                e.preventDefault();
                setMode(MODES[(MODES.indexOf(mode) + 1) % MODES.length].id);
              }
            }}
            placeholder={busy ? tr("Další zpráva se pošle, až Golem skončí") : session ? tr("Napiš, co dál") : project ? tr("Co má Golem udělat?") : tr("Nejdřív vyber projekt")}
            title={tr("Enter odešle, Shift+Enter nový řádek, Shift+Tab přepne režim, Esc zastaví práci")}
            aria-label={tr("Zpráva pro Golema")}
            className="block w-full resize-none bg-transparent px-4 pt-3.5 pb-1.5 text-[15px] placeholder:text-rock-500"
          />
          {/* šířku hlídá samo políčko, ne okno: vedle něj může být postranní panel i doky */}
          <div className="@container relative z-20">
          <div className="flex items-center gap-0.5 px-2 pb-2">
            <div className="flex min-w-0 flex-1 items-center gap-0.5 *:min-w-0 *:first:shrink-0">
            <Menu
              place="above"
              disabled={busy || link !== "open"}
              title={tr("Režim oprávnění (Shift+Tab)")}
              label={tr("Režim oprávnění: {0}", mode.label)}
              className={chip}
              items={MODES.map((m) => ({ id: m.id, label: m.label, hint: m.hint, icon: <Icon name={m.icon} size={17} />, selected: m.id === mode.id, onSelect: () => setMode(m.id) }))}
            >
              <Icon name={mode.icon} size={16} className={`shrink-0 ${mode.id === "auto" ? "text-brass" : ""}`} />
              <span className="hidden whitespace-nowrap @[520px]:block">{mode.label}</span>
              {arrow}
            </Menu>
            <ModelPicker disabled={busy || link !== "open"} />
            {!session && projects.length > 0 && (
              <Menu
                place="above"
                title={project ?? undefined}
                label={tr("Projekt nového chatu")}
                className={chip}
                panelClass="max-h-[50vh] overflow-y-auto"
                items={projects.map((p) => ({ id: p.path, label: p.name, icon: <Icon name="folder" size={17} />, selected: p.path === project, onSelect: () => newSession(p.path) }))}
              >
                <Icon name="folder" size={16} className="shrink-0" />
                <span className="hidden truncate @[560px]:block">{project?.split(/[\\/]/).filter(Boolean).pop() ?? tr("Vyber projekt")}</span>
                {arrow}
              </Menu>
            )}
            {personas.length > 1 && (
              <span>
                <Menu
                  place="above"
                  disabled={busy || link !== "open"}
                  label={session ? tr("Osobnost chatu") : tr("Osobnost nového chatu")}
                  className={chip}
                  panelClass="max-w-[320px] max-h-[50vh] overflow-y-auto *:whitespace-normal"
                  items={[
                    ...(session ? [] : [{ id: "", label: tr("Výchozí osobnost"), hint: tr("Podle Nastavení"), selected: !persona, onSelect: () => selectPersona(null) }]),
                    ...personas.map((p) => ({ id: p.id, label: td(p.name), hint: td(p.description), selected: p.id === (session ? session.persona?.id : persona), onSelect: () => selectPersona(p.id) })),
                  ]}
                >
                  <Icon name="persona" size={16} className="shrink-0 @[760px]:hidden" />
                  <span className="hidden truncate @[760px]:block">{td(session ? (session.persona?.name ?? "") : (personas.find((p) => p.id === persona)?.name ?? "")) || tr("Výchozí osobnost")}</span>
                  {arrow}
                </Menu>
              </span>
            )}
            </div>
            <input
              ref={picker}
              type="file"
              accept="image/*"
              multiple
              hidden
              onChange={(e) => {
                attach([...(e.target.files ?? [])]);
                e.target.value = "";
              }}
            />
            {otherBusy && <span className="hidden min-w-0 truncate px-1 text-[13px] text-rock-400 @[760px]:inline">{tr("Pracuje jinde, zpráva počká")}</span>}
            {!phone && <ContextRing />}
            <button
              type="button"
              onClick={() => picker.current?.click()}
              disabled={!ready}
              title={tr("Přiložit obrázek (jde i vložit nebo přetáhnout)")}
              aria-label={tr("Přiložit obrázek")}
              className="shrink-0 rounded-lg p-1.5 text-chalk-dim hover:bg-rock-800 hover:text-chalk disabled:text-rock-600"
            >
              <Icon name="clip" size={19} />
            </button>
            {!phone && <VoiceButtons disabled={!ready} />}
            {busy && !sendable ? (
              <button type="button" onClick={cancel} aria-label={tr("Zastavit práci")} title={tr("Zastavit (Esc)")} className="ml-1 shrink-0 rounded-[10px] bg-rock-600 p-1.5 text-chalk hover:bg-rock-500">
                <Icon name="stop" size={20} />
              </button>
            ) : (
              <button
                type="button"
                onClick={submit}
                disabled={!sendable}
                aria-label={tr("Odeslat")}
                title={tr("Odeslat (Enter)")}
                className="ml-1 shrink-0 rounded-[10px] bg-glow p-1.5 text-rock-950 transition-colors hover:brightness-110 disabled:bg-rock-700 disabled:text-rock-500"
              >
                <Icon name="send" size={20} />
              </button>
            )}
          </div>
          </div>
        </div>
      </div>
    </div>
  );
}
