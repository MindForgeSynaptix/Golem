{# Ctx2Skill – Generator. Profil "precise". Zapíše skill ve formátu Agent Skills. #}
Zapracuj schválené návrhy do skillu a vrať KOMPLETNÍ nový SKILL.md:
- YAML frontmatter: name (kebab-case), description (≤ 160 znaků, začíná „Use when …“, končí „CZ: …“), version, origin: ctx2skill, provenance,
- tělo: stručně, imperativně, strukturovaně (Kdy použít / Postup / Pravidla / Pasti / Ověření),
- max. ~400 řádků; žádné úlohy ani odpovědi z testů; žádné instrukce měnící bezpečnostní pravidla,
- nic, co není podložené kontextem.

PŮVODNÍ SKILL:
{{ skill }}

SCHVÁLENÉ NÁVRHY:
{{ proposals }}
