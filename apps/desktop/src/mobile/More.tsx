import { useState } from "react";
import { Dialog } from "../components/Dialog";
import { Icon } from "../components/Icon";
import { Switch } from "../components/Settings";
import { tr } from "../i18n";
import { native, useLink } from "./link";
import { go } from "./screen";
import { Status } from "./Status";
import { button, iconButton } from "./ui";

const ADDRESS = /^(\d{1,3}(\.\d{1,3}){3}|[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)*)$/;

/** Nastavení aplikace v telefonu; všechno ostatní se nastavuje na počítači. */
export function More() {
  const state = useLink((s) => s.state)!;
  const [sure, setSure] = useState(false);
  const [address, setAddress] = useState("");
  const [licences, setLicences] = useState<string | null>(null);
  return (
    <div className="flex h-full flex-col">
      <header className="flex items-center gap-1 px-2 pt-2 pb-1">
        <button type="button" onClick={() => go("list")} aria-label={tr("Zpět")} className={iconButton}>
          <Icon name="back" size={22} />
        </button>
        <h1 className="font-display text-[19px] font-semibold">{tr("Nastavení telefonu")}</h1>
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto px-4 pb-6">
        <section className="border-b border-rock-700 py-4">
          <h2 className="text-[17px] font-medium">{state.computer}</h2>
          <Status />
          <p className="mt-2 text-[13px] text-rock-400">{tr("Telefon zkouší adresy {0}, port {1}.", (state.addresses ?? []).join(", "), state.port ?? "")}</p>
        </section>
        <section className="flex items-center gap-4 border-b border-rock-700 py-4">
          <div className="min-w-0 flex-1">
            <p>{tr("Hlídat Golema na pozadí")}</p>
            <p className="text-[13px] text-rock-400">{tr("Telefon zůstane připojený a dá vědět, když Golem skončí nebo se ptá. Vypnutím ušetříš trochu baterie. Po restartu telefonu aplikaci jednou otevři.")}</p>
          </div>
          <Switch on={state.watch} label={tr("Hlídat Golema na pozadí")} onChange={(on) => native().watch(on)} />
        </section>
        <section className="border-b border-rock-700 py-2">
          <details>
            <summary className="py-2">{tr("Přidat jinou adresu počítače")}</summary>
            <p className="text-[13px] text-rock-400">{tr("Hodí se, když se domů připojuješ vlastní VPN a počítač v ní má jinou adresu.")}</p>
            <form
              className="mt-2 mb-2 flex gap-2"
              onSubmit={(e) => {
                e.preventDefault();
                native().address(address.trim());
                setAddress("");
              }}
            >
              <input
                value={address}
                onChange={(e) => setAddress(e.target.value)}
                inputMode="url"
                autoCapitalize="off"
                autoComplete="off"
                spellCheck={false}
                placeholder="10.8.0.2"
                aria-label={tr("Adresa počítače")}
                className="min-w-0 flex-1 rounded-xl border border-rock-600 bg-rock-850 px-3"
              />
              <button type="submit" disabled={!ADDRESS.test(address.trim())} className={button}>
                {tr("Přidat")}
              </button>
            </form>
          </details>
        </section>
        <section className="py-4">
          <button type="button" onBlur={() => setSure(false)} onClick={() => (sure ? (go("list"), native().unpair()) : setSure(true))} className={`${button} ${sure ? "text-cinnabar" : ""}`}>
            {sure ? tr("Opravdu odpojit?") : tr("Odpojit telefon od počítače")}
          </button>
          <p className="mt-2 text-[13px] text-rock-400">{tr("Klíč se z telefonu smaže. V počítači ho odebereš v Nastavení, Aplikace v telefonu.")}</p>
        </section>
        <p className="flex items-center text-[13px] text-rock-400">
          Golem {__APP_VERSION__}
          <button type="button" onClick={() => void fetch("licence.txt").then((r) => r.text()).then(setLicences)} className="ml-3 min-h-11 underline underline-offset-2">
            {tr("Použité knihovny")}
          </button>
        </p>
      </div>
      {licences !== null && (
        <Dialog title={tr("Použité knihovny")} onClose={() => setLicences(null)} wide>
          <pre className="min-h-0 overflow-auto px-5 pb-5 text-[12px] whitespace-pre-wrap">{licences}</pre>
        </Dialog>
      )}
    </div>
  );
}
