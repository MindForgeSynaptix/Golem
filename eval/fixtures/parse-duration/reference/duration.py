import re
from decimal import ROUND_HALF_UP, Decimal

UNITS = {"d": 86400, "h": 3600, "min": 60, "s": 1}
PART = re.compile(r"\s*([0-9]+(?:[.,][0-9]+)?)\s*(min|d|h|s)", re.IGNORECASE)


def parse_duration(text: str) -> int:
    text = text.strip()
    if re.fullmatch(r"[0-9]+(?:[.,][0-9]+)?", text):
        parts = [(text, "s")]
    else:
        parts, pos = [], 0
        while pos < len(text):
            m = PART.match(text, pos)
            if not m:
                raise ValueError(text)
            parts.append((m[1], m[2].lower()))
            pos = m.end()
        if not parts:
            raise ValueError("prázdný zápis")
    sizes = [UNITS[u] for _, u in parts]
    if any(a <= b for a, b in zip(sizes, sizes[1:])):
        raise ValueError("pořadí jednotek")
    if any("." in n or "," in n for n, _ in parts[:-1]):
        raise ValueError("desetinné číslo uprostřed")
    total = sum(Decimal(n.replace(",", ".")) * UNITS[u] for n, u in parts)
    return int(total.quantize(Decimal(1), rounding=ROUND_HALF_UP))
