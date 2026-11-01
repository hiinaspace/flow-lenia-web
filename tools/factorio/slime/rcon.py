"""Minimal Factorio RCON client. Factorio rejects the empty-packet trick, so one reply per command."""
import json
import socket
import struct


class Rcon:
    def __init__(self, port, password):
        self.sock = socket.create_connection(("127.0.0.1", port))
        self.sock.settimeout(60)
        self.sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        self.id = 0
        self._send(3, password)
        self._recv()

    def _send(self, kind, body):
        self.id += 1
        data = struct.pack("<ii", self.id, kind) + body.encode() + b"\0\0"
        self.sock.sendall(struct.pack("<i", len(data)) + data)

    def _read(self, n):
        buf = b""
        while len(buf) < n:
            chunk = self.sock.recv(n - len(buf))
            if not chunk:
                raise EOFError
            buf += chunk
        return buf

    def _recv(self):
        n = struct.unpack("<i", self._read(4))[0]
        data = self._read(n)
        rid, _ = struct.unpack("<ii", data[:8])
        return rid, data[8:-2].decode(errors="replace")

    def raw(self, command):
        self._send(2, command)
        want = self.id
        while True:
            rid, body = self._recv()
            if rid == want:
                return body

    def call(self, **args):
        reply = self.raw("/colony " + json.dumps(args, separators=(",", ":")))
        try:
            return json.loads(reply)
        except ValueError:
            raise RuntimeError(reply[:500])
