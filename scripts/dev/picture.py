#!/usr/bin/env python3
"""Prints a picture in the terminal, to try out pictures in S-term's panes by hand.

    scripts/dev/picture.py [kitty|iterm|sixel] [width] [height]    a gradient with a disc in it (640 by 320)
    scripts/dev/picture.py file plot.png                           a PNG of yours, by the Kitty protocol
    scripts/dev/picture.py ask                                     asks as `kitten icat` does, and shows the answer

Only the standard library is needed."""

import base64
import os
import select
import struct
import sys
import termios
import tty
import zlib


def pixel(x, y, w, h):
    """A gradient, a lighter disc in the middle and a line round it all, which shows if an edge is cut."""
    if x in (0, w - 1) or y in (0, h - 1):
        return 255, 255, 255
    r, g, b = 255 * x // w, 90 + 120 * y // h, 255 - 200 * x // w
    if (x - w / 2) ** 2 + (y - h / 2) ** 2 < (h / 3) ** 2:
        r, g, b = min(r + 60, 255), min(g + 60, 255), min(b + 60, 255)
    return r, g, b


def png(w, h):
    rows = b"".join(b"\0" + bytes(c for x in range(w) for c in pixel(x, y, w, h)) for y in range(h))
    part = lambda kind, data: struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    return b"\x89PNG\r\n\x1a\n" + part(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + part(b"IDAT", zlib.compress(rows)) + part(b"IEND", b"")


def kitty(data):
    data = base64.b64encode(data)
    pieces = [data[i : i + 4096] for i in range(0, len(data), 4096)]
    out = b""
    for i, piece in enumerate(pieces):
        keys = b"a=T,f=100,q=2," if i == 0 else b""
        out += b"\x1b_G" + keys + b"m=%d;" % (i < len(pieces) - 1) + piece + b"\x1b\\"
    return out


def iterm(data):
    return b"\x1b]1337;File=inline=1;size=%d:" % len(data) + base64.b64encode(data) + b"\x07"


def sixel(w, h):
    """The same picture in 216 colours."""
    step = lambda v: (v * 5 + 127) // 255
    out = [f'\x1bP0;1q"1;1;{w};{h}']
    out += [f"#{r * 36 + g * 6 + b};2;{r * 20};{g * 20};{b * 20}" for r in range(6) for g in range(6) for b in range(6)]
    for top in range(0, h, 6):
        colors = {}
        for y in range(top, min(top + 6, h)):
            for x in range(w):
                r, g, b = map(step, pixel(x, y, w, h))
                colors.setdefault(r * 36 + g * 6 + b, [0] * w)[x] |= 1 << (y - top)
        for color, bits in colors.items():
            out.append(f"#{color}")
            x = 0
            while x < w:
                n = 1
                while x + n < w and bits[x + n] == bits[x]:
                    n += 1
                out.append((f"!{n}" if n > 3 else "") + chr(63 + bits[x]) * (1 if n > 3 else n))
                x += n
            out.append("$")
        out.append("-")
    return "".join(out).encode() + b"\x1b\\"


def ask():
    fd = os.open("/dev/tty", os.O_RDWR)
    old = termios.tcgetattr(fd)
    try:
        tty.setraw(fd)
        # A question about a picture of one pixel, and then one that every terminal answers.
        os.write(fd, b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[c")
        got = b""
        while select.select([fd], [], [], 1)[0] and not (b"\x1b[?" in got and got.endswith(b"c")):
            got += os.read(fd, 1024)
    finally:
        termios.tcsetattr(fd, termios.TCSADRAIN, old)
        os.close(fd)
    print(got, "\npictures: " + ("yes" if b"_Gi=31;OK" in got else "no"))


def main():
    how = sys.argv[1] if len(sys.argv) > 1 else "kitty"
    if how == "ask":
        return ask()
    if how == "file" and len(sys.argv) > 2:
        with open(sys.argv[2], "rb") as f:
            out = kitty(f.read())
    elif how in ("kitty", "iterm", "sixel"):
        w, h = (int(a) for a in (sys.argv[2:4] + ["640", "320"][len(sys.argv[2:4]) :]))
        out = {"kitty": lambda: kitty(png(w, h)), "iterm": lambda: iterm(png(w, h)), "sixel": lambda: sixel(w, h)}[how]()
    else:
        sys.exit(__doc__)
    sys.stdout.buffer.write(out + (b"" if how == "sixel" else b"\n"))
    sys.stdout.buffer.flush()


if __name__ == "__main__":
    main()
