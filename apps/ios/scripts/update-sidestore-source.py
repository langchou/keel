#!/usr/bin/env python3
"""
Generate or update a SideStore / AltStore v2 compatible `source.json` from an unsigned Keel `.ipa`.

Strictly adheres to SideStore source schema:
- Extracts exact CFBundleIdentifier, CFBundleShortVersionString, CFBundleVersion,
  MinimumOSVersion, and privacy descriptions directly from `Payload/Keel.app/Info.plist`.
- Computes exact byte size and lowercase 64-hex SHA-256 of the `.ipa`.
- Prepends newest version at index 0 (deduplicating same version+buildVersion).
- Never emits `marketplaceID` or EU notarization `build` fields.
- Keeps `appPermissions.entitlements` empty (`[]`) for free Apple ID compatibility.
"""

from __future__ import annotations

import argparse
import datetime
import hashlib
import json
import os
import plistlib
import sys
import zipfile
from pathlib import Path
from typing import Any


def compute_sha256(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def read_ipa_plist(ipa_path: Path) -> dict[str, Any]:
    with zipfile.ZipFile(ipa_path, "r") as zf:
        plist_candidates = [
            name
            for name in zf.namelist()
            if name.startswith("Payload/") and name.endswith(".app/Info.plist") and name.count("/") == 2
        ]
        if not plist_candidates:
            raise ValueError("Payload/<App>.app/Info.plist not found in IPA")
        with zf.open(plist_candidates[0]) as fp:
            return plistlib.load(fp)


def extract_privacy_descriptions(plist: dict[str, Any]) -> dict[str, str]:
    privacy: dict[str, str] = {}
    for key, val in plist.items():
        if key.startswith("NS") and key.endswith("UsageDescription") and isinstance(val, str) and val.strip():
            privacy[key] = val.strip()
    return privacy


def build_source_document(
    ipa_path: Path,
    base_url: str,
    notes: str,
    existing_doc: dict[str, Any] | None,
    website: str | None,
    tint_color: str,
) -> dict[str, Any]:
    plist = read_ipa_plist(ipa_path)
    bundle_id = str(plist.get("CFBundleIdentifier") or "ai.keel.mobile")
    display_name = str(plist.get("CFBundleDisplayName") or plist.get("CFBundleName") or "Keel")
    version = str(plist.get("CFBundleShortVersionString") or "0.4.25")
    build_version = str(plist.get("CFBundleVersion") or "25")
    min_os = str(plist.get("MinimumOSVersion") or "17.0")
    privacy = extract_privacy_descriptions(plist)

    base = base_url.rstrip("/")
    ipa_size = ipa_path.stat().st_size
    ipa_sha256 = compute_sha256(ipa_path)
    download_url = f"{base}/{ipa_path.name}"
    icon_url = f"{base}/icon.png"
    header_url = f"{base}/header.png"
    now_iso = datetime.datetime.now(datetime.timezone.utc).replace(microsecond=0).isoformat().replace("+00:00", "Z")
    today_date = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d")

    new_version_entry: dict[str, Any] = {
        "version": version,
        "buildVersion": build_version,
        "date": now_iso,
        "localizedDescription": notes,
        "downloadURL": download_url,
        "size": ipa_size,
        "minOSVersion": min_os,
        "sha256": ipa_sha256,
    }

    existing_versions: list[dict[str, Any]] = []
    existing_news: list[dict[str, Any]] = []
    if existing_doc:
        for app in existing_doc.get("apps", []):
            if app.get("bundleIdentifier") == bundle_id:
                existing_versions = [
                    v
                    for v in (app.get("versions") or [])
                    if not (str(v.get("version")) == version and str(v.get("buildVersion")) == build_version)
                ]
                break
        existing_news = [
            n
            for n in (existing_doc.get("news") or [])
            if n.get("identifier") != f"keel-release-{version}-b{build_version}"
        ]

    # Newest version MUST be at index 0 per SideStore v2 spec
    versions = [new_version_entry, *existing_versions]

    news_entry = {
        "title": f"{display_name} iOS {version} (Build {build_version})",
        "identifier": f"keel-release-{version}-b{build_version}",
        "caption": notes.splitlines()[0] if notes.splitlines() else f"{display_name} {version} release.",
        "date": today_date,
        "tintColor": tint_color,
        "appID": bundle_id,
        "notify": True,
    }

    source_doc: dict[str, Any] = {
        "name": "Keel Official Source",
        "identifier": "ai.keel.sidestore.source",
        "subtitle": "Self-hosted SideStore source for Keel iOS",
        "description": "100% native SwiftUI multi-agent companion for self-hosted Keel workstations and SuperNodes.",
        "iconURL": icon_url,
        "headerURL": header_url,
        "website": website or base,
        "tintColor": tint_color,
        "featuredApps": [bundle_id],
        "apps": [
            {
                "name": display_name,
                "bundleIdentifier": bundle_id,
                "developerName": "Keel Contributors",
                "subtitle": "Self-hosted multi-agent mobile console",
                "localizedDescription": (
                    "Pure native SwiftUI iOS client for Keel with CryptoKit Ed25519/X25519/ChaCha20-Poly1305 E2EE, "
                    "specialist bot channels, single-hand todo decisions, and real-time subagent monitoring."
                ),
                "iconURL": icon_url,
                "tintColor": tint_color,
                "category": "utilities",
                "screenshotURLs": [],
                "versions": versions,
                "appPermissions": {
                    "entitlements": [],
                    "privacy": privacy,
                },
            }
        ],
        "news": [news_entry, *existing_news][:20],
    }

    return source_doc


def main() -> int:
    parser = argparse.ArgumentParser(description="Generate SideStore v2 source.json for Keel iOS.")
    parser.add_argument("--ipa", required=True, help="Path to unsigned Keel .ipa")
    parser.add_argument("--base-url", required=True, help="Public HTTPS base URL hosting source.json and .ipa")
    parser.add_argument("--out", required=True, help="Output path for source.json")
    parser.add_argument(
        "--notes",
        default="- Pure native SwiftUI v2 4-tab console\n- CryptoKit Ed25519/X25519/ChaChaPoly E2EE & since_seq replay\n- Zero embedded frameworks & free Apple ID sideload compliant",
        help="Release notes for this version entry",
    )
    parser.add_argument("--existing", default="", help="Optional existing source.json path to preserve version history")
    parser.add_argument("--website", default="", help="Optional website URL")
    parser.add_argument("--tint-color", default="#2563EB", help="Hex tint color")
    args = parser.parse_args()

    ipa_path = Path(args.ipa).resolve()
    if not ipa_path.is_file():
        print(f"Error: IPA not found at {ipa_path}", file=sys.stderr)
        return 1

    existing_doc: dict[str, Any] | None = None
    existing_path = Path(args.existing) if args.existing else Path(args.out)
    if existing_path.is_file():
        try:
            existing_doc = json.loads(existing_path.read_text(encoding="utf-8"))
        except Exception:
            existing_doc = None

    doc = build_source_document(
        ipa_path=ipa_path,
        base_url=args.base_url,
        notes=args.notes,
        existing_doc=existing_doc,
        website=args.website or None,
        tint_color=args.tint_color,
    )

    out_path = Path(args.out)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(doc, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    v0 = doc["apps"][0]["versions"][0]
    print(
        f"Generated {out_path} -> {doc['apps'][0]['bundleIdentifier']} "
        f"v{v0['version']} (b{v0['buildVersion']}), size={v0['size']} bytes, sha256={v0['sha256'][:16]}..."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
