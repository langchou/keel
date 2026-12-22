#!/usr/bin/env python3
"""
Generate structured categorized release notes (Markdown) and optional `latest.json` manifest
for Keel Gitea Releases.

Precedence:
  1. Explicit `--custom-notes` (when non-empty)
  2. Exact version section from `CHANGELOG.md` (e.g. `## [v0.4.20] - 2026-12-17`)
  3. Categorized `git log` fallback (`feat:` -> 新增, `fix:` -> 修复, `perf:/refactor:/style:` -> 优化,
     `chore:/ci:/docs:/test:/build:/other` -> 其他变更), skipping merge & release-bump commits.
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import re
import subprocess
import sys
from pathlib import Path
from typing import Any

SECTION_HEADING_RE = re.compile(
    r"^##\s+\[?v?([0-9]+\.[0-9]+(?:\.[0-9]+)?(?:-[0-9A-Za-z.-]+)?)\]?(?:\s*[-—–]\s*(\d{4}-\d{2}-\d{2}))?\s*$"
)
CONVENTIONAL_COMMIT_RE = re.compile(
    r"^(feat|feature|fix|bugfix|perf|refactor|style|improve|chore|ci|docs|test|build)"
    r"(?:\(([^)]+)\))?(!)?:\s*(.+)$",
    re.IGNORECASE,
)
RELEASE_BUMP_RE = re.compile(r"^chore(?:\([^)]*\))?:\s*release\s+v?\d+\.\d+", re.IGNORECASE)
MERGE_COMMIT_RE = re.compile(r"^merge\b", re.IGNORECASE)

CATEGORY_ORDER = ("added", "fixed", "improved", "other")
CATEGORY_LABELS = {
    "added": "新增",
    "fixed": "修复",
    "improved": "优化",
    "other": "其他变更",
}


def clean_version(raw: str) -> str:
    return raw.strip().lstrip("vV")


def normalize_tag(raw: str) -> str:
    ver = clean_version(raw)
    return f"v{ver}" if ver else raw.strip()


def extract_changelog_section(changelog_text: str, target_version: str) -> tuple[str | None, str | None]:
    """Return `(body_markdown, date_str)` for `target_version` in `CHANGELOG.md`, or `(None, None)`."""
    target = clean_version(target_version).lower()
    if not target or not changelog_text:
        return None, None

    lines = changelog_text.replace("\r\n", "\n").replace("\r", "\n").split("\n")
    capturing = False
    matched_date: str | None = None
    collected: list[str] = []

    for line in lines:
        if line.startswith("## "):
            if capturing:
                break
            m = SECTION_HEADING_RE.match(line.strip())
            if m and clean_version(m.group(1)).lower() == target:
                capturing = True
                matched_date = m.group(2)
            continue
        if capturing:
            collected.append(line)

    if not capturing:
        return None, None

    body = "\n".join(collected).strip()
    if not body:
        return None, None
    return body, matched_date


SEMVER_RE = re.compile(
    r"^v?([0-9]+)\.([0-9]+)(?:\.([0-9]+))?(?:-([0-9A-Za-z.-]+))?(?:\+.*)?$"
)


def parse_semver_key(raw: str) -> tuple[int, int, int, int, tuple[tuple[int, int | str], ...]] | None:
    """SemVer 2.0 comparable sort key (stable > prerelease, numeric < non-numeric)."""
    m = SEMVER_RE.match(raw.strip())
    if not m:
        return None
    major, minor, patch = int(m.group(1)), int(m.group(2)), int(m.group(3) or 0)
    pre = m.group(4)
    if not pre:
        return (major, minor, patch, 1, ())
    pre_parts: list[tuple[int, int | str]] = []
    for part in pre.split("."):
        if part.isdigit():
            pre_parts.append((0, int(part)))
        else:
            pre_parts.append((1, part))
    return (major, minor, patch, 0, tuple(pre_parts))


def resolve_previous_tag(repo_dir: Path, current_tag: str, target_ref: str = "HEAD") -> str | None:
    """Find the nearest strictly older `v*` ancestor tag ordered by SemVer 2.0."""
    if target_ref.startswith("-"):
        return None

    def list_tags(merged_only: bool) -> list[str]:
        cmd = ["git", "-c", "versionsort.suffix=-", "tag", "--list", "v*", "--sort=-v:refname"]
        if merged_only:
            cmd.extend(["--merged", target_ref])
        res = subprocess.run(
            cmd,
            cwd=str(repo_dir),
            capture_output=True,
            text=True,
            check=False,
        )
        if res.returncode != 0:
            return []
        return [t.strip() for t in res.stdout.splitlines() if t.strip()]

    tags = list_tags(merged_only=True) or list_tags(merged_only=False)
    if not tags:
        return None

    normalized_current = normalize_tag(current_tag)
    curr_key = parse_semver_key(normalized_current)
    if curr_key is not None:
        curr_is_stable = curr_key[3] == 1
        candidates: list[tuple[tuple[int, int, int, int, tuple[tuple[int, int | str], ...]], str]] = []
        for t in tags:
            if t == normalized_current:
                continue
            k = parse_semver_key(t)
            if k is not None and k < curr_key:
                candidates.append((k, t))
        if not candidates:
            return None
        candidates.sort(key=lambda pair: pair[0], reverse=True)
        if curr_is_stable:
            for k, t in candidates:
                if k[3] == 1:
                    return t
        return candidates[0][1]

    if normalized_current in tags:
        idx = tags.index(normalized_current)
        if idx + 1 < len(tags):
            return tags[idx + 1]
        return None

    return tags[0]


def collect_git_commits(
    repo_dir: Path,
    prev_tag: str | None,
    target_ref: str,
    limit: int = 80,
) -> list[tuple[str, str]]:
    """Return list of `(short_hash, subject)` non-merge commits."""
    if target_ref.startswith("-") or (prev_tag and prev_tag.startswith("-")):
        return []
    rev_range = f"{prev_tag}..{target_ref}" if prev_tag else target_ref
    cmd = [
        "git",
        "log",
        "--no-merges",
        f"-n{limit}",
        "--pretty=format:%h%x1f%s",
        rev_range,
        "--",
    ]
    res = subprocess.run(
        cmd,
        cwd=str(repo_dir),
        capture_output=True,
        text=True,
        check=False,
    )
    if res.returncode != 0:
        return []

    commits: list[tuple[str, str]] = []
    for line in res.stdout.splitlines():
        if "\x1f" not in line:
            continue
        short_hash, subject = line.split("\x1f", 1)
        short_hash = short_hash.strip()
        subject = subject.strip()
        if not subject:
            continue
        if MERGE_COMMIT_RE.match(subject) or RELEASE_BUMP_RE.match(subject):
            continue
        commits.append((short_hash, subject))
    return commits


def classify_commits_to_markdown(
    commits: list[tuple[str, str]],
    tag: str,
    prev_tag: str | None = None,
) -> str:
    buckets: dict[str, list[str]] = {k: [] for k in CATEGORY_ORDER}
    seen_subjects: set[str] = set()

    for short_hash, subject in commits:
        dedupe_key = subject.lower()
        if dedupe_key in seen_subjects:
            continue
        seen_subjects.add(dedupe_key)

        m = CONVENTIONAL_COMMIT_RE.match(subject)
        if m:
            kind = m.group(1).lower()
            scope = (m.group(2) or "").strip()
            desc = m.group(4).strip()
            if kind in ("feat", "feature"):
                cat = "added"
            elif kind in ("fix", "bugfix"):
                cat = "fixed"
            elif kind in ("perf", "refactor", "style", "improve"):
                cat = "improved"
            else:
                cat = "other"
            formatted = f"**{scope}**：{desc}" if scope else desc
        else:
            cat = "other"
            formatted = subject

        suffix = f" (`{short_hash}`)" if short_hash else ""
        buckets[cat].append(f"- {formatted}{suffix}")

    sections: list[str] = [f"## Keel {normalize_tag(tag)}"]
    has_any_item = False
    for cat in CATEGORY_ORDER:
        items = buckets[cat]
        if not items:
            continue
        has_any_item = True
        sections.append(f"### {CATEGORY_LABELS[cat]}\n" + "\n".join(items))

    if not has_any_item:
        fallback_item = (
            f"- 基于 {prev_tag} 的常规维护与打包发布。"
            if prev_tag
            else "- 常规维护与版本构建发布。"
        )
        sections.append(f"### {CATEGORY_LABELS['other']}\n{fallback_item}")

    return "\n\n".join(sections) + "\n"


def generate_release_notes(
    *,
    tag: str,
    changelog_path: Path | None,
    custom_notes: str = "",
    repo_dir: Path | None = None,
    prev_tag: str | None = None,
    target_ref: str = "HEAD",
) -> tuple[str, str, str | None]:
    """
    Returns `(markdown_body, source, changelog_date)` where `source` is one of:
    `'custom'`, `'changelog'`, `'git-log'`.
    """
    norm_tag = normalize_tag(tag)
    if custom_notes and custom_notes.strip():
        cleaned = custom_notes.strip()
        if not cleaned.startswith("#"):
            cleaned = f"## Keel {norm_tag}\n\n{cleaned}"
        return cleaned + "\n", "custom", None

    if changelog_path and changelog_path.is_file():
        raw = changelog_path.read_text(encoding="utf-8", errors="replace")
        body, date_str = extract_changelog_section(raw, norm_tag)
        if body:
            return f"## Keel {norm_tag}\n\n{body}\n", "changelog", date_str

    effective_repo = repo_dir or Path.cwd()
    effective_target = target_ref
    if target_ref == "HEAD":
        tag_check = subprocess.run(
            ["git", "rev-parse", "--verify", "--quiet", f"refs/tags/{norm_tag}"],
            cwd=str(effective_repo),
            capture_output=True,
            text=True,
            check=False,
        )
        if tag_check.returncode == 0:
            effective_target = norm_tag
    effective_prev = (
        prev_tag
        if prev_tag is not None
        else resolve_previous_tag(effective_repo, norm_tag, effective_target)
    )
    commits = collect_git_commits(effective_repo, effective_prev, effective_target)
    md = classify_commits_to_markdown(commits, norm_tag, effective_prev)
    return md, "git-log", None


def parse_checksums_file(path: Path | None) -> dict[str, str]:
    sums: dict[str, str] = {}
    if not path or not path.is_file():
        return sums
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        parts = line.strip().split(None, 1)
        if len(parts) != 2:
            continue
        digest, raw_name = parts[0].lower(), parts[1].strip().lstrip("*")
        if len(digest) == 64 and all(c in "0123456789abcdef" for c in digest):
            sums[os.path.basename(raw_name)] = digest
    return sums


def infer_platform_key(asset_name: str) -> str | None:
    lower = asset_name.lower()
    if lower in ("sha256sums.txt", "sha256sums", "latest.json"):
        return None
    if lower.endswith(".app.tar.gz"):
        if "aarch64" in lower or "arm64" in lower:
            return "darwin-aarch64"
        if "x64" in lower or "x86_64" in lower or "amd64" in lower:
            return "darwin-x86_64"
    if lower.endswith(".dmg"):
        if "aarch64" in lower or "arm64" in lower:
            return "darwin-aarch64-dmg"
        if "x64" in lower or "x86_64" in lower or "amd64" in lower:
            return "darwin-x86_64-dmg"
    if lower.endswith(".msi"):
        if "arm64" in lower or "aarch64" in lower:
            return "windows-aarch64"
        return "windows-x86_64"
    if lower.endswith(".exe"):
        if "arm64" in lower or "aarch64" in lower:
            return "windows-aarch64-nsis"
        return "windows-x86_64-nsis"
    if lower.endswith(".appimage") or ("keel-server" in lower and lower.endswith(".tar.gz")):
        if "arm64" in lower or "aarch64" in lower:
            return "linux-aarch64"
        if "amd64" in lower or "x86_64" in lower or "x64" in lower:
            return "linux-x86_64"
    return None


def build_latest_json(
    *,
    tag: str,
    notes: str,
    pub_date: str | None = None,
    assets_json_path: Path | None = None,
    checksums_path: Path | None = None,
) -> dict[str, Any]:
    version = clean_version(tag)
    norm_tag = normalize_tag(tag)
    iso_pub_date = (
        pub_date.strip()
        if pub_date and pub_date.strip()
        else dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    )
    checksums = parse_checksums_file(checksums_path)
    platforms: dict[str, dict[str, Any]] = {}

    if assets_json_path and assets_json_path.is_file():
        assets = json.loads(assets_json_path.read_text(encoding="utf-8", errors="replace"))
        if isinstance(assets, list):
            for asset in assets:
                if not isinstance(asset, dict):
                    continue
                name = str(asset.get("name") or "").strip()
                url = str(asset.get("browser_download_url") or "").strip()
                if not name or not url:
                    continue
                key = infer_platform_key(name)
                if not key:
                    continue
                entry: dict[str, Any] = {
                    "name": name,
                    "url": url,
                }
                size = asset.get("size")
                if isinstance(size, int) and size >= 0:
                    entry["size"] = size
                if name in checksums:
                    entry["sha256"] = checksums[name]
                platforms[key] = entry

    return {
        "version": version,
        "tag": norm_tag,
        "notes": notes.strip(),
        "pub_date": iso_pub_date,
        "platforms": platforms,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="Generate categorized Keel release notes & latest.json")
    parser.add_argument("--tag", required=True, help="Release tag (e.g. v0.4.20)")
    parser.add_argument("--changelog", default="CHANGELOG.md", help="Path to CHANGELOG.md")
    parser.add_argument("--custom-notes", default="", help="Optional custom release notes override")
    parser.add_argument("--repo-dir", default=".", help="Git repository root for fallback log")
    parser.add_argument("--prev-tag", default=None, help="Explicit previous git tag for fallback")
    parser.add_argument("--target-ref", default="HEAD", help="Git ref representing this release")
    parser.add_argument("--pub-date", default=None, help="ISO-8601 UTC publish timestamp for latest.json")
    parser.add_argument("--assets-json", default=None, help="Optional Gitea release assets JSON file")
    parser.add_argument("--checksums-file", default=None, help="Optional SHA256SUMS.txt path")
    parser.add_argument("--body-out", default=None, help="Write generated Markdown notes to this file")
    parser.add_argument("--latest-json-out", default=None, help="Write generated latest.json manifest to this file")
    args = parser.parse_args()

    changelog_path = Path(args.changelog) if args.changelog else None
    repo_dir = Path(args.repo_dir).resolve()

    notes, source, _date_str = generate_release_notes(
        tag=args.tag,
        changelog_path=changelog_path,
        custom_notes=args.custom_notes,
        repo_dir=repo_dir,
        prev_tag=args.prev_tag,
        target_ref=args.target_ref,
    )

    if args.body_out:
        out_path = Path(args.body_out)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(notes, encoding="utf-8")
    else:
        sys.stdout.write(notes)

    if args.latest_json_out:
        manifest = build_latest_json(
            tag=args.tag,
            notes=notes,
            pub_date=args.pub_date,
            assets_json_path=Path(args.assets_json) if args.assets_json else None,
            checksums_path=Path(args.checksums_file) if args.checksums_file else None,
        )
        manifest_path = Path(args.latest_json_out)
        manifest_path.parent.mkdir(parents=True, exist_ok=True)
        manifest_path.write_text(
            json.dumps(manifest, ensure_ascii=False, indent=2) + "\n",
            encoding="utf-8",
        )

    print(f"[release-notes] generated for {normalize_tag(args.tag)} (source={source})", file=sys.stderr)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
