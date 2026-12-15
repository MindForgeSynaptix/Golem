from ..billing.tax_rules import compute_tax  # noqa


def monthly_tax(rows):
    # compute_tax se volá pro každý řádek
    return sum(compute_tax(r["amount"], r["country"]) for r in rows)
