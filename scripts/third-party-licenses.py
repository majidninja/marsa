#!/usr/bin/env python3
"""Write THIRD-PARTY-LICENSES.txt: the licenses of everything built into Wharfterm.

Run it after changing dependencies. `--check` only reports whether the file is
up to date (CI does this). Texts come from the crates' own sources; a crate
published without one gets the standard text of its license and its authors.
"""

import collections
import json
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "THIRD-PARTY-LICENSES.txt"
TARGETS = [
    "x86_64-unknown-linux-gnu",
    "x86_64-pc-windows-msvc",
    "x86_64-apple-darwin",
    "aarch64-apple-darwin",
]
NAME = re.compile(r"licen[sc]e|copying|copyright|notice|^ofl|^ufl", re.I)
SKIP_SUFFIX = (".rs", ".c", ".h", ".py", ".go", ".a", ".html", ".toml", ".json")
SKIP_DIRS = {"tests", "test", "examples", "benches", "target", ".git"}

MIT = """Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE."""
CC0 = """Dedicated to the public domain by its authors under CC0 1.0 Universal:
https://creativecommons.org/publicdomain/zero/1.0/legalcode"""
# Fonts inside a crate whose license files do not mention them.
PHOSPHOR = f"MIT License\n\nCopyright (c) 2020-2021 Phosphor Icons\n\n{MIT}"
# How the standard texts are recognised in the crates that do include them.
STANDARD = {
    "Apache-2.0": ("Apache License", "END OF TERMS AND CONDITIONS"),
    "BSL-1.0": ("Boost Software License - Version 1.0", "DEALINGS IN THE SOFTWARE"),
}


def cargo(*args):
    return subprocess.run(
        ["cargo", *args], cwd=ROOT, check=True, stdout=subprocess.PIPE, encoding="utf-8"
    ).stdout


def clean(text):
    lines = [line.rstrip() for line in text.replace("\r\n", "\n").split("\n")]
    return "\n".join(lines).strip("\n\f\ufeff")


def license_files(folder):
    found = []
    for base, dirs, files in os.walk(folder):
        dirs[:] = sorted(d for d in dirs if d not in SKIP_DIRS)
        for name in sorted(files):
            if NAME.search(name) and not name.lower().endswith(SKIP_SUFFIX):
                text = clean((Path(base) / name).read_text("utf-8", "replace"))
                if len(text) > 100:  # not a link that was packed as a path
                    found.append((base == str(folder), text))
    return found


def main():
    shipped = set()
    for target in TARGETS:
        tree = cargo("tree", "--locked", "-p", "wharfterm", "-e", "normal",
                     "--target", target, "--prefix", "none", "-f", "{p}")
        shipped |= {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
    everything = json.loads(cargo("metadata", "--locked", "--format-version", "1"))["packages"]
    third = [p for p in everything if p["source"]]
    packages = sorted(
        (p for p in third if (p["name"], "v" + p["version"]) in shipped),
        key=lambda p: (p["name"], p["version"]),
    )

    files = {p["id"]: license_files(Path(p["manifest_path"]).parent) for p in packages}
    standard = {}
    for texts in files.values():
        for _, text in texts:
            for spdx, (start, end) in STANDARD.items():
                if text.lstrip().startswith(start) and end in text:
                    best = standard.get(spdx)
                    standard[spdx] = min(text, best or text, key=lambda t: (len(t), t))

    users = collections.defaultdict(list)
    for p in packages:
        label = f"{p['name']} {p['version']}"
        texts = [text for _, text in files[p["id"]]]
        if not any(top for top, _ in files[p["id"]]):
            expression = p["license"] or ""
            authors = ", ".join(re.sub(r"\s*<.*", "", a) for a in p["authors"])
            choice = next((s for s in STANDARD if s in expression and s in standard), None)
            if choice:
                texts.append(standard[choice])
            elif "MIT" in expression:
                holder = authors or f"the {p['name']} authors"
                texts.append(f"MIT License\n\nCopyright (c) {holder}\n\n{MIT}")
            elif "CC0-1.0" in expression:
                texts.append(CC0)
            else:
                sys.exit(f"{label} ({expression}): no license text; add one to this script")
        if p["name"] == "egui-phosphor":
            texts.append(PHOSPHOR)
        for text in texts:
            if label not in users[text]:
                users[text].append(label)

    rule = "=" * 78
    out = [
        "Third-party software in Wharfterm",
        "",
        "Wharfterm itself is licensed under the GNU GPL, version 3 or later (see LICENSE).",
        "It is built with the libraries and fonts below, under their own licenses.",
        "It also contains the Rust standard library, Copyright (c) The Rust Project",
        "Contributors, used under the Apache License 2.0, whose text is below.",
        "Made by scripts/third-party-licenses.py; do not edit by hand.",
        "",
        rule,
        "",
    ]
    for p in packages:
        out.append(f"{p['name']} {p['version']}: {p['license'] or 'see its text below'}")
        if p["repository"]:
            out.append(f"    {p['repository']}")
    for text, labels in sorted(users.items(), key=lambda item: item[1]):
        out += ["", rule, "Used by: " + ", ".join(labels), rule, "", text]
    result = "\n".join(out) + "\n"

    if "--check" in sys.argv[1:]:
        if not OUT.exists() or OUT.read_text("utf-8") != result:
            sys.exit(f"{OUT.name} is out of date: run scripts/third-party-licenses.py")
        print(f"{OUT.name} is up to date")
        return
    with open(OUT, "w", encoding="utf-8", newline="\n") as file:
        file.write(result)
    print(f"{len(packages)} packages, {len(users)} different texts, {len(result) // 1024} KiB")


if __name__ == "__main__":
    main()
