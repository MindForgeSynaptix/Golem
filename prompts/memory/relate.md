{# NCM – vztah nové vzpomínky k existující, velmi podobné (podobnost 0,80–0,92). Profil "precise",
   výstup vynucen schématem {"relation": "duplicate" | "contradicts" | "different"}. #}
Porovnej dvě vzpomínky asistenta.

Stará: {{ old }}
Nová: {{ new }}

- "duplicate" – říkají totéž (jen jinými slovy), nová nepřináší nic podstatného navíc.
- "contradicts" – týkají se téže věci, ale tvrdí něco neslučitelného (změněná preference,
  jiná hodnota, jiný postup pro totéž). Nová pak nahradí starou.
- "different" – jsou to dvě různé informace, které můžou platit obě.

Vrať jen JSON {"relation": "…"}.
