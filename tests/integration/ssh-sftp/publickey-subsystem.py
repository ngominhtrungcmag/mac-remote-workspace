#!/usr/bin/env python3
import os
import struct
import sys

MAX_PUBLICKEY_PACKET = 40000


def read_exact(length):
    result = bytearray()
    while len(result) < length:
        chunk = sys.stdin.buffer.read(length - len(result))
        if not chunk:
            raise EOFError("publickey subsystem input ended early")
        result.extend(chunk)
    return bytes(result)


def read_packet():
    (length,) = struct.unpack(">I", read_exact(4))
    return read_exact(length)


def string(value):
    return struct.pack(">I", len(value)) + value


def send_packet(payload):
    sys.stdout.buffer.write(struct.pack(">I", len(payload)) + payload)
    sys.stdout.buffer.flush()


def send_frame_length(length):
    sys.stdout.buffer.write(struct.pack(">I", length))
    sys.stdout.buffer.flush()


if read_packet() != string(b"version") + struct.pack(">I", 2):
    raise ValueError("unexpected publickey version request")
mode_path = os.environ["MRW_PUBLICKEY_MODE_FILE"]
with open(mode_path, encoding="ascii") as mode_file:
    mode = mode_file.read().strip()

if mode not in ("v1", "v2"):
    raise ValueError("unexpected publickey test mode")
with open(mode_path + ".seen", "a", encoding="ascii") as seen_file:
    seen_file.write(mode + "\n")
send_packet(string(b"version") + struct.pack(">I", int(mode[1:])))

if mode == "v1":
    for comment_length in (0xFFFFFFFF, 1):
        if read_packet() != string(b"list"):
            raise ValueError("unexpected publickey list request")
        send_packet(string(b"publickey") + struct.pack(">I", comment_length))
else:
    if read_packet() != string(b"list"):
        raise ValueError("unexpected publickey list request")
    send_packet(
        string(b"publickey")
        + string(b"ssh-ed25519")
        + string(b"blob")
        + struct.pack(">I", 1025)
    )

    if read_packet() != string(b"list"):
        raise ValueError("unexpected publickey list request")
    send_packet(
        string(b"publickey")
        + string(b"ssh-ed25519")
        + string(b"blob")
        + struct.pack(">I", 1)
        + string(b"label")
        + struct.pack(">I", 5)
    )

    if read_packet() != string(b"list"):
        raise ValueError("unexpected publickey list request")
    send_frame_length(MAX_PUBLICKEY_PACKET + 1)
