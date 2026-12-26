#!/usr/bin/env python3
"""Writes the licences of the Rust crates that are inside the program, as those licences ask. `bundle.sh` runs it."""
import collections
import json
import os
import subprocess

os.chdir(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))


def cargo(*args):
    return subprocess.run(["cargo", *args, "--locked"], check=True, capture_output=True, text=True).stdout


# What this computer builds, without what only builds or tests it.
tree = cargo("tree", "--workspace", "--edges", "normal", "--prefix", "none", "--format", "{p}")
inside = {tuple(line.split()[:2]) for line in tree.splitlines() if line}
packages = json.loads(cargo("metadata", "--format-version", "1"))["packages"]
packages = [p for p in packages if p["source"] and (p["name"], "v" + p["version"]) in inside]

STARTS = ("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE")
texts, alone = collections.defaultdict(list), []
for package in packages:
    folder = os.path.dirname(package["manifest_path"])
    files = sorted(name for name in os.listdir(folder) if name.upper().startswith(STARTS))
    files = [os.path.join(folder, name) for name in files if os.path.isfile(os.path.join(folder, name))]
    for name in files:
        with open(name, encoding="utf-8", errors="replace") as file:
            texts["\n".join(line.rstrip() for line in file.read().strip().splitlines())].append(package)
    if not files:
        alone.append(package)


def about(package):
    where = package["repository"] or "https://crates.io/crates/" + package["name"]
    return f"{package['name']} {package['version']} ({package['license']}) {where}"


line = "=" * 100
print(f"The {len(packages)} Rust crates inside Clarim, with the texts of their licences. The source of each one is at its address.\n")
if alone:
    print(f"{line}\nThese came without a text of their own. The licence each one names is below, or among the others.\n")
    for package in alone:
        print(about(package))
        if package["authors"]:
            print("    Copyright (c) " + ", ".join(author.split(" <")[0] for author in package["authors"]))
    with open("licenses/MIT.txt", encoding="utf-8") as file:
        print("\n" + file.read().strip())
for text, owners in sorted(texts.items(), key=lambda item: about(item[1][0]).lower()):
    print(f"\n{line}")
    print("\n".join(sorted({about(package) for package in owners})))
    print(f"\n{text}")
