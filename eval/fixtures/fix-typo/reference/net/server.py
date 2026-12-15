from .client import receive


def handle(sock):
    data = receive(sock, 1024)
    return data
