"""Puts the website together: the manual (docs/penumbra.html) as index.html, the pictures it
shows, and its links to other files of the repository pointed at GitHub.

Usage: python .github/pages.py OUT_DIR (run in the root of the repository)
"""

import re
import shutil
import sys
from pathlib import Path, PurePosixPath

REPO = "https://github.com/alexanderalber/penumbra"
NOTE = (
    f'<p>This page describes the current state of the <a href="{REPO}">repository</a>. '
    f'It can be newer than the <a href="{REPO}/releases/latest">latest release</a>, '
    "which contains its own manual.</p>\n"
)


def main() -> None:
    out = Path(sys.argv[1])
    page = Path("docs/penumbra.html").read_text(encoding="utf-8")
    missing = []

    def in_repo(target: str) -> str:
        """The path from the root of the repository, for a path relative to docs/."""
        parts = []
        for part in PurePosixPath("docs", target).parts:
            if part == "..":
                parts.pop()
            else:
                parts.append(part)
        return "/".join(parts)

    def rewrite(m: re.Match) -> str:
        attribute, target = m[1], m[2]
        if re.match(r"[a-z][a-z0-9+.-]*:|#", target):
            return m[0]
        path, _, fragment = target.partition("#")
        fragment = f"#{fragment}" if fragment else ""
        if path == "penumbra.html":
            return f'{attribute}="{fragment or "./"}"'
        file = in_repo(path)
        if not Path(file).exists():
            missing.append(target)
            return m[0]
        if attribute == "src":
            (out / file).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(file, out / file)
            return f'src="{file}"'
        kind = "tree" if Path(file).is_dir() else "blob"
        return f'{attribute}="{REPO}/{kind}/main/{file}{fragment}"'

    out.mkdir(parents=True, exist_ok=True)
    # Only inside tags: the text of the manual shows HTML too, but with its quotes escaped.
    page = re.sub(r'(?<=\s)(src|href)="([^"]*)"', rewrite, page)
    if missing:
        sys.exit(f"docs/penumbra.html names files that do not exist: {', '.join(missing)}")
    if page.count("<main>") != 1:
        sys.exit("docs/penumbra.html has no single <main> to put the note in")
    page = page.replace("<main>", "<main>\n" + NOTE, 1)
    (out / "index.html").write_text(page, encoding="utf-8", newline="\n")
    print(f"{sum(1 for f in out.rglob('*') if f.is_file())} files in {out}")


main()
