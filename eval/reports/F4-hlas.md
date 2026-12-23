# F4 – Hlas (23. 12. 2026)

Mikrofon a přehrávání jsou v okně aplikace, zvuk jde přes `/api/voice` do pomocného programu `golem-voice`
(sherpa-onnx). Všechno běží na procesoru, takže hlas nebere grafiku hlavnímu modelu.

| Část | Model | Licence |
|---|---|---|
| detekce řeči | Silero VAD | MIT |
| přepis | Parakeet TDT 0.6b v3 int8 | CC-BY-4.0 |
| řeč | Supertonic 3 int8 | OpenRAIL-M |

Piper s hlasem Jirka jsem vyzkoušel a vyřadil, Supertonic zní lépe.

## Co umí

- hovor (mluvíš a Golem odpovídá nahlas), diktování do pole zprávy, zpráva po dobu držení zkratky
- skočení do řeči, oslovení „Goleme, …“, čtení odpovědi nahlas, příkazy (stop, nový chat, otevři paměť, …)
- schválení kroku hlasem („povoluji“, „zamítám“)
- nástroj `tts_speak`: namluví text do souboru

## Měření

RTX 4060 Laptop 8 GB, 32 GB RAM. Řeč uživatele nahrál Supertonic a prohlížeč ji dostal jako falešný mikrofon.

**Konec řeči → první zvuk: 3,8 až 5,5 s** (9 otázek ve 3 hovorech). **Cíl < 1,5 s splněný není.**

| Krok | Čas |
|---|---|
| ticho, po kterém je věta hotová, a přepis | 0,5–0,9 s |
| model přečte otázku (40–200 tokenů) | 1,5–2,7 s |
| model napíše první větu (15–17 tok/s) | 0,7–0,8 s |
| řeč první věty | 0,4–0,6 s |

Zbytek do součtu je vyhledání v paměti a předávání mezi programy; zvlášť jsem ho neměřil. Největší položka je
hlavní model: na 8GB grafice má experty v RAM a krátké přírůstky čte pomalu. Pod 1,5 s by to dostal jen
menší model celý na grafice, a ten se vedle hlavního nevejde.

### Co se cestou opravilo

| Chyba | Před | Po |
|---|---|---|
| psaný a mluvený chat měly jiný začátek promptu, takže se četl znovu | první zvuk 13,8–20,3 s | 4,4–5,5 s |
| přepis ztrácel první hlásku („Doporuč“ → „Poruč“, „Goleme“ → „Koleme“) | první slovo správně 10/12 | 11/12 |
| váhy modelu po studeném startu ležely na disku | první token 3,5 a 18,0 s | 1,8 a 1,9 s |
| model psal čísla slovy a počítal špatně | 14–15 z 20 příkladů | 20/20 |

Poslední řádek: pomohl pokyn psát čísla číslicemi (řeč si je převede sama) spolu s teplotou 0,3. Samotná
změna teploty nepomohla.

## Omezení

- **Skutečný mikrofon a reproduktory jsem nezkoušel**, jen nahrávky v prohlížeči. Totéž platí pro povolení
  mikrofonu a globální zkratku v okně aplikace.
- Zkušební řeč je syntetická a bez šumu. S živým hlasem může být přepis horší.
- Bez přemýšlení si model u otázek na konkrétní díla vymýšlí názvy a autory (pohádky). Pokyn „nevymýšlej“
  to nevyřešil.
- Krátké „stop“ přes Golemovu řeč se spolehlivě pozná jen se zapnutou volbou Sluchátka.
- Klonování hlasu a vlastní wake-word model hotové nejsou; oslovení se pozná z přepisu.
