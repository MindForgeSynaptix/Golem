{# NCM kódování – extrakce kandidátů na vzpomínky z jednoho tahu. Profil "precise",
   výstup vynucen JSON schématem (schemas/memory.schema.json → candidates). Pole analysis se
   generuje první: bez něj Q2 model polovinu užitečných epizod odbyl prázdným seznamem. #}
Z následujícího úseku práce agenta vyber jen to, co bude užitečné pamatovat si **v budoucích
relacích** (dny až měsíce). Ignoruj běžný průběh, pozdravy a věci platné jen pro tento okamžik.

Ukládej hlavně:
- preference a pravidla uživatele („odpovídej stručně“, „projekty dávej do …“),
- fakta o prostředí (HW, cesty, verze, co kde běží),
- chybu + příčinu + řešení (vždy jako jednu vzpomínku, valence "failure_fixed"),
- rozhodnutí a jejich důvod,
- úspěšné postupy, které se dají zopakovat.

Pro každého kandidáta vrať: kind (episodic|semantic|procedural|preference|entity),
content (1–3 věty, samostatně srozumitelné bez kontextu), entities (seznam), importance (0–1),
valence (success|failure|failure_fixed|neutral), confidence (0–1) a scope: "user" (preference
a fakta o uživateli a jeho počítači a pravidla, jak má agent pracovat – platí všude, pokud
uživatel výslovně neřekne, že jen tady), "project" (týká se jen tohoto projektu – kód, cesty, příkazy
projektu), "global" (obecné poznatky o prostředí, nástrojích a modelech).
Neukládej, co platí jen pro tento běh: zamítnutá nebo neschválená volání, režim oprávnění,
dočasné chyby spojení, obsah konkrétních výstupů nástrojů a to, co agent sám udělal nebo neudělal
(„uložil jsem…“, „nepodařilo se…“) – pokud z toho neplyne trvalé poučení.
Nikdy neukládej hesla, klíče, tokeny ani osobní údaje třetích osob.

Nejdřív do pole analysis napiš jednou až dvěma větami, co z úseku bude platit nebo se hodit i za
měsíc. Pak to zapiš do candidates: každý trvalý fakt, změnu, rozhodnutí a vyřešenou chybu, i když
práce už je hotová – hotový úkol mění stav projektu a příště se na něj někdo zeptá. O co uživatel
výslovně požádal („zapamatuj si“, „od teď“, „vždycky“), to ulož vždy. Uváděj konkrétní hodnoty
(názvy, čísla, cesty, příkazy), ne jen obecné poučení. Prázdný seznam vrať, jen když úsek nic
takového neobsahuje (pozdrav, jednorázový výpočet, obecná otázka).

Úsek práce:
{{ episode }}
