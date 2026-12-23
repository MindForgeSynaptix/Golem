def _cell(value) -> tuple[str, bool]:
    if value is None:
        return "", False
    if isinstance(value, bool):
        return ("ano" if value else "ne"), False
    if isinstance(value, float):
        return f"{value:.2f}".replace(".", ","), True
    if isinstance(value, int):
        return str(value), True
    return str(value).replace("\n", " "), False


def render(rows: list[dict], columns: list[str], width: int = 20) -> str:
    if not columns or width < 2:
        raise ValueError("columns / width")

    def cut(cell):
        text, right = cell
        return (text if len(text) <= width else text[: width - 1] + "…"), right

    table = [[cut(_cell(str(c))) for c in columns]]
    table += [[cut(_cell(r.get(c))) for c in columns] for r in rows]
    widths = [max(len(line[i][0]) for line in table) for i in range(len(columns))]
    lines = [" | ".join(t.rjust(w) if right else t.ljust(w) for (t, right), w in zip(line, widths)).rstrip() for line in table]
    lines.insert(1, "-+-".join("-" * w for w in widths))
    return "\n".join(lines)
