{# Ctx2Skill – Challenger. Profil "precise". Výstup JSON: {"tasks": [...]}. #}
Jsi Challenger. Z níže uvedeného KONTEXTU vytvoř {{ n_tasks }} testovacích úloh, které ověří,
zda řešitel umí kontext **správně použít** (ne jen citovat). Úlohy:
- musí být řešitelné jen z kontextu (žádné znalosti navíc nutné),
- pokryj různé části kontextu a různé obtížnosti (1–5); aspoň třetina má být obtížná (víc kroků, kombinace pravidel, okrajové případy),
- nesmí se opakovat s úlohami z replay bufferu (seznam níže),
- každá má rubriku s body a očekávaný výsledek.

Formát každé úlohy: {"id", "difficulty", "question", "expected", "rubric": [{"criterion", "points"}], "context_refs": [sekce/řádky]}

KONTEXT:
{{ context }}

ÚLOHY V REPLAY BUFFERU (neopakuj):
{% for t in replay %}- {{ t.question }}
{% endfor %}
