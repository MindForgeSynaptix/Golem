from .client import recieve


def handle(sock):
    data = recieve(sock, 1024)
    return data
