# Clyde website

A small static site for Clyde: what it does, its features and commands, how to set it up, what can't be ported from Discord, and what data it keeps. No framework, no web fonts, no cookies and no tracking.

## Layout

```text
site/
  public/                 the deployable site (built HTML plus assets)
    assets/
      style.css           the only stylesheet; light and dark mode
      logo.svg            the logo
      favicon.svg         the browser tab icon (same mark as the logo)
      apple-touch-icon.png  180×180 home-screen icon
      og.png              1200×630 link-preview image
    _headers              Cloudflare Pages response headers (strict CSP)
    *.html                built pages; don't edit these by hand
  source/
    build.py              wraps each page in the shared header and footer
    pages/*.html          page bodies: edit these
    og.svg                source for og.png
```

## Editing

Edit a page in `source/pages/`, then rebuild:

```sh
python3 site/source/build.py
```

Each page file starts with a `title:` line and a `description:` line, then a blank line, then the page's HTML. The build adds the shared `<head>`, navigation and footer, and writes the page to `public/`. It needs only Python 3.9 or later, with no packages. To add a page, create it in `source/pages/` and add it to `NAV` in `build.py`.

Commit the rebuilt files in `public/` with your change, so the deploy needs no build step.

Facts on the site come from the main README, `docs/carl-parity.md` and the source code. When a command or flag changes in `src/bin/clyde.rs`, update `source/pages/commands.html` to match.

## Assets

- `logo.svg` and `favicon.svg` are hand-written SVG. The mark is the River Clyde: a river winding through an indigo `#4338ca` square and widening towards the sea.
- `apple-touch-icon.png` is rendered from the logo:

  ```sh
  rsvg-convert -w 180 -h 180 site/public/assets/logo.svg -o site/public/assets/apple-touch-icon.png
  ```

- `og.png` is rendered from `source/og.svg`:

  ```sh
  rsvg-convert -w 1200 -h 630 site/source/og.svg -o site/public/assets/og.png
  ```

`rsvg-convert` comes with librsvg (`brew install librsvg`).

The site lives at https://clyde.croft.click, which is the default for link-preview URLs. To build for another address:

```sh
CLYDE_SITE_URL=https://your-domain.example python3 site/source/build.py
```

## Deploying

The site is plain files, so any static host works. Cloudflare Pages is the suggested host:

1. In Cloudflare Pages, create a project from this GitHub repository.
2. Set the build command to `python3 site/source/build.py` (or leave it empty, since the built files are committed) and the output directory to `site/public`.
3. Add the custom domain `clyde.croft.click` in the project's settings.

Cloudflare Pages serves `404.html` for missing pages and applies `_headers` automatically. On another host, serve `site/public/` and set the same headers there.

## Checks before publishing

- Every internal link and anchor resolves, and every image has alt text.
- Colour contrast meets WCAG AA in both themes: the lowest pair is muted text on a card, at 7.4:1.
- Pages work at 360 px wide; tables stack below 560 px.
