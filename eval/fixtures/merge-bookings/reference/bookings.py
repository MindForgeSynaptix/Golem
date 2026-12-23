CLEANUP = 5


def _minutes(t: str) -> int:
    h, m = t.split(":")
    return int(h) * 60 + int(m)


def _text(m: int) -> str:
    return f"{m // 60:02d}:{m % 60:02d}"


def free_slots(bookings: list[tuple[str, str]], opens: str, closes: str, minutes: int) -> list[tuple[str, str]]:
    start, end = _minutes(opens), _minutes(closes)
    if minutes < 1 or start >= end:
        raise ValueError("minutes / opens / closes")
    busy = []
    for a, b in bookings:
        a, b = _minutes(a), _minutes(b)
        if a == b:
            continue
        busy.append((a, end if b < a else b + CLEANUP))
    out, free_from = [], start
    for a, b in sorted(busy):
        if min(a, end) - free_from >= minutes:
            out.append((_text(free_from), _text(min(a, end))))
        free_from = max(free_from, b)
    if end - free_from >= minutes:
        out.append((_text(free_from), _text(end)))
    return out
