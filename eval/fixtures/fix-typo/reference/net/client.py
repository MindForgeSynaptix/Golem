def receive(sock, n):
    """Přečte n bajtů (receive = přijmout)."""
    return sock.recv(n)
