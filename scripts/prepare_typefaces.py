"""Prepares the two embedded typefaces that are not shipped as published (Feature 28, 4G).

Iosevka is cut down to what the app writes with. A weight of it is 11.5 MB because it carries
49,000 glyphs. This keeps every character that at least one of the other five code typefaces of
the app has, about 2,200, and leaves out the features that join `=>` or `!=` into one drawing.

Space Grotesk gets a name for its weight 600. The variable file draws every weight, but lists
only 300, 400, 500 and 700, and Windows answers a request for 600 with the nearest one it lists.

The license of both has no reserved name, so the changed files keep theirs.

    pip install fonttools==4.62.1
    python scripts/prepare_typefaces.py <folder of PkgTTF-Iosevka-34.9.2.zip> <SpaceGrotesk[wght].ttf>

The output replaces the files in crates/ikore-ui/assets/fonts and is the same on every run.
"""

import sys
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.ttLib.tables._f_v_a_r import NamedInstance

FONTS = Path(__file__).resolve().parent.parent / "crates/ikore-ui/assets/fonts"
OTHERS = [
    "ibm-plex-mono/IBMPlexMono-Regular.ttf",
    "jetbrains-mono/JetBrainsMonoNL-Regular.ttf",
    "geist/GeistMono-Regular.ttf",
    "source-code-pro/SourceCodePro-Regular.ttf",
    "cascadia-mono/CascadiaMono.ttf",
]
WEIGHTS = ["Regular", "Italic", "Medium", "SemiBold", "Bold"]


def wanted(code: int) -> bool:
    """Leaves out Arabic and Hebrew, which Windows draws better, and private areas."""
    return code <= 0xFFFF and not (
        0x0590 <= code <= 0x08FF
        or 0xE000 <= code <= 0xF8FF
        or 0xFB1D <= code <= 0xFDFF
        or 0xFE70 <= code <= 0xFEFF
    )


def name_the_semibold(source: Path) -> None:
    font = TTFont(source, recalcTimestamp=False)
    listed = font["fvar"].instances
    bold = next(i for i, one in enumerate(listed) if one.coordinates["wght"] == 700)
    semibold = NamedInstance()
    semibold.coordinates = {"wght": 600.0}
    semibold.subfamilyNameID = font["name"].addMultilingualName({"en": "SemiBold"}, ttFont=font)
    semibold.postscriptNameID = 0xFFFF
    if listed[bold].postscriptNameID != 0xFFFF:
        semibold.postscriptNameID = font["name"].addMultilingualName(
            {"en": "SpaceGrotesk-SemiBold"}, ttFont=font
        )
    listed.insert(bold, semibold)
    target = FONTS / "space-grotesk/SpaceGrotesk[wght].ttf"
    font.save(target)
    print(f"{target.name}: {[int(i.coordinates['wght']) for i in listed]}, {target.stat().st_size} bytes")


def cut_iosevka(source: Path) -> None:
    keep = {0xFFFD}
    for other in OTHERS:
        keep |= {code for code in TTFont(FONTS / other, lazy=True).getBestCmap() if wanted(code)}
    options = subset.Options()
    options.layout_features = ["ccmp", "locl", "mark", "mkmk"]
    options.name_IDs = ["*"]
    options.notdef_outline = True
    options.glyph_names = False
    options.recalc_timestamp = False
    for weight in WEIGHTS:
        font = subset.load_font(str(source / f"Iosevka-{weight}.ttf"), options)
        cut = subset.Subsetter(options)
        cut.populate(unicodes=keep)
        cut.subset(font)
        target = FONTS / "iosevka" / f"Iosevka-{weight}.ttf"
        subset.save_font(font, str(target), options)
        print(f"{target.name}: {len(font.getBestCmap())} characters, {target.stat().st_size} bytes")


if __name__ == "__main__":
    cut_iosevka(Path(sys.argv[1]))
    name_the_semibold(Path(sys.argv[2]))
