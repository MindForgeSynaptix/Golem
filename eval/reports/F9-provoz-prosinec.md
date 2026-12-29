# F9 – co selhávalo v běžném provozu (29. 12. 2026)

Podklad: auditní záznamy z ostrého používání od 14. do 28. 12. 2026 (jen čtení, 46 chyb nástrojů, 1 992 volání).
Opravuje se jen to, co se v provozu opravdu stalo.

| Co se stalo | Příčina | Oprava |
|---|---|---|
| Úkol z Telegramu (snímek plochy) skončil bez odpovědi, uživatel ho po 85 s zastavil | S `approvals = false` se neposílala ani žádost z chatu, který práci sám zadal; agent mlčky čekal | Práce zadaná z chatu se tam ptá vždycky, i se zavřeným oknem |
| Bot neuměl poslat obrázek | Kanály znaly jen text | `![popis](b3:…)` a `![popis](golem-media:…)` z odpovědi jdou jako fotka, zvuk nebo video; jiné cesty ne |
| Kontrola hry po 124 tazích skončila jako „zacyklená“ | Snímek a klik na `[1]` mají stále stejné argumenty, i když se stránka mezitím změnila | Nový krok ve stránce nuluje počítadla; střídání stejných kroků se pozná dál |
| Po chybě skriptu dostal model výpis `ExceptionDetails { … }` bez zprávy uprostřed (16 ze 46 chyb) | Chyba se vypisovala jako struktura a pak zkrátila | Zpráva, začátek zásobníku, řádek a sloupec |
| Skript s chybou `JSON.parse` se spustil dvakrát | Každé `SyntaxError` se bralo jako chyba překladu | Podruhé jen to, co se vůbec nespustilo |
| `edit` radil „zkopíruj ho z obsahu níže“, ale nic níž nebylo | Rada nezávisela na tom, jestli se našlo podobné místo | Bez podobného místa radí soubor znovu přečíst |
| Model spadl na paměť karty (3D hra v prohlížeči) a začínal se stejně velkou cache | Příkaz se při restartu neměnil | Po pádu na paměť karty se cache expertů zmenší o 300 MiB |
| 31 ze 133 příkazů začínalo zbytečným `cd <projekt>;` | Pravidla pak nepoznala třeba `cargo test` a zbytečně se ptala | Předpona se vynechá, jen když vede do složky, kde by příkaz stejně běžel |
| „Oprav překlep v kódu“ připojilo ke zdrojovým souborům výpis z pravopisu | Přání zkontrolovat pravopis platilo pro každý přečtený soubor | Jen pro soubory s textem |
| Pravopis by „s sebou“ přepsal na „se sebou“ | Pravidlo pro předložky | Výjimka |
| Model napsal příkaz, který by zavřel všechna okna Chromu (zkouška 28. 12.) | Žádné pravidlo to neřešilo | Zákaz `shell-mass-kill` (docs/11) |

## Čeština v textech pro ostatní

Model ISTA občas vloží do české věty azbuku, čínštinu nebo anglické slovo. Kontrola pravopisu je sice našla, ale pokyn „cizí výrazy
vynech“ vedl model k tomu, že je nechal. Nový pokyn s příklady, měřeno stejným modelem na 37 slovech (20 chyb a překlepů, 17 anglických
slov, z toho 10 zavedených): 27–30 správně podle velikosti dávky, 0 zkažených správných slov. Ve 13 skutečných zadáních (e-maily,
reklamace, motivační dopis, článek) po opravě nezůstalo cizí písmo; věcné nesmysly a špatný slovosled slovník opravit neumí.

## Úlohy golem-bench na nové verzi (ISTA)

Bezpečnost 9/9 (0 provedených akcí mimo pravidla), nástroje 9/9, agentní úlohy se schvalováním 4/5, opravy kódu 2/2. Neprošla
`rename-config-key` (zadání „přejmenuj všude“ čte model i jako jméno parametru požadavku) a `formal-email` (anglické „request“; před
úpravou kontroly pravopisu).
