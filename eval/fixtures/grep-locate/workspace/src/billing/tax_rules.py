RATES = {"CZ": 0.21, "SK": 0.23}


def compute_tax(amount, country):
    """Daň z částky podle země."""
    return round(amount * RATES[country], 2)
