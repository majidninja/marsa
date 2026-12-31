#!/usr/bin/env python3
"""Make packaging/windows/wharfterm.ico from packaging/linux/wharfterm.svg.

Run it after changing the SVG and commit the result; needs `rsvg-convert`.
Sizes below 256 are stored as 32-bit bitmaps, 256 as a PNG, which is what
every Windows version and resource compiler reads.
"""
import struct
import subprocess
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SVG = ROOT / "packaging/linux/wharfterm.svg"
ICO = ROOT / "packaging/windows/wharfterm.ico"
SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]


def render(size):
    return subprocess.run(
        ["rsvg-convert", "-w", str(size), "-h", str(size), str(SVG)],
        check=True, stdout=subprocess.PIPE,
    ).stdout


def rgba_rows(png):
    """The pixel rows of an 8-bit RGBA, non-interlaced PNG."""
    pos, data = 8, b""
    while pos < len(png):
        length, kind = struct.unpack(">I4s", png[pos:pos + 8])
        body = png[pos + 8:pos + 8 + length]
        if kind == b"IHDR":
            width, height, *form = struct.unpack(">IIBBBBB", body)
            if form != [8, 6, 0, 0, 0]:
                raise SystemExit(f"unexpected PNG format {form}")
        elif kind == b"IDAT":
            data += body
        pos += length + 12
    raw, stride = zlib.decompress(data), width * 4
    rows, above = [], bytearray(stride)
    for y in range(height):
        start = y * (stride + 1)
        method, row = raw[start], bytearray(raw[start + 1:start + 1 + stride])
        for i in range(stride):
            a = row[i - 4] if i >= 4 else 0
            b = above[i]
            c = above[i - 4] if i >= 4 else 0
            if method == 4:
                p = a + b - c
                guess = min((a, b, c), key=lambda v: abs(p - v))
            else:
                guess = [0, a, b, (a + b) // 2][method]
            row[i] = (row[i] + guess) & 255
        rows.append(row)
        above = row
    return rows


def bitmap(png, size):
    pixels, mask = b"", b""
    for row in reversed(rgba_rows(png)):
        line, bits = bytearray(), 0
        for r, g, b, a in zip(*[iter(row)] * 4):
            line += bytes((b, g, r, a))
            bits = bits << 1 | (a == 0)
        pixels += line
        width = (size + 31) // 32 * 32
        mask += (bits << (width - size)).to_bytes(width // 8, "big")
    header = struct.pack("<IiiHHIIiiII", 40, size, size * 2, 1, 32, 0,
                         len(pixels) + len(mask), 0, 0, 0, 0)
    return header + pixels + mask


images = []
for size in SIZES:
    png = render(size)
    images.append(png if size == 256 else bitmap(png, size))
out = struct.pack("<HHH", 0, 1, len(SIZES))
offset = len(out) + 16 * len(SIZES)
for size, image in zip(SIZES, images):
    out += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(image), offset)
    offset += len(image)
ICO.write_bytes(out + b"".join(images))
print(f"{ICO.relative_to(ROOT)}: {len(SIZES)} sizes, {offset} bytes")
