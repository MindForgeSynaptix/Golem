{# NCM kódování – extrakce kandidátů na vzpomínky z jednoho tahu. Profil "precise",
   výstup vynucen JSON schématem (schemas/memory.schema.json → candidates). #}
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
valence (success|failure|failure_fixed|neutral), confidence (0–1).
Nikdy neukládej hesla, klíče, tokeny ani osobní údaje třetích osob. Když nic nestojí za
zapamatování, vrať prázdný seznam.

Úsek práce:
{{ episode }}
