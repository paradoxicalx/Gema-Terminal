#!/usr/bin/env python3
"""Writes THIRD-PARTY-LICENSES.txt, which all packages of Gema contain.

Run it after changing dependencies. With --check it only compares, as CI does.
"""

import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUTPUT = ROOT / "THIRD-PARTY-LICENSES.txt"
TARGETS = [
    "x86_64-unknown-linux-gnu",
    "x86_64-pc-windows-msvc",
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
]
LICENSE_FILE = re.compile(r"(licen[sc]e|copying|copyright|notice|unlicense)", re.I)
NOTICE_FILE = re.compile(r"(copyright|notice)", re.I)
LINE = "=" * 80
# sctk-adwaita draws window titles on Linux with this font, but only names its own license.
CANTARELL = """Copyright (c) 2009-2011, Understanding Limited (dave@understandinglimited.com),
Copyright (c) 2010-2011, Jakub Steiner (jimmac@gmail.com)."""


def shipped_packages():
    """Everything that ends up in the program, without build and test tools."""
    found = {}
    for target in TARGETS:
        command = ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", target]
        data = json.loads(subprocess.check_output(command, cwd=ROOT))
        packages = {p["id"]: p for p in data["packages"]}
        nodes = {n["id"]: n for n in data["resolve"]["nodes"]}
        todo = [i for i, p in packages.items() if p["name"] == "gema-app"]
        seen = set(todo)
        while todo:
            for dep in nodes[todo.pop()]["deps"]:
                if dep["pkg"] not in seen and any(k["kind"] is None for k in dep["dep_kinds"]):
                    seen.add(dep["pkg"])
                    todo.append(dep["pkg"])
        found.update((i, packages[i]) for i in seen)
    own = [p for p in found.values() if not p["source"] and "/vendor/" not in p["manifest_path"]]
    return sorted((p for p in found.values() if p not in own), key=lambda p: (p["name"], p["version"]))


def read(path):
    text = path.read_text(encoding="utf-8", errors="replace").lstrip("\ufeff")
    return "\n".join(line.rstrip() for line in text.splitlines()).strip("\n")


def may_choose_mit(package):
    license = package["license"] or ""
    return " AND " not in license and re.search(r"\bMIT\b(?!-)", license) is not None


def own_texts(package):
    folder = Path(package["manifest_path"]).parent
    files = sorted(f for f in folder.iterdir() if f.is_file() and LICENSE_FILE.match(f.name))
    if package["license_file"] and (folder / package["license_file"]) not in files:
        files.append(folder / package["license_file"])
    mit = [f for f in files if "MIT" in f.name.upper()]
    if mit and may_choose_mit(package):
        files = mit + [f for f in files if NOTICE_FILE.match(f.name) and f not in mit]
    return [read(f) for f in files]


def repository(package):
    parts = (package["repository"] or "").lower().removesuffix(".git").split("/")
    return "/".join(parts[:5]) if len(parts) >= 5 else None


def standard_texts(package, packages, texts):
    """For packages that name their license but come without its text."""
    for other in packages:
        same_project = repository(package) and repository(other) == repository(package)
        if same_project and other["license"] == package["license"] and texts[other["id"]]:
            return texts[other["id"]]
    if may_choose_mit(package):
        authors = ", ".join(re.sub(r"\s*<.*?>", "", a) for a in package["authors"])
        return [mit_text(authors or f"The {package['name']} authors")]
    if package["license"] == "Apache-2.0":
        return [read(ROOT / "vendor/vnc-rs/LICENSE-APACHE")]
    if package["license"] == "CC0-1.0":
        return []  # asks for nothing
    for other in packages:
        if other["license"] == package["license"] and texts[other["id"]]:
            return texts[other["id"]]
    sys.exit(f"No license text for {package['name']} {package['version']} ({package['license']})")


def mit_text(holder):
    return re.sub(r"Copyright \(c\) .*", lambda _: f"Copyright (c) {holder}", read(ROOT / "LICENSE"), count=1)


def cantarell_text():
    license = read(ROOT / "crates/gema-app/assets/fonts/NotoSansMono-OFL.txt")
    return CANTARELL + "\n" + license.split("\n", 1)[1]


def render():
    packages = shipped_packages()
    texts = {p["id"]: own_texts(p) for p in packages}
    found = dict(texts)
    for package in packages:
        if not texts[package["id"]]:
            found[package["id"]] = standard_texts(package, packages, texts)

    lines = [
        "Gema Terminal contains the software listed here. Gema's own license is in the",
        "file LICENSE. Open Sans and Noto Sans Mono have files of their own.",
        "",
        "Where a package offers several licenses and MIT is one of them, Gema uses it",
        "under MIT. The source code of every package is at the address next to it.",
        "",
        "Rust standard library: MIT OR Apache-2.0, https://github.com/rust-lang/rust",
    ]
    users = {}
    rust = mit_text("The Rust Project Contributors")
    users[" ".join(rust.split())] = (rust, ["Rust standard library"])
    for package in packages:
        name = f"{package['name']} {package['version']}"
        if package["source"]:
            url = f"https://crates.io/crates/{package['name']}/{package['version']}"
        else:
            url = "https://github.com/paradoxicalx/Gema-Terminal (vendor)"
        lines.append(f"{name}: {package['license'] or 'see below'}, {url}")
        for text in found[package["id"]]:
            users.setdefault(" ".join(text.split()), (text, []))[1].append(name)
    if any(p["name"] == "sctk-adwaita" for p in packages):
        lines.append("Cantarell font: OFL-1.1, https://gitlab.gnome.org/GNOME/cantarell-fonts")
        users["Cantarell"] = (cantarell_text(), ["Cantarell font, part of sctk-adwaita"])
    for text, names in users.values():
        lines += ["", LINE, "Used by: " + ", ".join(dict.fromkeys(names)), LINE, "", text]
    return "\n".join(lines) + "\n"


def main():
    text = render()
    if "--check" not in sys.argv[1:]:
        OUTPUT.write_text(text, encoding="utf-8", newline="\n")
    elif not OUTPUT.exists() or OUTPUT.read_text(encoding="utf-8") != text:
        sys.exit("THIRD-PARTY-LICENSES.txt is out of date. Run packaging/third-party-licenses.py")


main()
