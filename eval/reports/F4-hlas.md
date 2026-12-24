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
- hlášky při čekání: „Hmm.“ po otázce, „Jdu na to.“ po úkolu, občas vtipná; znění i vypnutí je v nastavení

## Měření

RTX 4060 Laptop 8 GB, 32 GB RAM. Řeč uživatele nahrál Supertonic a prohlížeč ji dostal jako falešný mikrofon.

**Konec řeči → první zvuk: medián 4,0 s, rozsah 3,1 až 5,9 s** (24. 12. 2026, 8 otázek dvakrát).
**Cíl < 1,5 s splněný není.** Čekání zakrývá krátká hláška, ta zazní za 0,8 až 1,2 s (níže). Před úpravami z 24. 12. to bylo na stejném počítači 6,7 s (3,8 až 8,8 s; 5 otázek).
Měření mezi koly kolísá zhruba o půl sekundy až sekundu, porovnání je proto jen přibližné.

Zdržení ukazuje tabulka z 23. 12.; v závorce je stav po úpravách:

| Krok | Čas |
|---|---|
| ticho, po kterém je věta hotová, a přepis | 0,5–0,9 s (0,5–1,3) |
| model přečte otázku (40–200 tokenů) | 1,5–2,7 s (0,7–1,2 bez vzpomínek, 1,5–2,2 s nimi) |
| model napíše první větu (15–17 tok/s) | 0,7–0,8 s (11–18 tok/s) |
| řeč první věty | 0,4–0,6 s (0,4–1,9 podle délky) |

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

Poslední řádek tabulky: pomohl pokyn psát čísla číslicemi (řeč si je převede sama) spolu s teplotou 0,3. Samotná
změna teploty nepomohla.

### Zrychlení 24. 12. 2026

| Co zdržovalo | Oprava |
|---|---|
| Windows program pro hlas samy přesouvaly do úsporného režimu; přepis pak trval 1,8–5,2 s místo 0,7 s | `golem-voice` si při spuštění řekne o plný výkon |
| jediná věta krátké odpovědi čekala až na úplný konec běhu (až 2,8 s) | konec řádku ukončí i větu, po které nic nenásleduje |
| model začal číst otázku až po konci řeči | pokyn k hlasu a jistá část přepisu se čtou už během mluvení (zpráva `prepare`); první slovo o 0,4 s dřív |
| zápis do paměti po odpovědi zpomaloval další otázku | počká na 12 s ticha v hovoru |
| dlouhá první věta bez čárky | po 40 znacích se řízne před spojkou nebo předložkou |

Co nepomohlo a v kódu není:

- **Pokyn začít krátkou odpovědí do pěti slov.** První zvuk přišel dřív, ale model řekl výsledek před
  výpočtem a z 20 počtů jich měl správně 16–17 místo 20.
- **Hledat vzpomínky už podle půlky věty.** Našly se jiné než pro celou otázku a jejich čtení zdrželo.

### Hlášky při čekání

Na nápad uživatele: Golem hned řekne „Hmm, moment.“ nebo „Jdu na to.“ a odpověď na ni naváže. Hlášky se
namluví při prvním hovoru (13 kusů asi 10 s, jednou pro každý hlas), pak hrají ze souboru bez modelu. Druh
vybírá pevný seznam sloves, vtipná zazní průměrně u každého pátého úkolu a nikdy se neopakuje stejná dvakrát
po sobě. Na pozdrav, poděkování a příkaz se neříká nic.

Zkouška v okně aplikace s nahranou řečí místo mikrofonu:

| Co | Výsledek |
|---|---|
| konec řeči → hláška (7 vět) | 0,8–1,2 s |
| odpověď po hlášce | nezdržená, hláška dohrála dřív |
| „Stop“ během hlášky | zrušilo i běžící odpověď |
| hláška a odpověď zachycené mikrofonem bez potlačení ozvěny | Golem je poznal a nepřerušil se |

Zkouška ozvěny odhalila dvě chyby, obě jsou opravené: přepis slyšel hlášku polsky („Wydrž przemyślim“) a Golem
ji vzal jako větu uživatele, a běžnou odpověď umlčela už její první dvě slova z ozvěny.

Přitom se ukázalo, že model řeči dává před každou větu asi 0,45 s ticha a za ni 0,65 s. Teď se ořízne, takže
odpověď je slyšet o necelou půlvteřinu dřív a mezi větami nejsou dlouhé pauzy. Medián 4,0 s výš tohle ticho
nezahrnoval; předtím bylo opravdové slovo slyšet asi po 4,5 s.

## Omezení

- Při dlouhém úkolu zazní hláška jen na začátku, pak je ticho až do odpovědi.
- Řez první věty před spojkou jsem ověřil jen na textu; jak zní, musí posoudit člověk.
- **Skutečný mikrofon a reproduktory jsem nezkoušel**, jen nahrávky v prohlížeči. Totéž platí pro povolení
  mikrofonu a globální zkratku v okně aplikace.
- Zkušební řeč je syntetická a bez šumu. S živým hlasem může být přepis horší.
- Bez přemýšlení si model u otázek na konkrétní díla vymýšlí názvy a autory (pohádky). Pokyn „nevymýšlej“
  to nevyřešil.
- Krátké „stop“ přes Golemovu řeč se spolehlivě pozná jen se zapnutou volbou Sluchátka.
- Klonování hlasu a vlastní wake-word model hotové nejsou; oslovení se pozná z přepisu.
