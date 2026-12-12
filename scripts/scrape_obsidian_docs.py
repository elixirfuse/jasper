#!/usr/bin/env python3
"""Scrape the Obsidian developer docs (docs.obsidian.md) into local markdown.

docs.obsidian.md is an Obsidian Publish site. Every page's HTML exposes:
  - window.siteInfo.uid            -> site id used by the publish backend
  - a /cache/<uid> JSON document   -> every path on the site with its headings
  - /access/<uid>/<path>.md        -> the RAW MARKDOWN for any page

This scraper walks the cache, downloads the selected sections as .md files,
and generates an index.json (+ INDEX.md) for fast local lookup.

Usage:
  python3 scripts/scrape_obsidian_docs.py                # scrape defaults
  python3 scripts/scrape_obsidian_docs.py --skip-existing # resume an interrupted run
  python3 scripts/scrape_obsidian_docs.py --out DIR       # custom output dir
  python3 scripts/scrape_obsidian_docs.py --sections typescript-api manifest

Default output: .agents/skills/obsidian-api/docs/ (the obsidian-api skill's data).
"""

from __future__ import annotations

import argparse
import json
import re
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from concurrent.futures import ThreadPoolExecutor, as_completed
from datetime import datetime, timezone
from pathlib import Path

DOCS_BASE = "https://docs.obsidian.md"
PUBLISH_BASE = "https://publish-01.obsidian.md"
UA = "docs-scraper/1.0"

# cache-prefix -> output subdir ("" = output root). Extend as needed.
SECTIONS = {
    "typescript-api": ("Reference/TypeScript API/", "typescript-api"),
    "plugins": ("Plugins/", "plugins"),
    "css": ("Reference/CSS variables/", "css"),
    "manifest": ("Reference/Manifest.md", ""),
    "versions": ("Reference/Versions.md", ""),
}

# Characters Windows forbids in filenames (we never emit these from Publish
# today, but a synced/renamed vault path could).
_WIN_UNSAFE = re.compile(r'[<>:"|?*\x00-\x1f]')

RETRYABLE = (urllib.error.URLError, urllib.error.HTTPError, TimeoutError, OSError)


def http_get(url: str, timeout: float = 30.0) -> tuple[int, bytes]:
    req = urllib.request.Request(url, headers={"User-Agent": UA})
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return resp.status, resp.read()


def get_with_retry(url: str, attempts: int = 4) -> bytes:
    last: Exception | None = None
    for i in range(attempts):
        try:
            _, body = http_get(url)
            return body
        except urllib.error.HTTPError as e:
            if e.code in (403, 404):
                raise  # permanent — don't hammer
            last = e
        except RETRYABLE as e:
            last = e
        time.sleep(1.5 * (i + 1))
    raise RuntimeError(f"failed after {attempts} attempts: {url}") from last


def resolve_site_uid() -> str:
    """Fetch any docs page and pull the publish uid out of window.siteInfo."""
    body = get_with_retry(DOCS_BASE + "/")
    m = re.search(rb'"uid"\s*:\s*"([0-9a-f]{32})"', body)
    if not m:
        raise RuntimeError("could not find publish site uid on docs.obsidian.md")
    return m.group(1).decode()


def select_pages(cache: dict[str, object]) -> dict[str, str]:
    """Map cache path -> output-relative file path for the chosen sections."""
    pages: dict[str, str] = {}
    for name in SECTION_ARGS:
        prefix, subdir = SECTIONS[name]
        if prefix.endswith(".md"):
            src = prefix
            pages[src] = (subdir + "/" if subdir else "") + Path(src).name
            continue
        for key in cache:
            if not key.endswith(".md") or not key.startswith(prefix):
                continue
            rel = key[len(prefix):]
            out = f"{subdir}/{rel}" if subdir else rel
            pages[key] = out
    return pages


def sanitize_component(part: str) -> str:
    return _WIN_UNSAFE.sub("-", part).strip() or "-"


def unique_path(out: str, used: set[str]) -> str:
    parts = [sanitize_component(p) for p in out.split("/")]
    candidate = "/".join(parts)
    if candidate not in used:
        used.add(candidate)
        return candidate
    stem, suffix = candidate.rsplit(".", 1) if "." in parts[-1] else (candidate, "md")
    n = 2
    while f"{stem}-{n}.{suffix}" in used:
        n += 1
    final = f"{stem}-{n}.{suffix}"
    used.add(final)
    return final


def fetch_page(uid: str, src: str, out: str, out_root: Path, skip_existing: bool):
    dest = out_root / out
    if skip_existing and dest.exists() and dest.stat().st_size > 0:
        return src, out, "skipped", None
    quoted = urllib.parse.quote(src)
    url = f"{PUBLISH_BASE}/access/{uid}/{quoted}"
    body = get_with_retry(url)
    text = body.decode("utf-8", errors="replace")
    if text.lstrip().startswith("## Not Found"):
        return src, out, "not-found", None
    dest.parent.mkdir(parents=True, exist_ok=True)
    dest.write_text(text, encoding="utf-8")
    return src, out, "ok", len(text)


def public_url(src: str) -> str:
    """Best-effort public URL for a cache path (spaces -> +, like the site)."""
    page = src[: -len(".md")]
    return DOCS_BASE + "/" + urllib.parse.quote(page.replace(" ", "+"))


def build_index(uid: str, cache, pages: dict[str, str], out_root: Path) -> None:
    entries = []
    for src, out in sorted(pages.items()):
        info = cache.get(src) or {}
        entries.append(
            {
                "source_path": src,
                "file": out,
                "url": public_url(src),
                "title": Path(src).stem,
                "headings": [
                    {"text": h.get("heading", ""), "level": h.get("level", 1)}
                    for h in info.get("headings", [])
                ],
            }
        )
    index = {
        "scraped_at": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "source_site": DOCS_BASE,
        "site_uid": uid,
        "sections": {k: SECTIONS[k] for k in SECTION_ARGS},
        "page_count": len(entries),
        "pages": entries,
    }
    (out_root / "index.json").write_text(
        json.dumps(index, indent=2, ensure_ascii=False), encoding="utf-8"
    )
    write_human_index(entries, out_root)


def write_human_index(entries: list[dict], out_root: Path) -> None:
    """INDEX.md grouped by section/subfolder: the fast lookup path."""
    by_dir: dict[str, list[dict]] = {}
    for e in entries:
        d = str(Path(e["file"]).parent)
        by_dir.setdefault(d, []).append(e)

    lines = [
        "# Obsidian developer docs — local snapshot index",
        "",
        "Grouped by directory. `index.json` holds authoritative metadata",
        "(source path, public URL, full heading list) per page.",
        "",
    ]
    for d in sorted(by_dir):
        lines.append(f"## {d}/ ({len(by_dir[d])} pages)")
        lines.append("")
        for e in sorted(by_dir[d], key=lambda x: x["file"]):
            h2 = [h["text"] for h in e["headings"] if h["level"] <= 2]
            extra = f" — {', '.join(h2[:6])}" if h2 else ""
            lines.append(f"- `{e['file']}`{extra}")
        lines.append("")
    (out_root / "INDEX.md").write_text("\n".join(lines), encoding="utf-8")


def main() -> int:
    global SECTION_ARGS
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", type=Path, default=None, help="output dir")
    ap.add_argument("--sections", nargs="*", choices=sorted(SECTIONS), default=None,
                    help="subset of sections to scrape (default: all)")
    ap.add_argument("--skip-existing", action="store_true",
                    help="resume: keep existing non-empty files")
    ap.add_argument("--workers", type=int, default=8)
    args = ap.parse_args()

    SECTION_ARGS = args.sections or list(SECTIONS)

    repo_root = Path(__file__).resolve().parents[1]
    out_root = args.out or (repo_root / ".agents/skills/obsidian-api/docs")
    out_root.mkdir(parents=True, exist_ok=True)

    print(f"resolving site uid from {DOCS_BASE} ...")
    uid = resolve_site_uid()
    print(f"  uid: {uid}")

    cache = json.loads(get_with_retry(f"{PUBLISH_BASE}/cache/{uid}").decode("utf-8"))
    print(f"cache lists {len(cache)} site entries")

    pages = select_pages(cache)
    print(f"selected {len(pages)} pages in sections: {', '.join(SECTION_ARGS)}")

    counts = {"ok": 0, "skipped": 0, "not-found": 0}
    used: set[str] = set()
    resolved: dict[str, str] = {}
    for src, out in pages.items():
        resolved[src] = unique_path(out, used)

    failures: list[str] = []
    with ThreadPoolExecutor(max_workers=max(1, args.workers)) as pool:
        futs = {
            pool.submit(fetch_page, uid, src, resolved[src], out_root, args.skip_existing): src
            for src in pages
        }
        for i, fut in enumerate(as_completed(futs), 1):
            src = futs[fut]
            try:
                _, _, status, _ = fut.result()
                counts[status] = counts.get(status, 0) + 1
            except Exception as e:  # noqa: BLE001 — report and continue
                counts["error"] = counts.get("error", 0) + 1
                failures.append(f"{src}: {e}")
            if i % 50 == 0 or i == len(futs):
                print(f"  {i}/{len(futs)}  {counts}")

    build_index(uid, cache, resolved, out_root)
    print(f"done: {counts}  failures: {len(failures)}")
    for f in failures[:10]:
        print(f"  FAIL {f}")
    err_file = out_root / "last-errors.txt"
    if failures:
        err_file.write_text("\n".join(failures), encoding="utf-8")
    else:
        err_file.unlink(missing_ok=True)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
