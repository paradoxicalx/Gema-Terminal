#!/usr/bin/env python3
"""Draws the Windows and macOS icons from the icon of the Linux package.

Run it after changing packaging/gema-terminal.svg. Needs rsvg-convert.
"""
import pathlib
import struct
import subprocess

HERE = pathlib.Path(__file__).resolve().parent
WINDOWS_SIZES = [16, 24, 32, 48, 64, 128, 256]
# Names that macOS gives to pictures of these sizes. Several stand for a smaller
# icon on a screen with twice as many pixels.
MACOS_TYPES = {
    "ic11": 32, "ic12": 64, "ic07": 128, "ic13": 256, "ic08": 256,
    "ic14": 512, "ic09": 512, "ic10": 1024,
}


def draw(size):
    command = ["rsvg-convert", "-w", str(size), "-h", str(size), str(HERE / "gema-terminal.svg")]
    return subprocess.run(command, check=True, stdout=subprocess.PIPE).stdout


pictures = [draw(size) for size in WINDOWS_SIZES]
header = struct.pack("<HHH", 0, 1, len(WINDOWS_SIZES))
offset = len(header) + 16 * len(WINDOWS_SIZES)
for size, picture in zip(WINDOWS_SIZES, pictures):
    # A width or height of 0 stands for 256.
    header += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(picture), offset)
    offset += len(picture)
(HERE / "windows/gema-terminal.ico").write_bytes(header + b"".join(pictures))

parts = b""
for name, size in MACOS_TYPES.items():
    picture = draw(size)
    parts += name.encode() + struct.pack(">I", len(picture) + 8) + picture
(HERE / "macos/gema-terminal.icns").write_bytes(b"icns" + struct.pack(">I", len(parts) + 8) + parts)
