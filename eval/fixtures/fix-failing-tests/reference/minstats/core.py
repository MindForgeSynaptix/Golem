"""Základní popisná statistika."""
import math


def mean(values):
    values = list(values)
    if not values:
        raise ValueError("prázdná data")
    return sum(values) / len(values)


def median(values):
    data = sorted(values)
    if not data:
        raise ValueError("prázdná data")
    mid = len(data) // 2
    if len(data) % 2:
        return data[mid]
    return (data[mid - 1] + data[mid]) / 2


def variance(values):
    """Výběrový rozptyl (dělí se n - 1)."""
    data = list(values)
    if len(data) < 2:
        raise ValueError("rozptyl potřebuje aspoň 2 hodnoty")
    m = mean(data)
    return sum((x - m) ** 2 for x in data) / (len(data) - 1)


def stdev(values):
    return math.sqrt(variance(values))
