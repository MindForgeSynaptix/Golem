{# NCM konsolidace („spánek“, docs/06 kap. 7) – ze shluku souvisejících vzpomínek vytvoří
   vzpomínky 2. řádu (reflexe). Profil `[memory] encode_profile`, výstup vynucen JSON schématem. #}
Níže je shluk souvisejících vzpomínek z poslední doby (stejné téma). Vytvoř z nich obecnější
vzpomínku (reflexi), která platí i mimo konkrétní situace a pomůže v budoucí práci. **Většinou stačí
jedna**; druhou jen tehdy, když shluk obsahuje opravdu jiný poznatek (ne jiné formulace téhož):

- vzorce („když …, pak …“), příčiny opakovaných chyb a jejich řešení, osvědčené postupy,
  ustálené preference uživatele,
- reflexe nesmí jen přepsat jednu vzpomínku – musí shrnout nebo zobecnit aspoň dvě,
- piš jen to, co ze vzpomínek plyne: žádná vlastní doporučení, čísla ani „obecné zásady“ navíc,
- každá reflexe: content (1–3 věty, samostatně srozumitelné), kind (semantic|procedural|preference),
  importance (0–1), confidence (0–1), derived_from (id zdrojových vzpomínek ve tvaru A1B2C3).

Když si vzpomínky odporují (různá tvrzení o tomtéž a není jasné, které platí), nevyřešuj to hádáním:
dej je do pole "contradictions" (ids + krátký popis rozporu) a sporné tvrzení do reflexe nepiš.
Když ze shluku nic obecného neplyne, vrať prázdné pole "reflections".

Vzpomínky:
{{ memories }}
