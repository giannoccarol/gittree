"""Makes the fonts of GitTree from the variable DM Sans.

    python3 make.py DMSans[opsz,wght].ttf      (needs fonttools and brotli)

GPUI has neither letter spacing nor optical sizes, so each kind of text has a
family of its own, with the space already in the width of its letters.
DM Sans: https://github.com/googlefonts/dm-fonts, SIL Open Font License 1.1.
"""

import sys
from pathlib import Path

from fontTools.subset import Options, Subsetter
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

WEIGHTS = {400: "Regular", 500: "Medium", 600: "SemiBold", 700: "Bold"}
# Family: size of its drawing, space after each letter in thousandths, weights.
FAMILIES = {
    "Text": (12, -11, (400, 500, 600, 700)),
    "Button": (12, 0, (400, 500, 600, 700)),
    "Caption": (10, 75, (600,)),
    "Title": (16, -25, (600, 700)),
    "Display": (40, -55, (700,)),
}
LETTERS = [*range(0x20, 0x7F), *range(0xA0, 0x180), *range(0x2010, 0x2028)]
SIGNS = [0x2030, 0x2032, 0x2033, 0x2039, 0x203A, 0x20AC, 0x2122, 0x2190, 0x2191, 0x2192, 0x2193, 0x2212]


def rename(font, family, style):
    """The names by which Windows, macOS and Linux find a weight."""
    regular = style in ("Regular", "Bold")
    names = {
        1: family if regular else f"{family} {style}",
        2: style if regular else "Regular",
        3: f"{family.replace(' ', '')}-{style}",
        4: f"{family} {style}",
        6: f"{family.replace(' ', '')}-{style}",
        16: family,
        17: style,
    }
    table = font["name"]
    kept = [name for name in table.names if name.nameID in (0, 5, 13, 14) and name.platformID == 3]
    table.names = kept
    for number, text in names.items():
        table.setName(text, number, 3, 1, 0x409)


def make(source, family, size, space, weight):
    font = instantiateVariableFont(TTFont(source), {"opsz": size, "wght": weight})
    options = Options()
    options.layout_features = ["kern", "mark", "mkmk", "ccmp", "locl", "liga", "calt", "tnum"]
    options.name_IDs = ["*"]
    options.notdef_outline = True
    subsetter = Subsetter(options)
    subsetter.populate(unicodes=LETTERS + SIGNS)
    subsetter.subset(font)
    marks = font["GDEF"].table.GlyphClassDef.classDefs if "GDEF" in font else {}
    metrics = font["hmtx"].metrics
    for name, (width, left) in metrics.items():
        if width and marks.get(name) != 3:
            metrics[name] = (width + space, left)
    font["OS/2"].usWeightClass = weight
    # Typographic metrics, and never the italic or bold of another family.
    font["OS/2"].fsSelection = 0x80 | (0x40 if weight == 400 else 0) | (0x20 if weight == 700 else 0)
    font["head"].macStyle = 1 if weight == 700 else 0
    if "STAT" in font:
        del font["STAT"]
    style = WEIGHTS[weight]
    rename(font, f"DM Sans {family}", style)
    font.flavor = None
    font.save(Path(__file__).parent / f"DMSans{family}-{style}.ttf")


for family, (size, space, weights) in FAMILIES.items():
    for weight in weights:
        make(sys.argv[1], family, size, space, weight)
