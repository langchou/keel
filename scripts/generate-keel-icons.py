#!/usr/bin/env python3
"""
Generate production macOS (.icns + Tauri PNGs), Windows (multi-res .ico), and
iOS (1024x1024 full-bleed) Keel App Icons from a single verified 1024x1024 master.

Important: Each Playwright master render uses a fresh 1024x1024 page (never
resizing a reused page across viewports) to avoid Chromium compositor tile-cache
corruption, and all smaller macOS/Windows raster sizes are cleanly downscaled
from the single verified 1024x1024 macOS master via macOS `sips`.
"""
import argparse
import shutil
import struct
import subprocess
import tempfile
from pathlib import Path
from typing import Dict, List, Tuple

from playwright.sync_api import Browser, sync_playwright

ROOT = Path(__file__).resolve().parents[1]
TAURI_ICONS = ROOT / "src-tauri/icons"
IOS_APPICON = ROOT / "apps/ios/KeelMobile/Resources/Assets.xcassets/AppIcon.appiconset/AppIcon-1024.png"

ICONSET_SPECS: List[Tuple[str, int]] = [
    ("icon_16x16.png", 16),
    ("icon_16x16@2x.png", 32),
    ("icon_32x32.png", 32),
    ("icon_32x32@2x.png", 64),
    ("icon_128x128.png", 128),
    ("icon_128x128@2x.png", 256),
    ("icon_256x256.png", 256),
    ("icon_256x256@2x.png", 512),
    ("icon_512x512.png", 512),
    ("icon_512x512@2x.png", 1024),
]

TAURI_PNG_SPECS: List[Tuple[str, int]] = [
    ("32x32.png", 32),
    ("128x128.png", 128),
    ("128x128@2x.png", 256),
]

ICO_SIZES: List[int] = [16, 24, 32, 48, 64, 128, 256]

# Crisp architectural Keel emblem SVG (drawn on a 1024x1024 coordinate grid)
# Represents a ship's hull cross-section tapering into a machined central keel spine.
KEEL_EMBLEM_SVG = """
<defs>
  <!-- Brushed anodized obsidian body -->
  <linearGradient id="obsidianBg" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0%" stop-color="#22242A"/>
    <stop offset="48%" stop-color="#131418"/>
    <stop offset="100%" stop-color="#0A0B0E"/>
  </linearGradient>

  <!-- Subtle overhead specular studio light -->
  <radialGradient id="topGlow" cx="50%" cy="18%" r="64%">
    <stop offset="0%" stop-color="#FFFFFF" stop-opacity="0.11"/>
    <stop offset="55%" stop-color="#FFFFFF" stop-opacity="0.02"/>
    <stop offset="100%" stop-color="#FFFFFF" stop-opacity="0"/>
  </radialGradient>

  <!-- Machined inner rim highlight -->
  <linearGradient id="rimStroke" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0%" stop-color="#FFFFFF" stop-opacity="0.28"/>
    <stop offset="35%" stop-color="#FFFFFF" stop-opacity="0.08"/>
    <stop offset="100%" stop-color="#FFFFFF" stop-opacity="0.03"/>
  </linearGradient>

  <!-- Two-facet brushed titanium-white emblem lighting -->
  <linearGradient id="metalLight" x1="0" y1="0" x2="0.6" y2="1">
    <stop offset="0%" stop-color="#FFFFFF"/>
    <stop offset="100%" stop-color="#DFE3EB"/>
  </linearGradient>
  <linearGradient id="metalShade" x1="0" y1="0" x2="0.4" y2="1">
    <stop offset="0%" stop-color="#D4D8E2"/>
    <stop offset="100%" stop-color="#A8AEBC"/>
  </linearGradient>
  <linearGradient id="spineGlow" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0%" stop-color="#FFFFFF"/>
    <stop offset="100%" stop-color="#C8CDD8"/>
  </linearGradient>

  <filter id="emblemShadow" x="-15%" y="-15%" width="130%" height="140%">
    <feDropShadow dx="0" dy="14" stdDeviation="16" flood-color="#000000" flood-opacity="0.55"/>
  </filter>
  <filter id="dockShadow" x="-15%" y="-15%" width="130%" height="135%">
    <feDropShadow dx="0" dy="14" stdDeviation="16" flood-color="#000000" flood-opacity="0.38"/>
  </filter>
</defs>
"""

# Sculpted architectural "K" Keel-blade monogram inside 0..1024 space:
# - Left vertical Keel Spine pillar (solid bright brushed silver)
# - Upper-right Forward Bow Blade (bright faceted silver-white, crisp 45 deg cut)
# - Lower-right Deep Keel Fin (sculpted titanium shade with clean precision bevel separation)
KEEL_MARK_GROUP = """
<g filter="url(#emblemShadow)">
  <!-- 1. Left Keel Spine (solid vertical machined structural pillar, chamfered top-right & bottom-right) -->
  <path d="M 310 264 L 418 264 L 418 760 L 310 760 Z" fill="url(#metalLight)"/>
  <!-- Subtle right-edge chamfer on the spine for architectural depth -->
  <rect x="404" y="264" width="14" height="496" fill="#000000" fill-opacity="0.12"/>

  <!-- 2. Upper-Right Forward Bow Blade (bright brushed silver-white slicing down-left into the spine) -->
  <path d="M 622 264 L 748 264 L 522 508 L 444 508 L 444 452 Z" fill="url(#metalLight)"/>

  <!-- 3. Lower-Right Deep Keel Fin (sculpted satin titanium slicing down-right) -->
  <path d="M 484 522 L 580 462 L 754 760 L 622 760 Z" fill="url(#metalShade)"/>

  <!-- Razor-crisp specular edge on upper blade crest -->
  <path d="M 622 266 L 746 266" stroke="#FFFFFF" stroke-opacity="0.85" stroke-width="4" stroke-linecap="round"/>
  <path d="M 312 266 L 416 266" stroke="#FFFFFF" stroke-opacity="0.85" stroke-width="4" stroke-linecap="round"/>
</g>
"""

MACOS_ICON_SVG = f"""
<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">
  {KEEL_EMBLEM_SVG}
  <!-- Apple macOS Big Sur / Sequoia / Tahoe 824x824 squircle grid centered at 100,100 -->
  <g filter="url(#dockShadow)">
    <rect x="100" y="100" width="824" height="824" rx="185" ry="185" fill="url(#obsidianBg)"/>
    <rect x="100" y="100" width="824" height="824" rx="185" ry="185" fill="url(#topGlow)"/>
    <rect x="101.5" y="101.5" width="821" height="821" rx="183.5" ry="183.5" fill="none" stroke="url(#rimStroke)" stroke-width="3"/>
    <!-- Subtle inner machined bezel hairline -->
    <rect x="128" y="128" width="768" height="768" rx="158" ry="158" fill="none" stroke="#FFFFFF" stroke-opacity="0.055" stroke-width="2"/>
  </g>
  <g transform="translate(498 512) scale(0.84) translate(-512 -512)">
    {KEEL_MARK_GROUP}
  </g>
</svg>
"""

IOS_ICON_SVG = f"""
<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">
  {KEEL_EMBLEM_SVG}
  <!-- Full-bleed opaque canvas (iOS applies system squircle mask automatically) -->
  <rect x="0" y="0" width="1024" height="1024" fill="url(#obsidianBg)"/>
  <rect x="0" y="0" width="1024" height="1024" fill="url(#topGlow)"/>
  <g transform="translate(498 512) scale(0.96) translate(-512 -512)">
    {KEEL_MARK_GROUP}
  </g>
</svg>
"""


def render_master_1024(browser: Browser, svg: str, out_path: Path, transparent: bool) -> None:
    """Render a 1024x1024 master PNG on a dedicated fresh Playwright page."""
    page = browser.new_page(viewport={"width": 1024, "height": 1024}, device_scale_factor=1)
    try:
        bg = "transparent" if transparent else "#0A0B0E"
        page.set_content(
            f'<!doctype html><html><body style="margin:0;padding:0;width:1024px;height:1024px;background:{bg};overflow:hidden;">'
            f'<div style="width:1024px;height:1024px;">{svg}</div>'
            f"</body></html>",
            wait_until="load",
        )
        out_path.parent.mkdir(parents=True, exist_ok=True)
        page.screenshot(path=str(out_path), omit_background=transparent)
    finally:
        page.close()


def render_preview_sheet(browser: Browser, preview_out: Path) -> None:
    """Render an optional multi-scale visual preview sheet on its own fresh page."""
    page = browser.new_page(viewport={"width": 1120, "height": 540}, device_scale_factor=1)
    try:
        preview_html = f"""<!doctype html><html><body style="margin:0;padding:36px;background:#EAECEF;font-family:-apple-system,BlinkMacSystemFont,'SF Pro Display',sans-serif;color:#141416;">
        <div style="font-size:20px;font-weight:700;letter-spacing:-0.02em;margin-bottom:4px;">Keel App Icon — macOS Dock &amp; iOS Home Screen</div>
        <div style="font-size:13px;color:#5D6068;margin-bottom:24px;">Sculpted Obsidian Monolith · Machined Architectural Keel Spine · Apple Icon Grid (824/1024)</div>
        <div style="display:flex;gap:24px;align-items:stretch;">
          <div style="flex:1;background:#F5F5F8;border:1px solid rgba(17,17,20,0.10);border-radius:20px;padding:24px;display:flex;flex-direction:column;justify-content:space-between;">
            <div style="font-size:12px;font-weight:600;color:#686B72;">macOS Light Surface (256 · 128 · 64 · 32)</div>
            <div style="display:flex;align-items:flex-end;gap:18px;margin-top:18px;">
              <div style="width:168px;height:168px;">{MACOS_ICON_SVG.replace('width="1024" height="1024"', 'width="168" height="168"')}</div>
              <div style="width:96px;height:96px;">{MACOS_ICON_SVG.replace('width="1024" height="1024"', 'width="96" height="96"')}</div>
              <div style="width:56px;height:56px;">{MACOS_ICON_SVG.replace('width="1024" height="1024"', 'width="56" height="56"')}</div>
              <div style="width:32px;height:32px;">{MACOS_ICON_SVG.replace('width="1024" height="1024"', 'width="32" height="32"')}</div>
            </div>
          </div>
          <div style="flex:1;background:#0C0D11;border:1px solid rgba(255,255,255,0.10);border-radius:20px;padding:24px;display:flex;flex-direction:column;justify-content:space-between;color:#F2F3F5;">
            <div style="font-size:12px;font-weight:600;color:#878C99;">macOS Dark Dock + iOS Home Screen (Masked)</div>
            <div style="display:flex;align-items:flex-end;gap:22px;margin-top:18px;">
              <div style="width:168px;height:168px;">{MACOS_ICON_SVG.replace('width="1024" height="1024"', 'width="168" height="168"')}</div>
              <div style="display:flex;flex-direction:column;align-items:center;gap:8px;">
                <div style="width:110px;height:110px;border-radius:25px;overflow:hidden;box-shadow:0 12px 28px rgba(0,0,0,0.5);">{IOS_ICON_SVG.replace('width="1024" height="1024"', 'width="110" height="110"')}</div>
                <span style="font-size:12px;color:#E2E4EA;font-weight:500;">Keel</span>
              </div>
              <div style="width:56px;height:56px;">{MACOS_ICON_SVG.replace('width="1024" height="1024"', 'width="56" height="56"')}</div>
            </div>
          </div>
        </div>
        </body></html>"""
        page.set_content(preview_html, wait_until="load")
        preview_out.parent.mkdir(parents=True, exist_ok=True)
        page.screenshot(path=str(preview_out))
    finally:
        page.close()


def downscale_sips(master_png: Path, px: int, out_path: Path) -> None:
    """Downscale the 1024x1024 master PNG to px x px using macOS sips."""
    if px == 1024:
        shutil.copy2(master_png, out_path)
        return
    subprocess.run(
        ["sips", "-z", str(px), str(px), str(master_png), "--out", str(out_path)],
        check=True,
        stdout=subprocess.DEVNULL,
    )


def build_png_ico(png_entries: List[Tuple[int, bytes]], out_path: Path) -> None:
    """Pack (size, png_bytes) pairs into a standard multi-resolution PNG-in-ICO file."""
    count = len(png_entries)
    header = struct.pack("<HHH", 0, 1, count)
    offset = 6 + count * 16
    directory = bytearray()
    payload = bytearray()
    for size, data in png_entries:
        dim = 0 if size >= 256 else size
        directory.extend(struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(data), offset))
        payload.extend(data)
        offset += len(data)
    out_path.write_bytes(header + directory + payload)


def main() -> None:
    parser = argparse.ArgumentParser(description="Generate Keel macOS, Windows, and iOS app icons.")
    parser.add_argument(
        "--preview",
        type=Path,
        default=None,
        help="Optional output path for a multi-scale Light/Dark preview sheet PNG.",
    )
    args = parser.parse_args()

    TAURI_ICONS.mkdir(parents=True, exist_ok=True)
    master_macos_png = TAURI_ICONS / "icon.png"

    # 1. Render ONLY the two 1024x1024 masters, each on its own fresh Playwright page.
    with sync_playwright() as p:
        browser = p.chromium.launch(channel="chrome")
        try:
            render_master_1024(browser, MACOS_ICON_SVG, master_macos_png, transparent=True)
            render_master_1024(browser, IOS_ICON_SVG, IOS_APPICON, transparent=False)
            if args.preview is not None:
                render_preview_sheet(browser, args.preview)
        finally:
            browser.close()

    # 2. Cleanly downscale every macOS (.iconset + Tauri) and Windows (.ico) size
    #    from the single verified 1024x1024 master using macOS `sips -z`.
    with tempfile.TemporaryDirectory() as tmp:
        tmp_path = Path(tmp)
        scaled_dir = tmp_path / "scaled"
        scaled_dir.mkdir()
        scaled_cache: Dict[int, Path] = {1024: master_macos_png}

        def get_scaled(px: int) -> Path:
            if px not in scaled_cache:
                target = scaled_dir / f"icon_{px}.png"
                downscale_sips(master_macos_png, px, target)
                scaled_cache[px] = target
            return scaled_cache[px]

        # 2a. Tauri PNG icons (32x32, 128x128, 128x128@2x)
        for name, px in TAURI_PNG_SPECS:
            shutil.copy2(get_scaled(px), TAURI_ICONS / name)

        # 2b. Native macOS .icns (all 10 required Apple iconset resolutions)
        iconset = tmp_path / "Keel.iconset"
        iconset.mkdir()
        for name, px in ICONSET_SPECS:
            shutil.copy2(get_scaled(px), iconset / name)
        subprocess.run(
            ["iconutil", "-c", "icns", str(iconset), "-o", str(TAURI_ICONS / "icon.icns")],
            check=True,
        )

        # 2c. Multi-resolution Windows icon.ico (16/24/32/48/64/128/256 px PNG-in-ICO)
        ico_entries = [(px, get_scaled(px).read_bytes()) for px in ICO_SIZES]
        build_png_ico(ico_entries, TAURI_ICONS / "icon.ico")

    print("Generated all macOS (.icns + PNGs), Windows (7-res .ico), and iOS (AppIcon-1024.png) icons!")


if __name__ == "__main__":
    main()
