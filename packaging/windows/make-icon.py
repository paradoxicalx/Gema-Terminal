#!/usr/bin/env python3
"""Draws gema-terminal.ico from the icon of the Linux package.

Run it after changing packaging/gema-terminal.svg. Needs rsvg-convert.
"""
import pathlib
import struct
import subprocess

HERE = pathlib.Path(__file__).resolve().parent
SVG = HERE.parent / "gema-terminal.svg"
SIZES = [16, 24, 32, 48, 64, 128, 256]

pictures = [
    subprocess.run(
        ["rsvg-convert", "-w", str(size), "-h", str(size), str(SVG)],
        check=True,
        stdout=subprocess.PIPE,
    ).stdout
    for size in SIZES
]
header = struct.pack("<HHH", 0, 1, len(SIZES))
offset = len(header) + 16 * len(SIZES)
for size, picture in zip(SIZES, pictures):
    # A width or height of 0 stands for 256.
    header += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(picture), offset)
    offset += len(picture)
(HERE / "gema-terminal.ico").write_bytes(header + b"".join(pictures))
