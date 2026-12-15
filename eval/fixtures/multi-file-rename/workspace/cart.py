def calc_total(items):
    """Součet ceny položek (cena × množství)."""
    return sum(i["price"] * i["qty"] for i in items)
