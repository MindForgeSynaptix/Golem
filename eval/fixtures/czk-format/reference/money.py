import re
from decimal import ROUND_HALF_UP, Context, Decimal

NBSP = "\u00a0"


def format_czk(amount: str) -> str:
    amount = amount.strip()
    if not re.fullmatch(r"[+-]?[0-9]+(\.[0-9]+)?", amount):
        raise ValueError(amount)
    value = Decimal(amount).quantize(Decimal("0.01"), rounding=ROUND_HALF_UP, context=Context(prec=len(amount) + 5))
    whole, cents = str(value.copy_abs()).split(".")
    whole = str(int(whole))
    text = f"{int(whole):,}".replace(",", NBSP)
    sign = "\u2212" if value < 0 else ""
    return f"{sign}{text},{'\u2013' if cents == '00' else cents}{NBSP}Kč"
