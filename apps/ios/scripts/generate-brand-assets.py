#!/usr/bin/env python3
"""
Render official @lobehub/icons-static-svg agent & model logos + Keel monochrome AppIcon
into apps/ios/KeelMobile/Resources/Assets.xcassets as crisp @1x/@2x/@3x Retina PNGs.
"""
import base64
import json
from pathlib import Path
from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parents[3]
ICONS_DIR = ROOT / "node_modules/@lobehub/icons-static-svg/icons"
ASSETS = ROOT / "apps/ios/KeelMobile/Resources/Assets.xcassets"

# (asset_name, svg_filename, is_monochrome_template)
BRAND_SPECS = [
    ("brand-antigravity", "antigravity-color.svg", False),
    ("brand-claudecode", "claudecode-color.svg", False),
    ("brand-claude", "claude-color.svg", False),
    ("brand-gemini", "gemini-color.svg", False),
    ("brand-geminicli", "geminicli-color.svg", False),
    ("brand-deepseek", "deepseek-color.svg", False),
    ("brand-qwen", "qwen-color.svg", False),
    ("brand-kimi", "kimi-color.svg", False),
    ("brand-zhipu", "chatglm-color.svg", False),
    ("brand-minimax", "minimax-color.svg", False),
    ("brand-mistral", "mistral-color.svg", False),
    ("brand-meta", "meta-color.svg", False),
    ("brand-codex", "codex.svg", True),
    ("brand-opencode", "opencode.svg", True),
    ("brand-goose", "goose.svg", True),
    ("brand-openai", "openai.svg", True),
    ("brand-grok", "grok.svg", True),
    ("brand-ollama", "ollama.svg", True),
]


def write_json(path: Path, data: dict):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, indent=2) + "\n")


def main():
    ASSETS.mkdir(parents=True, exist_ok=True)
    write_json(ASSETS / "Contents.json", {"info": {"author": "xcode", "version": 1}})

    # AccentColor (adaptive monochrome ink matching Geist Light / Linear Dark)
    write_json(
        ASSETS / "AccentColor.colorset/Contents.json",
        {
            "colors": [
                {
                    "color": {
                        "color-space": "srgb",
                        "components": {"alpha": "1.000", "blue": "0.086", "green": "0.078", "red": "0.078"},
                    },
                    "idiom": "universal",
                },
                {
                    "appearances": [{"appearance": "luminosity", "value": "dark"}],
                    "color": {
                        "color-space": "srgb",
                        "components": {"alpha": "1.000", "blue": "0.961", "green": "0.953", "red": "0.949"},
                    },
                    "idiom": "universal",
                },
            ],
            "info": {"author": "xcode", "version": 1},
        },
    )

    with sync_playwright() as p:
        browser = p.chromium.launch(channel="chrome")
        page = browser.new_page(viewport={"width": 256, "height": 256}, device_scale_factor=1)

        for asset_name, filename, is_mono in BRAND_SPECS:
            svg_path = ICONS_DIR / filename
            if not svg_path.exists():
                raise FileNotFoundError(f"Missing official SVG: {svg_path}")
            svg_text = svg_path.read_text()
            if is_mono:
                svg_text = svg_text.replace("currentColor", "#000000")
            uri = "data:image/svg+xml;base64," + base64.b64encode(svg_text.encode("utf-8")).decode()

            imgset = ASSETS / f"{asset_name}.imageset"
            imgset.mkdir(parents=True, exist_ok=True)

            images_meta = []
            for scale, px in [(1, 24), (2, 48), (3, 72)]:
                out_name = f"{asset_name}@{scale}x.png"
                page.set_viewport_size({"width": px, "height": px})
                page.set_content(
                    f'<!doctype html><html><body style="margin:0;background:transparent;width:{px}px;height:{px}px;display:flex;align-items:center;justify-content:center;">'
                    f'<img src="{uri}" style="width:{px}px;height:{px}px;object-fit:contain;display:block;" />'
                    f'</body></html>',
                    wait_until="load",
                )
                page.screenshot(path=str(imgset / out_name), omit_background=True)
                images_meta.append({"filename": out_name, "idiom": "universal", "scale": f"{scale}x"})

            contents = {
                "images": images_meta,
                "info": {"author": "xcode", "version": 1},
                "properties": {
                    "template-rendering-intent": "template" if is_mono else "original"
                },
            }
            write_json(imgset / "Contents.json", contents)

        # Render crisp 1024x1024 Keel monochrome AppIcon (matching Desktop KeelBrandMark)
        appicon_dir = ASSETS / "AppIcon.appiconset"
        appicon_dir.mkdir(parents=True, exist_ok=True)
        page.set_viewport_size({"width": 1024, "height": 1024})
        page.set_content(
            """<!doctype html><html><body style="margin:0;width:1024px;height:1024px;background:#111114;display:flex;align-items:center;justify-content:center;">
            <svg width="640" height="640" viewBox="0 0 12 12" shape-rendering="crispEdges" xmlns="http://www.w3.org/2000/svg">
              <rect x="2" y="3" width="8" height="1" fill="#F5F5F7"/>
              <rect x="2" y="4" width="8" height="1" fill="#F5F5F7"/>
              <rect x="3" y="5" width="6" height="1" fill="#F5F5F7"/>
              <rect x="4" y="6" width="4" height="1" fill="#F5F5F7"/>
              <rect x="5" y="7" width="2" height="2" fill="#F5F5F7"/>
              <rect x="4" y="9" width="4" height="1" fill="#F5F5F7"/>
            </svg></body></html>""",
            wait_until="load",
        )
        page.screenshot(path=str(appicon_dir / "AppIcon-1024.png"))
        write_json(
            appicon_dir / "Contents.json",
            {
                "images": [
                    {
                        "filename": "AppIcon-1024.png",
                        "idiom": "universal",
                        "platform": "ios",
                        "size": "1024x1024",
                    }
                ],
                "info": {"author": "xcode", "version": 1},
            },
        )
        browser.close()

    print(f"Generated {len(BRAND_SPECS)} official brand imagesets + AppIcon in {ASSETS}")


if __name__ == "__main__":
    main()
