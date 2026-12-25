import { useEffect, useState } from "react";
import { panel, usePanel, type PhoneState } from "../panels";
import { LOCALE, td, tr } from "../i18n";
import { Qr } from "./Qr";
import { Switch } from "./Settings";

const quiet = "rounded-lg border border-rock-600 px-3 py-1 text-[13.5px] hover:bg-rock-800 disabled:opacity-45";
const primary = "rounded-lg bg-glow px-3.5 py-1.5 font-medium text-rock-950 hover:brightness-110 disabled:opacity-45";

const GUIDE = "https://github.com/MindForgeSynaptix/Golem-Android";
const TAILSCALE = "https://tailscale.com/download";

function seen(d: PhoneState["devices"][number]) {
  if (d.online) return tr("připojený");
  return d.last_seen ? tr("naposledy {0}", new Date(d.last_seen).toLocaleString(LOCALE, { day: "numeric", month: "numeric", hour: "2-digit", minute: "2-digit" })) : tr("ještě se nepřipojil");
}

function CopyCode({ text }: { text: string }) {
  const [done, setDone] = useState(false);
  return (
    <button
      type="button"
      onClick={() =>
        navigator.clipboard.writeText(text).then(() => {
          setDone(true);
          setTimeout(() => setDone(false), 1500);
        })
      }
      className={quiet}
    >
      {done ? tr("Zkopírováno") : tr("Zkopírovat kód jako text")}
    </button>
  );
}

/** Zapnutí, spárování a odvolání aplikace v telefonu (docs/11 kap. 3a). */
export function PhoneApp() {
  const [fast, setFast] = useState(false);
  const { data, error, setData } = usePanel<PhoneState>({ op: "phone" }, fast ? 1500 : 5000);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const [sure, setSure] = useState<string | null>(null);
  useEffect(() => setFast(!!data?.qr), [data?.qr]);
  const act = (request: { op: string; [k: string]: unknown }) => {
    setBusy(true);
    setFailed(null);
    void panel<PhoneState>(request)
      .then(setData)
      .catch((e: Error) => setFailed(e.message))
      .finally(() => {
        setBusy(false);
        setSure(null);
      });
  };
  const problem = failed ?? error ?? (data?.error && td(data.error));
  const left = data?.qr ? Math.max(1, Math.ceil(data.qr.left_s / 60)) : 0;
  return (
    <>
      <p className="max-w-[64ch] text-chalk-dim">
        {tr("V aplikaci pro Android vidíš, co Golem dělá a píše, a ovládáš ho na dálku: píšeš mu, zastavíš ho, povolíš příkaz nebo přepneš model. Funguje, když je počítač zapnutý a Golem běží.")}
      </p>
      {problem && (
        <p role="alert" className="mt-3 max-w-[64ch] text-cinnabar">
          {problem}
        </p>
      )}
      {data && (
        <>
          <div className="mt-4 flex items-center gap-5 border-y border-rock-700 py-3">
            <div className="min-w-0 flex-1">
              <p>{tr("Povolit připojení telefonu")}</p>
              <p className="max-w-[60ch] text-[13px] text-rock-400">
                {tr("Golem začne čekat na spárované telefony v domácí síti a v soukromé VPN. Spojení je šifrované a z internetu se nikdo nepřipojí.")}
              </p>
            </div>
            <Switch on={data.enabled} disabled={busy} label={tr("Povolit připojení telefonu")} onChange={(enabled) => act({ op: "phone_enable", enabled })} />
          </div>

          {data.enabled && data.qr && (
            <section className="mt-5 flex flex-wrap gap-6 rounded-2xl border border-rock-700 bg-rock-850 p-5">
              <Qr url={data.qr.text} label={tr("Kód pro aplikaci Golem")} width={236} />
              <div className="min-w-[250px] flex-1">
                <h2 className="font-display text-lg font-semibold">{tr("Spáruj telefon")}</h2>
                <ol className="mt-2 list-decimal space-y-1 pl-5 text-chalk-dim">
                  <li>
                    {tr("Nainstaluj do telefonu aplikaci Golem.")}{" "}
                    <a href={GUIDE} target="_blank" rel="noreferrer" className="text-glow hover:underline">
                      {tr("Jak na to")}
                    </a>
                  </li>
                  <li>{tr("Připoj telefon na stejnou Wi-Fi, jakou používá počítač.")}</li>
                  <li>{tr("V aplikaci klepni na Naskenovat kód a namiř telefon sem.")}</li>
                </ol>
                <p aria-live="polite" className="mt-3 text-[13px] text-rock-400">
                  {tr("Kód platí ještě {0} min a jen pro jeden telefon. Nikomu ho neposílej, kdo ho má, může Golema ovládat.", left)}
                </p>
                <div className="mt-3 flex flex-wrap gap-2">
                  <CopyCode text={data.qr.text} />
                  <button type="button" disabled={busy} onClick={() => act({ op: "phone_pair", on: false })} className={quiet}>
                    {tr("Zrušit párování")}
                  </button>
                </div>
              </div>
            </section>
          )}

          {(data.devices.length > 0 || data.enabled) && (
            <section className="mt-6">
              <h2 className="font-display text-lg font-semibold">{tr("Spárované telefony")}</h2>
              {data.devices.length === 0 && <p className="mt-1 text-chalk-dim">{tr("Zatím žádný.")}</p>}
              <ul className="mt-1 divide-y divide-rock-700">
                {data.devices.map((d) => (
                  <li key={d.id} className="flex flex-wrap items-center gap-3 py-2.5">
                    <span className={`h-2 w-2 shrink-0 rounded-full ${d.online ? "bg-moss" : "bg-rock-600"}`} />
                    <span className="min-w-0 flex-1 truncate">
                      {d.name}
                      <span className="ml-2 text-[13px] text-rock-400">{seen(d)}</span>
                    </span>
                    <button
                      type="button"
                      disabled={busy}
                      onBlur={() => setSure(null)}
                      onClick={() => (sure === d.id ? act({ op: "phone_revoke", id: d.id }) : setSure(d.id))}
                      className={`${quiet} ${sure === d.id ? "text-cinnabar" : ""}`}
                    >
                      {sure === d.id ? tr("Opravdu odebrat?") : tr("Odebrat přístup")}
                    </button>
                  </li>
                ))}
              </ul>
              {data.enabled && !data.qr && (
                <button type="button" disabled={busy || !data.running} onClick={() => act({ op: "phone_pair", on: true })} className={`${primary} mt-3`}>
                  {data.devices.length ? tr("Přidat další telefon") : tr("Ukázat kód")}
                </button>
              )}
            </section>
          )}

          {data.enabled && (
            <div className="mt-6 divide-y divide-rock-700 border-y border-rock-700">
              <details className="py-2.5">
                <summary>{tr("Telefon se nemůže připojit")}</summary>
                <div className="mt-2 max-w-[64ch] space-y-2 text-chalk-dim">
                  <p>{tr("Nejčastěji ho nepustí brána firewall. Windows se na Golema zeptají při prvním zapnutí, povol ho jen pro privátní sítě. Když se okno neukázalo, přidej golem-daemon.exe ručně: Zabezpečení Windows, Brána firewall, Povolit aplikaci.")}</p>
                  <p>{tr("Domácí Wi-Fi musí být ve Windows nastavená jako privátní síť. Síť pro hosty telefon od počítače často odděluje.")}</p>
                  <p>
                    {tr("Telefon zkouší tyhle adresy, port {0}:", data.port)} <span className="font-mono text-[13px] text-chalk">{data.addresses.join(", ") || tr("žádná, počítač není v síti")}</span>
                  </p>
                </div>
              </details>
              <details className="py-2.5">
                <summary>
                  {tr("Připojení mimo domov")}
                  {data.vpn && <span className="ml-2 text-[13px] text-moss">{tr("připravené")}</span>}
                </summary>
                <div className="mt-2 max-w-[64ch] space-y-2 text-chalk-dim">
                  {data.vpn ? (
                    <p>{tr("Počítač je v síti Tailscale. Zapni Tailscale i v telefonu pod stejným účtem a Golem se připojí odkudkoli.")}</p>
                  ) : (
                    <p>
                      {tr("Potřebuješ soukromou síť mezi počítačem a telefonem, nejsnáz Tailscale. Je zdarma, chce vlastní účet a program na obou zařízeních. Nainstaluj ho a na obou se přihlas pod stejným účtem.")}{" "}
                      <a href={TAILSCALE} target="_blank" rel="noreferrer" className="text-glow hover:underline">
                        {tr("Stránka Tailscale")}
                      </a>
                    </p>
                  )}
                  <p>{tr("Port na routeru neotvírej, není to potřeba a Golem by spojení z internetu stejně odmítl.")}</p>
                </div>
              </details>
            </div>
          )}
        </>
      )}
    </>
  );
}
