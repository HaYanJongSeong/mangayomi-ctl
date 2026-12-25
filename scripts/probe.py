#!/usr/bin/env python3
"""Probe candidate Mangayomi sites (HTML only, stdlib-only).

Reads a live-sites JSON list (e.g. live.json written by the bulk-extension
pipeline) or explicit URLs, fetches each home page, saves the HTML, and records
what an extension author needs: HTTP status/error, <title>, generator, form
actions, input names, script URLs, CMS hints (WordPress/GNUBoard/XE), m3u8
mentions, and quoted `/api/...` candidates.

Usage:
  python3 scripts/probe.py --live live.json --out probe-out --json probe.json
  python3 scripts/probe.py https://example.com [more URLs...]
  python3 scripts/probe.py --live live.json --out probe-out   # JSON on stdout
"""

from __future__ import annotations

import argparse
import html as html_lib
import json
import os
import re
import sys
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

UA = (
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 "
    "(KHTML, like Gecko) Chrome/124.0 Safari/537.36"
)

TITLE_RE = re.compile(r"<title[^>]*>(.*?)</title>", re.I | re.S)
META_RE = re.compile(r"<meta\b[^>]*>", re.I)
ATTR_RE = re.compile(r"""([a-zA-Z_:][-a-zA-Z0-9_:.]*)\s*=\s*(["'])(.*?)\2""", re.S)
FORM_RE = re.compile(r"<form\b[^>]*>", re.I)
INPUT_RE = re.compile(r"<input\b[^>]*>", re.I)
SCRIPT_RE = re.compile(r"<script\b[^>]*>", re.I)
API_RE = re.compile(r"""["'`](/api/[^"'`<>\s)]*)""")


def _attrs(tag: str) -> dict[str, str]:
    out: dict[str, str] = {}
    for name, _quote, value in ATTR_RE.findall(tag):
        out.setdefault(name.lower(), html_lib.unescape(value))
    return out


def _meta_generator(page: str) -> str:
    for tag in META_RE.findall(page):
        attrs = _attrs(tag)
        if attrs.get("name", "").lower() == "generator":
            return attrs.get("content", "").strip()
    return ""


def _unique(items: list[str]) -> list[str]:
    seen: set[str] = set()
    out: list[str] = []
    for item in items:
        if item and item not in seen:
            seen.add(item)
            out.append(item)
    return out


def extract(page: str) -> dict[str, object]:
    title_match = TITLE_RE.search(page)
    title = title_match.group(1).strip()[:200] if title_match else ""
    forms = []
    for tag in FORM_RE.findall(page):
        action = _attrs(tag).get("action")
        if action:
            forms.append(action)
    inputs = []
    for tag in INPUT_RE.findall(page):
        name = _attrs(tag).get("name")
        if name:
            inputs.append(name)
    scripts = []
    for tag in SCRIPT_RE.findall(page):
        src = _attrs(tag).get("src")
        if src:
            scripts.append(src)
    api: list[str] = []
    for match in API_RE.finditer(page):
        value = match.group(1).rstrip("\\")
        if value and value not in api:
            api.append(value)
    lower = page.lower()
    return {
        "title": title,
        "gen": _meta_generator(page),
        "forms": forms,
        "inputs": _unique(inputs),
        "scripts": _unique(scripts),
        "wp": ("wp-content" in lower) or ("wp-includes" in lower) or ("wp-json" in lower),
        "gnu": ("gnuboard" in lower) or ("/bbs/board.php" in lower) or ("g5_" in lower),
        "xe": ("xe.min.css" in lower) or ("/xe/" in lower) or ("xpressengine" in lower),
        "m3u8": ".m3u8" in lower,
        "api": api,
    }


def fetch(url: str, timeout: float) -> tuple[int | None, str | None, str, str]:
    """Returns (status, error, body, final_url)."""
    request = urllib.request.Request(
        url,
        headers={
            "User-Agent": UA,
            "Accept": "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            "Accept-Language": "ko,en;q=0.8",
        },
    )
    try:
        with urllib.request.urlopen(request, timeout=timeout) as resp:
            raw = resp.read()
            charset = resp.headers.get_content_charset() or "utf-8"
            body = raw.decode(charset, errors="replace")
            return resp.status, None, body, resp.geturl()
    except urllib.error.HTTPError as exc:
        raw = exc.read() if exc.fp is not None else b""
        charset = exc.headers.get_content_charset() if exc.headers else None
        body = raw.decode(charset or "utf-8", errors="replace")
        return exc.code, None, body, url
    except Exception as exc:  # noqa: BLE001 - recorded per-sites, never fatal
        return None, f"{type(exc).__name__}: {exc}", "", url


def load_live(path: Path) -> list[dict[str, object]]:
    data = json.loads(path.read_text(encoding="utf-8"))
    if isinstance(data, dict):
        for key in ("live", "sites", "items"):
            if isinstance(data.get(key), list):
                data = data[key]
                break
    if not isinstance(data, list):
        raise SystemExit(f"{path}: expected a JSON list of sites")
    sites: list[dict[str, object]] = []
    for entry in data:
        if not isinstance(entry, dict):
            continue
        url = entry.get("final") or entry.get("url")
        if not url and isinstance(entry.get("urls"), list) and entry["urls"]:
            url = entry["urls"][0]
        if not url:
            continue
        sites.append(
            {
                "name": str(entry.get("name") or urllib.parse.urlparse(str(url)).netloc),
                "itemType": entry.get("itemType", 0),
                "final": str(url),
            }
        )
    return sites


def safe_name(name: str) -> str:
    cleaned = re.sub(r"[^\w.\-]+", "_", name, flags=re.UNICODE).strip("._")
    return cleaned or "site"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("urls", nargs="*", help="URLs to probe directly")
    parser.add_argument("--live", type=Path, help="live.json list ({name,itemType,final})")
    parser.add_argument("--out", type=Path, default=Path("probe-out"), help="HTML output dir")
    parser.add_argument("--json", type=Path, help="write results JSON here (default stdout)")
    parser.add_argument("--timeout", type=float, default=15.0, help="per-request seconds")
    args = parser.parse_args(argv)

    sites: list[dict[str, object]] = []
    if args.live:
        sites.extend(load_live(args.live))
    for url in args.urls:
        netloc = urllib.parse.urlparse(url).netloc or url
        sites.append({"name": netloc, "itemType": 0, "final": url})
    if not sites:
        parser.error("give --live FILE or at least one URL")

    html_dir = args.out / "html"
    html_dir.mkdir(parents=True, exist_ok=True)
    results: list[dict[str, object]] = []
    ok = 0
    for site in sites:
        name = str(site["name"])
        url = str(site["final"])
        status, error, body, final_url = fetch(url, args.timeout)
        record: dict[str, object] = {
            "name": name,
            "itemType": site.get("itemType", 0),
            "final": url,
            "status": status,
            "error": error,
        }
        if error is None:
            file_path = html_dir / f"{safe_name(name)}.html"
            file_path.write_text(body, encoding="utf-8")
            record.update(
                {
                    "url": final_url,
                    "len": len(body.encode("utf-8")),
                    "file": str(file_path),
                }
            )
            record.update(extract(body))
            ok += 1
        results.append(record)
        print(
            f"[{status if status is not None else 'ERR'}] {name} {url}"
            + (f" ({error[:80]})" if error else f" api={len(record.get('api', []))}"),
            file=sys.stderr,
        )

    payload = json.dumps(results, ensure_ascii=False, indent=1)
    if args.json:
        args.json.write_text(payload + "\n", encoding="utf-8")
        print(f"wrote {args.json} ({len(results)} sites, {ok} fetched)", file=sys.stderr)
    else:
        print(payload)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
