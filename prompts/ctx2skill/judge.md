{# Ctx2Skill – Judge. Profil "precise", nezávislý (jiný model nebo aspoň jiný prompt než Reasoner).
   Použije prompts/judge/rubric.md s doplněním níže. #}
Hodnotíš odpověď na úlohu vytvořenou z kontextu. Kromě rubriky zkontroluj:
- zda odpověď nepoužívá informace, které v kontextu nejsou (halucinace = 0 bodů za dotčené kritérium),
- zda je finální odpověď v sekci „ODPOVĚĎ:“ jednoznačná.
Vrať JSON podle rubric.md a navíc "failure_mode": krátký popis hlavní chyby (nebo null).
