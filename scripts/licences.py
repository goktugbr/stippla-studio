"""Collects the licence texts of everything inside Stippla Studio into ui/licences.

Usage: python scripts/licences.py <metadata.json> <rust documentation folder> <NSIS folder>
  metadata.json: cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc
  rust documentation folder: <rustc --print sysroot>/share/doc/rust
The pages are part of the program (Settings > Open-source licences); the setup file also installs them as text files.
"""
import html
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "ui" / "licences"
LINE = "\n\n" + "-" * 72 + "\n\n"
NAMES = ("LICEN", "COPYING", "NOTICE", "UNLICENSE")
# Packages that ship without a licence file: a standard text, with the authors they name.
WITHOUT_FILE = {
    "webview2-com": "MIT", "webview2-com-sys": "MIT", "webview2-com-macros": "MIT",
    "selectors": "MPL-2.0", "alloc-stdlib": "BSD-3-Clause",
}


def read(path):
    return path.read_text(encoding="utf-8-sig", errors="replace").replace("\r\n", "\n").strip()


def shipped(meta):
    """Packages that end up in the program: normal dependencies only, no build or test tools."""
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    packages = {p["id"]: p for p in meta["packages"]}
    root, seen, todo = meta["resolve"]["root"], set(), [meta["resolve"]["root"]]
    while todo:
        item = todo.pop()
        if item in seen:
            continue
        seen.add(item)
        todo += [d["pkg"] for d in nodes[item]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
    return sorted((packages[i] for i in seen - {root}), key=lambda p: (p["name"], p["version"]))


def licence_files(package):
    folder = Path(package["manifest_path"]).parent
    return sorted(f for f in folder.iterdir() if f.is_file() and f.name.upper().startswith(NAMES))


def main():
    meta = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8-sig"))
    rust, nsis = Path(sys.argv[2]), Path(sys.argv[3])
    packages = shipped(meta)
    texts, standard, listing = {}, {}, []

    def add(text, who):
        # The same text appears only once, with everything that uses it.
        key = re.sub(r"\s+", " ", text)
        texts.setdefault(key, (text, []))[1].append(who)

    for p in packages:
        for f in licence_files(p):
            if "MPL" in f.name.upper() or "Mozilla Public License" in read(f)[:200]:
                standard["MPL-2.0"] = read(f)
    standard["MIT"] = read(rust / "licenses" / "MIT.txt")
    for p in packages:
        who = f"{p['name']} {p['version']}"
        listing.append(f"{who} - {p['license']} - {p['repository'] or 'https://crates.io/crates/' + p['name']}")
        files = licence_files(p)
        for f in files:
            add(read(f), who)
        if not files:
            kind = WITHOUT_FILE[p["name"]]
            if kind == "BSD-3-Clause":
                source = next(q for q in packages if q["name"] == "alloc-no-stdlib")
                text = read(next(f for f in licence_files(source)))
            else:
                text = standard[kind]
            add(text, f"{who} ({', '.join(p['authors']) or p['repository']})")
    add(read(ROOT / "licences" / "webview2-loader.txt"), "WebView2 loader")
    add(read(nsis / "COPYING"), "NSIS (the setup program)")
    page = (rust / "COPYRIGHT-library.html").read_text(encoding="utf-8")
    for text in dict.fromkeys(re.findall(r"<pre[^>]*>(.*?)</pre>", page, re.S)):
        add(html.unescape(text).strip(), "Rust standard library and its parts")

    OUT.mkdir(parents=True, exist_ok=True)
    head = "Stippla Studio uses these open source libraries. Their licence texts follow.\n\n" + "\n".join(listing)
    head += "\nRust standard library - MIT OR Apache-2.0 - https://www.rust-lang.org\nWebView2 loader - BSD-3-Clause\nNSIS - zlib/libpng - https://nsis.sourceforge.io"
    blocks = ["Used by: " + ", ".join(dict.fromkeys(who)) + "\n\n" + text for text, who in texts.values()]

    def save(name, text):
        # No personal path may slip in from a package.
        assert not re.search(r"[A-Z]:\\Users\\", text), name
        (OUT / name).write_text(text.strip() + "\n", encoding="utf-8", newline="\n")

    save("libraries.txt", LINE.join([head] + blocks))
    save("studio.txt", read(ROOT / "LICENSE"))
    # Bütün uygulamalarla ortak dosya: baytı baytına aynı kalmalı.
    (OUT / "icons.txt").write_bytes((ROOT / "licences" / "icons.txt").read_bytes())
    save("logo-font.txt", read(ROOT / "scripts" / "fonts" / "OFL.txt"))
    print(f"{len(packages)} libraries, {len(texts)} texts, {sum(f.stat().st_size for f in OUT.iterdir())} bytes")


if __name__ == "__main__":
    main()
