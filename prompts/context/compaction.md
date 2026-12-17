{# Komprese historie. Profil "summary" (bez přemýšlení, t 0,3, stop na <tool_call>), cíl
   {{ target_tokens }} tokenů. Lekce z Hermesu: komprese s přemýšlením trvala 7–16 minut – proto bez
   něj a s pevným cílem; struktura souhrnu podle jeho kompresoru (Hotové akce, Aktivní stav, Chyby
   a opravy, Neověřené hypotézy). Staré velké výstupy nástrojů už předtím zkrátil runtime. #}
Shrň dosavadní průběh relace tak, aby na něj šlo plynule navázat. Piš česky, heslovitě,
maximálně {{ target_tokens | default(2000) }} tokenů. Nevolej žádné nástroje – odpověz jen textem
souhrnu v této struktuře:

## Cíl
Co uživatel chce (jeho slovy, včetně omezení a preferencí).

## Hotové akce
Co se udělalo, s ověřením: soubor/příkaz → výsledek (např. „`pytest -q` → 12 passed“).
Bez ověření napiš „neověřeno“.

## Aktivní stav
Na čem se právě pracuje, poslední známý stav souborů a testů, přesný další krok.

## Zbývá
Seznam zbývajících úkolů (i otevřené položky z `todo`).

## Rozhodnutí
Důležitá rozhodnutí a proč (1 řádek každé).

## Soubory a příkazy
Přesné cesty souborů, které se měnily nebo jsou důležité; klíčové příkazy.

## Chyby a opravy
Chyba → příčina → oprava; co nefungovalo a proč, aby se to neopakovalo.

## Neověřené hypotézy
Domněnky, které zatím nikdo neověřil (výslovně jako neověřené – neuváděj je jako fakta).

## Otevřené otázky
Na co čekáme od uživatele.

Nevymýšlej nic, co v historii není. Nevkládej celé výpisy kódu ani logů – jen odkazy a závěry.
