import cart


def daily_revenue(orders):
    return sum(cart.calc_total(o["items"]) for o in orders)
