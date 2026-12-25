import { useEffect, useMemo, useState, type FormEvent, type ReactNode } from "react";
import { panel, usePanel, type ChatApp, type ChatLink } from "../panels";
import { qr } from "../qr";
import { td, tr } from "../i18n";
import { telegram } from "../links";

const input = "rounded-lg border border-rock-600 bg-rock-900 px-3 py-1.5 placeholder:text-rock-500 focus-visible:outline-2 focus-visible:outline-glow";
const quiet = "rounded-lg border border-rock-600 px-3 py-1 text-[13.5px] hover:bg-rock-800 disabled:opacity-45";
const primary = "rounded-lg bg-glow px-3.5 py-1.5 font-medium text-rock-950 hover:brightness-110 disabled:opacity-45";

const DISCORD_APPS = "https://discord.com/developers/applications?new_application=true";
const BOTFATHER = telegram("BotFather", { text: "/newbot" });

function Qr({ url, label }: { url: string; label: string }) {
  const path = useMemo(
    () =>
      qr(url)
        .flatMap((row, y) => row.map((on, x) => (on ? `M${x + 2} ${y + 2}h1v1h-1z` : "")))
        .join(""),
    [url],
  );
  return (
    <figure className="w-[132px] shrink-0">
      <svg viewBox="0 0 37 37" role="img" aria-label={label} className="w-full rounded-lg bg-white" shapeRendering="crispEdges">
        <path d={path} fill="#000" />
      </svg>
      <figcaption className="mt-1 text-center text-[12px] text-rock-400">{label}</figcaption>
    </figure>
  );
}

function Copy({ text }: { text: string }) {
  const [done, setDone] = useState(false);
  return (
    <button
      type="button"
      title={tr("Kopírovat")}
      onClick={() =>
        navigator.clipboard.writeText(text).then(() => {
          setDone(true);
          setTimeout(() => setDone(false), 1500);
        })
      }
      className="rounded bg-rock-800 px-1.5 py-0.5 font-mono text-[13px] hover:bg-rock-700"
    >
      {done ? tr("Zkopírováno") : text}
    </button>
  );
}

function Step({ n, title, done, children }: { n: number; title: string; done?: boolean; children?: ReactNode }) {
  return (
    <li className="flex gap-3 py-3">
      <span aria-hidden className={`mt-0.5 flex h-6 w-6 shrink-0 items-center justify-center rounded-full text-[13px] tabular-nums ${done ? "bg-moss text-rock-950" : "bg-rock-700"}`}>
        {done ? "✓" : n}
      </span>
      <div className="min-w-0 flex-1">
        <p className={done ? "text-chalk-dim" : "font-medium"}>{title}</p>
        {children}
      </div>
    </li>
  );
}

/** Průvodce připojením Telegramu nebo Discordu; stejný je v Nastavení i v chatu. */
export function ChatSetup({ app, onChange }: { app: ChatApp; onChange?: () => void }) {
  const [wait, setWait] = useState(false);
  const { data, error, setData } = usePanel<ChatLink>({ op: "link", app }, wait ? 2000 : 0);
  const [token, setToken] = useState("");
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const [sure, setSure] = useState(false);
  // návrh, který bude skoro jistě volný
  const [name] = useState(() => `golem_${Math.random().toString(36).slice(2, 8)}_bot`);
  useEffect(() => setWait(!!data?.token), [data?.token]);
  // připojení a odpojení mění i volby pod průvodcem
  const state = data && `${data.enabled} ${data.project} ${data.users.length}`;
  useEffect(() => {
    if (state) onChange?.();
  }, [state]); // eslint-disable-line react-hooks/exhaustive-deps
  const act = (request: { op: string; [k: string]: unknown }) => {
    setBusy(true);
    setFailed(null);
    return panel<ChatLink>({ ...request, app })
      .then(setData)
      .catch((e: Error) => setFailed(e.message))
      .finally(() => {
        setBusy(false);
        setToken("");
        setSure(false);
      });
  };
  if (!data) return error ? <p className="text-cinnabar">{error}</p> : null;
  const field = app === "discord" ? tr("Token bota z Discordu") : tr("Zpráva nebo token od BotFathera");
  const problem = failed ?? (data.error && td(data.error));
  const pairing = data.token && data.code !== null;
  const discord = app === "discord";
  const link = discord ? { href: `https://discord.com/users/${data.bot_id}`, target: "_blank", rel: "noreferrer" } : telegram(data.bot ?? "", data.code ? { start: data.code } : {});
  const invite = `https://discord.com/oauth2/authorize?client_id=${data.app_id}&scope=bot&permissions=0`;

  const disconnect = data.token && (
    <button type="button" disabled={busy} onBlur={() => setSure(false)} onClick={() => (sure ? void act({ op: "link_disconnect" }) : setSure(true))} className={`${quiet} ${sure ? "text-cinnabar" : ""}`}>
      {sure ? tr("Opravdu odpojit?") : tr("Odpojit")}
    </button>
  );
  // kdo stiskl Start bez kódu, toho pustí až potvrzení tady
  const asking = pairing && data.asking.length > 0 && (
    <ul aria-live="polite" className="mt-3 space-y-2">
      {data.asking.map((u) => (
        <li key={u.id} className="flex flex-wrap items-center gap-2 rounded-xl border border-brass/60 bg-rock-850 px-4 py-3">
          <span className="min-w-[200px] flex-1">{tr("{0} se chce propojit s Golemem. Jsi to ty?", u.name || tr("Uživatel {0}", u.id))}</span>
          <button type="button" disabled={busy} onClick={() => void act({ op: "link_answer", id: u.id, yes: true })} className={primary}>
            {tr("Ano, propojit")}
          </button>
          <button type="button" disabled={busy} onClick={() => void act({ op: "link_answer", id: u.id, yes: false })} className={quiet}>
            {tr("Ne")}
          </button>
        </li>
      ))}
    </ul>
  );
  const alert = problem && (
    <p role="alert" className="mt-2 max-w-[60ch] text-cinnabar">
      {problem}
    </p>
  );

  if (data.token && data.users.length > 0 && !pairing)
    return (
      <div>
        <p>
          <span className={data.running && !data.error ? "text-moss" : "text-brass"}>{data.running && !data.error ? tr("Propojeno.") : tr("Bot teď neběží.")}</span>{" "}
          {data.bot && (
            <a {...link} className="text-glow hover:underline">
              {discord ? data.bot : `@${data.bot}`}
            </a>
          )}
        </p>
        {alert}
        <ul className="mt-2 divide-y divide-rock-700 border-y border-rock-700">
          {data.users.map((u) => (
            <li key={u.id} className="flex items-center gap-3 py-2">
              <span className="min-w-0 flex-1 truncate">{u.name || tr("Uživatel {0}", u.id)}</span>
              <button type="button" disabled={busy} onClick={() => void act({ op: "link_unpair", id: u.id })} className="rounded-lg px-2 py-1 text-[13.5px] text-chalk-dim hover:bg-rock-800">
                {tr("Odebrat přístup")}
              </button>
            </li>
          ))}
        </ul>
        <div className="mt-3 flex flex-wrap gap-2">
          <button type="button" disabled={busy} onClick={() => void act({ op: "link_pair" })} className={quiet}>
            {discord ? tr("Přidat dalšího člověka") : tr("Přidat další telefon")}
          </button>
          {disconnect}
        </div>
      </div>
    );

  return (
    <div>
      <ol className="divide-y divide-rock-700">
        <Step n={1} done={data.token} title={discord ? tr("Založ bota na Discordu") : tr("Založ bota u BotFathera")}>
          {!data.token && discord && (
            <div className="mt-2 max-w-[60ch] text-chalk-dim">
              <p>{tr("Bota si založíš na stránce Discordu pro vývojáře. Programovat nic nemusíš, trvá to pár minut a nic to nestojí.")}</p>
              <a href={DISCORD_APPS} target="_blank" rel="noreferrer" className={`${primary} my-3 inline-block`}>
                {tr("Otevřít stránku Discordu")}
              </a>
              <ul className="list-disc space-y-1 pl-5">
                <li>
                  {tr("Stiskni New Application a napiš jméno, třeba")} <Copy text="Golem" />
                </li>
                <li>{tr("Vlevo otevři stránku Bot")}</li>
                <li>{tr("Stiskni Reset Token a zobrazený token zkopíruj, Discord ho ukáže jen jednou")}</li>
              </ul>
            </div>
          )}
          {!data.token && !discord && (
            <div className="mt-2 flex flex-wrap gap-5">
              <div className="min-w-[240px] flex-1 text-chalk-dim">
                <p>{tr("BotFather je oficiální robot Telegramu, který zakládá ostatní boty. Trvá to minutu a nic to nestojí.")}</p>
                <a {...BOTFATHER} className={`${primary} my-3 inline-block`}>
                  {tr("Otevřít BotFathera")}
                </a>
                <ul className="list-disc space-y-1 pl-5">
                  <li>
                    {tr("Pošli mu")} <Copy text="/newbot" />
                  </li>
                  <li>
                    {tr("Na první otázku napiš jméno, třeba")} <Copy text="Golem" />
                  </li>
                  <li>
                    {tr("Na druhou napiš uživatelské jméno, třeba")} <Copy text={name} />. {tr("Musí končit na „bot“.")}
                  </li>
                </ul>
              </div>
              <Qr url={BOTFATHER.href} label={tr("Otevřít v telefonu")} />
            </div>
          )}
        </Step>
        <Step n={2} done={data.token} title={discord ? tr("Vlož token") : tr("Vlož jeho odpověď")}>
          {!data.token && (
            <form
              onSubmit={(e: FormEvent) => {
                e.preventDefault();
                void act({ op: "link_connect", token });
              }}
              className="mt-2"
            >
              {!discord && <p className="text-chalk-dim">{tr("Zkopíruj celou zprávu, ve které je token, Golem si ho v ní najde.")}</p>}
              <div className="mt-2 flex flex-wrap gap-2">
                <input
                  type="password"
                  autoComplete="off"
                  spellCheck={false}
                  value={token}
                  onChange={(e) => setToken(e.target.value)}
                  placeholder={field}
                  aria-label={field}
                  className={`${input} w-[320px] max-w-full`}
                />
                <button type="submit" disabled={busy || token.trim().length < 30} className={primary}>
                  {busy ? tr("Ověřuje se…") : tr("Připojit")}
                </button>
              </div>
              <p className="mt-2 max-w-[60ch] text-[13px] text-rock-400">{tr("Token je jako heslo k botovi. Uloží se do Správce přihlašovacích údajů Windows, do chatu ho nepiš.")}</p>
            </form>
          )}
        </Step>
        {discord && (
          <Step n={3} title={tr("Přidej bota na svůj server")}>
            {pairing && (
              <div className="mt-2 max-w-[60ch] text-chalk-dim">
                <p>{tr("Discord dovolí psát jen botovi, se kterým máš společný server. Bot na něm nic nečte, odpovídá jen v soukromých zprávách.")}</p>
                <a href={invite} target="_blank" rel="noreferrer" className={`${primary} my-3 inline-block`}>
                  {tr("Přidat bota na server")}
                </a>
                <p className="text-[13px] text-rock-400">{tr("Nemáš vlastní server? V Discordu stiskni vlevo plus a založ si ho, stačí prázdný.")}</p>
              </div>
            )}
          </Step>
        )}
        <Step n={discord ? 4 : 3} title={discord ? tr("Pošli mu kód") : tr("Propoj svůj telefon")}>
          {pairing && discord && (
            <div className="mt-2 flex flex-wrap gap-5">
              <div className="min-w-[240px] flex-1 text-chalk-dim">
                <p>
                  {tr("Otevři bota, stiskni Zpráva a pošli mu kód")} <Copy text={data.code!} />
                </p>
                <p className="mt-1">{tr("Golem tě podle něj pozná, nikoho jiného nepustí.")}</p>
                <a {...link} className={`${primary} my-3 inline-block`}>
                  {tr("Otevřít chat s botem")}
                </a>
                <p aria-live="polite" className="text-[13px] text-rock-400">
                  {tr("Golem čeká, až se ozveš…")}
                </p>
              </div>
              <Qr url={link.href} label={tr("Otevřít v telefonu")} />
            </div>
          )}
          {pairing && !discord && data.bot && (
            <div className="mt-2 flex flex-wrap gap-5">
              <div className="min-w-[240px] flex-1 text-chalk-dim">
                <p>{tr("Otevři svého bota a klepni na Start. Když se tu pak Golem zeptá, jestli jsi to ty, potvrď to.")}</p>
                <a {...link} className={`${primary} my-3 inline-block`}>
                  {tr("Otevřít @{0}", data.bot)}
                </a>
                <p>
                  {tr("Místo Startu mu můžeš poslat kód")} <Copy text={data.code!} />
                </p>
                <p aria-live="polite" className="mt-3 text-[13px] text-rock-400">
                  {tr("Golem čeká, až se ozveš…")}
                </p>
              </div>
              <Qr url={link.href} label={tr("Otevřít v telefonu")} />
            </div>
          )}
          {asking}
          {data.token && !pairing && (
            <button type="button" disabled={busy} onClick={() => void act({ op: "link_pair" })} className={`${primary} mt-2`}>
              {tr("Ukázat nový kód")}
            </button>
          )}
        </Step>
      </ol>
      {alert}
      {disconnect && <div className="mt-2">{disconnect}</div>}
    </div>
  );
}
