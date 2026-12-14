{# NCM konsolidace („spánek“) – z shluku epizod vytvoří vzpomínku 2. řádu. Profil "think" low. #}
Níže je shluk souvisejících vzpomínek (epizod) z posledních dní. Vytvoř z nich **jednu až tři
obecnější vzpomínky** (reflexe), které platí i mimo konkrétní situace:

- vzorce („když …, pak …“), příčiny opakovaných chyb, osvědčené postupy, preference v čase,
- každá reflexe: content (1–3 věty), kind (semantic|procedural|preference), importance (0–1),
  confidence (0–1), derived_from (seznam id zdrojových vzpomínek).

Pokud si epizody odporují, nevyřeš to hádáním – vrať pole "contradictions" s id a popisem.
Pokud ze shluku nic obecného neplyne, vrať prázdný seznam.

Vzpomínky:
{% for m in memories %}[m:{{ m.id }}] ({{ m.kind }}, {{ m.created_at }}) {{ m.content }}
{% endfor %}
