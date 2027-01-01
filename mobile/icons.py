#!/usr/bin/env python3
"""Writes the icons of both phone apps from the desktop's lucide icons. To add one, name it here and run
mobile/icons.py; the files it writes are committed."""

import json
import re
import subprocess
import xml.etree.ElementTree as ElementTree
from pathlib import Path

# Name in the apps: name in gpui-kit-assets.
ICONS = {
    name: name
    for name in (
        "alarm-clock archive arrow-left badge-check bell bold calendar calendar-clock check chevron-down chevron-right "
        "circle-check clock copy download ellipsis external-link eye eye-off file-archive file-pen file-text folder folder-input "
        "folders forward globe grip-vertical image inbox info italic key-round link list lock mail mail-open mail-x "
        "map-pin octagon-alert palette paperclip plus printer reply reply-all search send settings share share-2 shield-alert "
        "square-pen star tag trash triangle-alert type users"
    ).split()
} | {"close": "x"}
FILLED = {"star-fill": "star"}
MIRRORED = {"arrow-left", "chevron-right", "reply", "reply-all", "send"}

ROOT = Path(__file__).resolve().parent
IOS = ROOT / "ios/Merle/Assets.xcassets/Icons"
ANDROID = ROOT / "android/app/src/main/res/drawable"


def source() -> Path:
    metadata = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--locked"], cwd=ROOT.parent, check=True, capture_output=True
    )
    packages = json.loads(metadata.stdout)["packages"]
    manifest = next(package["manifest_path"] for package in packages if package["name"] == "gpui-kit-assets")
    return Path(manifest).parent / "assets/icons"


def path_data(shape: ElementTree.Element) -> str:
    """The shape as path data: Android's vectors have nothing else."""
    number = lambda name: float(shape.get(name, 0))
    match shape.tag.split("}")[-1]:
        case "path":
            return shape.attrib["d"]
        case "polyline":
            return "M" + shape.attrib["points"]
        case "polygon":
            return "M" + shape.attrib["points"] + "z"
        case "line":
            return f"M{number('x1'):g} {number('y1'):g}L{number('x2'):g} {number('y2'):g}"
        case "circle":
            x, y, r = number("cx"), number("cy"), number("r")
            return f"M{x - r:g} {y:g}a{r:g} {r:g} 0 1 0 {2 * r:g} 0a{r:g} {r:g} 0 1 0 {-2 * r:g} 0z"
        case "rect":
            x, y, w, h = number("x"), number("y"), number("width"), number("height")
            r = number("rx") or number("ry")
            arc = lambda dx, dy: f"a{r:g} {r:g} 0 0 1 {dx:g} {dy:g}"
            return (
                f"M{x + r:g} {y:g}h{w - 2 * r:g}{arc(r, r)}v{h - 2 * r:g}{arc(-r, r)}"
                f"h{2 * r - w:g}{arc(-r, -r)}v{2 * r - h:g}{arc(r, -r)}z"
            )
        case other:
            raise SystemExit(f"{other} isn't drawn yet: add it to path_data")


def main() -> None:
    icons = source()
    IOS.mkdir(parents=True, exist_ok=True)
    ANDROID.mkdir(parents=True, exist_ok=True)
    info = {"author": "xcode", "version": 1}
    (IOS / "Contents.json").write_text(json.dumps({"info": info}, indent=2) + "\n")
    for name, lucide in sorted((ICONS | FILLED).items()):
        svg = re.sub(r"<!--.*?-->", "", (icons / f"{lucide}.svg").read_text(), flags=re.S)
        paths = [path_data(shape) for shape in ElementTree.fromstring(svg)]
        fill = "#000" if name in FILLED else "none"

        imageset = IOS / f"{name}.imageset"
        imageset.mkdir(exist_ok=True)
        drawn = "".join(f'<path d="{path}"/>' for path in paths)
        (imageset / f"{name}.svg").write_text(
            f'<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="{fill}" '
            f'stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{drawn}</svg>\n'
        )
        contents = {
            "images": [{"filename": f"{name}.svg", "idiom": "universal"}],
            "info": info,
            "properties": {"preserves-vector-representation": True, "template-rendering-intent": "template"},
        }
        (imageset / "Contents.json").write_text(json.dumps(contents, indent=2) + "\n")

        filled = ' android:fillColor="#000"' if name in FILLED else ""
        mirrored = '\n    android:autoMirrored="true"' if name in MIRRORED else ""
        strokes = "".join(
            f'    <path{filled} android:strokeColor="#000" android:strokeWidth="2" android:strokeLineCap="round" '
            f'android:strokeLineJoin="round" android:pathData="{path}" />\n'
            for path in paths
        )
        (ANDROID / f"ic_{name.replace('-', '_')}.xml").write_text(
            '<vector xmlns:android="http://schemas.android.com/apk/res/android" android:width="24dp" '
            f'android:height="24dp"\n    android:viewportWidth="24" android:viewportHeight="24"{mirrored}>\n{strokes}</vector>\n'
        )


main()
