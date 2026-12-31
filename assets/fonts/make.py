"""Makes the app's fonts from the variable Mona Sans that the Electron app came with, in the weights and
with the letter spacing that it used, as iced has neither. They have a name of their own because the
licence keeps "Mona" for the original. Needs fonttools.

    python3 make.py "MonaSans-VariableFont_wdth,wght.ttf"
"""

import sys
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

# File, family, the weight that the app asks for, the real one, the width in percent, letter spacing in
# thousandths of an em, and whether all digits are as wide as each other
FONTS = [
    ("Regular", "YTMusic Sans", 400, 450, 100, -3, True),
    ("Medium", "YTMusic Sans", 500, 550, 100, -3, True),
    ("SemiBold", "YTMusic Sans", 600, 640, 100, -3, True),
    ("Bold", "YTMusic Sans", 700, 730, 100, -3, True),
    ("Title", "YTMusic Sans Title", 800, 800, 100, -35, True),
    ("Headline", "YTMusic Sans Headline", 800, 800, 106, -35, True),
    ("Heading", "YTMusic Sans Heading", 800, 780, 100, -24, True),
    ("Label", "YTMusic Sans Label", 800, 740, 100, -15, True),
    ("Figure", "YTMusic Sans Figure", 800, 820, 100, -50, False),
]

for file, family, asked, weight, width, spacing, is_tabular in FONTS:
    font = instancer.instantiateVariableFont(TTFont(sys.argv[1]), {"wght": weight, "wdth": width})
    options = subset.Options()
    options.name_IDs = ["*"]
    options.layout_features += ["tnum"]
    if spacing < -10:
        # Letters with space between them do not join
        options.layout_features = [f for f in options.layout_features if f not in ("liga", "clig")]
    subsetter = subset.Subsetter(options)
    subsetter.populate(unicodes=font.getBestCmap())
    subsetter.subset(font)

    # As `tabular-nums` does
    rows = [row for row in font["GSUB"].table.FeatureList.FeatureRecord if row.FeatureTag == "tnum"]
    for lookup in rows[0].Feature.LookupListIndex if is_tabular else []:
        for part in font["GSUB"].table.LookupList.Lookup[lookup].SubTable:
            part = getattr(part, "ExtSubTable", part)
            for table in font["cmap"].tables:
                for code, glyph in table.cmap.items():
                    if chr(code).isdigit():
                        table.cmap[code] = part.mapping.get(glyph, glyph)

    widths = font["hmtx"].metrics
    move = round(font["head"].unitsPerEm * spacing / 1000)
    for glyph, (advance, side) in widths.items():
        if advance:
            widths[glyph] = (advance + move, side)

    font["OS/2"].usWeightClass = asked
    names = font["name"]
    for number in {record.nameID for record in names.names} & {16, 17, 21, 22, 25}:
        names.removeNames(nameID=number)
    postscript = f"{family.replace(' ', '')}-{file}"
    for number, value in {1: family, 2: file, 3: postscript, 4: f"{family} {file}", 6: postscript}.items():
        names.setName(value, number, 3, 1, 0x409)
        names.setName(value, number, 1, 0, 0)
    font.save(Path(__file__).parent / f"MonaSans-{file}.ttf")
