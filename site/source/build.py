#!/usr/bin/env python3
"""Builds the Clyde site: wraps each page in source/pages/ with the shared shell and writes it to public/.

Standard library only. Run from anywhere: python3 site/source/build.py
Each page file starts with two header lines, then a blank line, then the page's HTML body:

    title: Page title
    description: One sentence for search results and link previews.
"""

import os
from html import escape
from pathlib import Path

SITE = Path(__file__).resolve().parent.parent
PAGES = SITE / "source" / "pages"
OUT = SITE / "public"

REPO = "https://github.com/ewanc26/clyde"
# Set to the live origin (for example https://clyde.example) so link previews get an absolute image URL.
SITE_URL = os.environ.get("CLYDE_SITE_URL", "https://clyde.croft.click").rstrip("/")

# (file, nav label). Order is the nav order.
NAV = [
    ("index.html", "Home"),
    ("features.html", "Features"),
    ("commands.html", "Commands"),
    ("setup.html", "Setup"),
    ("not-portable.html", "Not portable"),
    ("privacy.html", "Privacy"),
]

SHELL = """<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{full_title}</title>
<meta name="description" content="{description}">
<meta name="color-scheme" content="light dark">
<link rel="icon" href="assets/favicon.svg" type="image/svg+xml">
<link rel="apple-touch-icon" href="assets/apple-touch-icon.png">
<link rel="stylesheet" href="assets/style.css">
<meta property="og:type" content="website">
<meta property="og:title" content="{full_title}">
<meta property="og:description" content="{description}">
<meta property="og:image" content="{og_image}">
<meta property="og:image:width" content="1200">
<meta property="og:image:height" content="630">
<meta property="og:image:alt" content="The Clyde logo, a river winding to the sea, beside the words: Clyde, a general-purpose bot for Colibri Social.">
<meta name="twitter:card" content="summary_large_image">
</head>
<body>
<a class="skip" href="#main">Skip to content</a>
<header class="site-header">
  <div class="wrap">
    <a class="brand" href="index.html"><img src="assets/logo.svg" alt="" width="36" height="36">Clyde</a>
    <nav class="site-nav" aria-label="Main">
      <ul>
{nav}
      </ul>
    </nav>
  </div>
</header>
<main id="main">
  <div class="wrap">
{body}
  </div>
</main>
<footer class="site-footer">
  <div class="wrap">
    <span>Clyde is open source under the <a href="{repo}/blob/main/LICENSE">AGPL-3.0 licence</a>.</span>
    <a href="{repo}">Source on GitHub</a>
    <a href="{repo}/issues">Issues</a>
    <span>No cookies, no tracking.</span>
  </div>
</footer>
</body>
</html>
"""


def read_page(path: Path) -> tuple[dict[str, str], str]:
    header, _, body = path.read_text(encoding="utf-8").partition("\n\n")
    meta = {}
    for line in header.splitlines():
        key, _, value = line.partition(":")
        meta[key.strip()] = value.strip()
    if "title" not in meta or "description" not in meta:
        raise SystemExit(f"{path.name}: needs title and description header lines")
    return meta, body.strip("\n")


def nav_html(current: str) -> str:
    items = []
    for file, label in NAV:
        here = ' aria-current="page"' if file == current else ""
        items.append(f'        <li><a href="{file}"{here}>{label}</a></li>')
    return "\n".join(items)


def main() -> None:
    files = {f for f, _ in NAV} | {"404.html"}
    for path in sorted(PAGES.glob("*.html")):
        if path.name not in files:
            raise SystemExit(f"{path.name} is not in NAV or 404.html; add it to NAV")
        meta, body = read_page(path)
        full_title = "Clyde" if path.name == "index.html" else f"{meta['title']} · Clyde"
        html = SHELL.format(
            full_title=escape(full_title),
            description=escape(meta["description"]),
            nav=nav_html(path.name),
            body=body,  # not re-indented, so <pre> blocks keep their exact text
            repo=REPO,
            og_image=f"{SITE_URL}/assets/og.png" if SITE_URL else "assets/og.png",
        )
        (OUT / path.name).write_text(html, encoding="utf-8")
        print(f"built public/{path.name}")


if __name__ == "__main__":
    main()
