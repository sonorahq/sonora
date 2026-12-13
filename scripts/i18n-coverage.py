#!/usr/bin/env python3
"""Report how much of the en-US strings each locale translates.

With no arguments it rewrites the translation table in README.md. With locale ids, such as
`scripts/i18n-coverage.py ko ru`, it lists the keys each of those locales still lacks and the
keys it keeps that en-US no longer has, grouped by .ftl file with a count per file.
"""

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LANGUAGES = ROOT / "crates/i18n/src/language.rs"
LOCALES = ROOT / "assets/i18n"
README = ROOT / "README.md"

START = "<!-- i18n:start -->"
END = "<!-- i18n:end -->"

SOURCE = "en-US"
ARM = re.compile(r"Self::(\w+) => \"([^\"]+)\",")


def shipped():
    source = LANGUAGES.read_text(encoding="utf-8")
    blocks = {}
    for name in ("id", "label"):
        match = re.search(
            rf"fn {name}\(self\) -> &'static str \{{(.*?)\n    \}}", source, re.S
        )
        if not match:
            sys.exit(f"cannot find Language::{name} in {LANGUAGES}")
        blocks[name] = dict(ARM.findall(match.group(1)))

    ids, labels = blocks["id"], blocks["label"]
    missing = set(ids) - set(labels)
    if missing:
        sys.exit(f"Language::label is missing {sorted(missing)}")

    return [(ids[variant], labels[variant]) for variant in ids]


def keys(locale):
    """Map every message id in a locale to the .ftl file that defines it, skipping terms."""
    folder = LOCALES / locale
    if not folder.is_dir():
        sys.exit(f"cannot find {folder}")

    found = {}
    for path in sorted(folder.glob("*.ftl")):
        for line in path.read_text(encoding="utf-8").splitlines():
            if not line or line[0] in " #.*[" or " =" not in line:
                continue
            key = line.split(" =", 1)[0]
            if key and not key.startswith("-"):
                found[key] = path.name
    return found


def table():
    source = keys(SOURCE)
    total = len(source)
    rows = ["| Language | Translated | Coverage |", "| --- | --- | --- |"]

    for locale, label in shipped():
        done = len(source.keys() & keys(locale).keys())
        share = round(done * 100 / total) if total else 0
        rows.append(f"| {label} (`{locale}`) | {done}/{total} | {share}% |")

    return "\n".join(rows)


def report(keys_by_file, heading):
    """Print a heading and the given keys grouped under the file each one lives in."""
    print(heading)
    files = {}
    for key, name in keys_by_file.items():
        files.setdefault(name, []).append(key)
    for name in sorted(files):
        print(f"\n{name} ({len(files[name])})")
        for key in sorted(files[name]):
            print(f"  {key}")


def check(locale):
    """Print what a locale lacks next to en-US and what it keeps that en-US dropped."""
    source = keys(SOURCE)
    target = keys(locale)
    missing = {key: source[key] for key in source.keys() - target.keys()}
    stale = {key: target[key] for key in target.keys() - source.keys()}
    done = len(source) - len(missing)
    share = round(done * 100 / len(source)) if source else 0
    print(
        f"{locale}: {done}/{len(source)} translated ({share}%), "
        f"{len(missing)} missing, {len(stale)} stale"
    )

    if missing:
        print()
        report(missing, f"missing in {locale} ({len(missing)})")
    if stale:
        print()
        report(stale, f"in {locale} but no longer in {SOURCE} ({len(stale)})")


def refresh_readme():
    readme = README.read_text(encoding="utf-8")
    if START not in readme or END not in readme:
        sys.exit(f"{README} has no {START} … {END} block")

    head, rest = readme.split(START, 1)
    _, tail = rest.split(END, 1)
    README.write_text(f"{head}{START}\n\n{table()}\n\n{END}{tail}", encoding="utf-8")
    print(table())


def main():
    locales = sys.argv[1:]
    if not locales:
        refresh_readme()
        return
    for index, locale in enumerate(locales):
        if index:
            print()
        check(locale)


if __name__ == "__main__":
    main()
