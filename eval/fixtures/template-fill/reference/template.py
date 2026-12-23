import re

TOKEN = re.compile(r"\{\{|\}\}|\{\s*([^\W\d]\w*)\s*(?:\|([^{}]*))?\}|[{}]")


def fill(template: str, values: dict[str, object]) -> str:
    def one(m: re.Match) -> str:
        if m[0] in ("{{", "}}"):
            return m[0][0]
        name, default = m[1], m[2]
        if name is None:
            raise ValueError(f"závorka na pozici {m.start()}")
        value = values.get(name)
        if default is not None and (value is None or value == ""):
            return default
        if name not in values:
            raise KeyError(name)
        return "" if value is None else str(value)

    return TOKEN.sub(one, template)
