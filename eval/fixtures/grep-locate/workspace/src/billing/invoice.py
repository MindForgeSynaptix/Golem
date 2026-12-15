from .tax_rules import compute_tax


def invoice_total(amount, country):
    return amount + compute_tax(amount, country)
