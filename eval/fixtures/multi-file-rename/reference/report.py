import cart


def daily_revenue(orders):
    return sum(cart.cart_total(o["items"]) for o in orders)
