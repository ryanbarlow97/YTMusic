"""Puts the icons that `crates/ytmusic-ui/src/icons.rs` lists into small fonts. Needs fonttools and an
unpacked https://www.npmjs.com/package/@phosphor-icons/web.

    python3 icons.py package/src
"""

import re
import sys
from pathlib import Path

from fontTools import subset
from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont

here = Path(__file__).parent
listed = (here / "../../crates/ytmusic-ui/src/icons.rs").read_text()
wanted = {int(code, 16) for code in re.findall(r'Icon::new\("\\u\{(\w+)\}"\)', listed)}
# What a font does not have itself, and what it is the mirror image of
MIRRORED = {0xF000: 0xEC24}

for weight in ("Phosphor", "Phosphor-Bold", "Phosphor-Fill"):
    folder = {"Phosphor": "regular"}.get(weight) or weight.split("-")[1].lower()
    font = TTFont(Path(sys.argv[1]) / folder / f"{weight}.ttf")
    codes = font.getBestCmap()
    missing = [hex(code) for code in wanted - set(codes) - set(MIRRORED)]
    assert not missing, f"{weight} lacks {missing}"

    order = font.getGlyphOrder()
    for code, of in MIRRORED.items():
        glyphs, name = font.getGlyphSet(), f"mirrored.{codes[of]}"
        width = font["hmtx"][codes[of]][0]
        drawn = DecomposingRecordingPen(glyphs)
        glyphs[codes[of]].draw(drawn)
        pen = TTGlyphPen(None)
        drawn.replay(TransformPen(pen, (-1, 0, 0, 1, width, 0)))
        order.append(name)
        font.setGlyphOrder(order)
        font["glyf"][name] = pen.glyph()
        font["glyf"][name].recalcBounds(font["glyf"])
        font["hmtx"][name] = (width, font["glyf"][name].xMin)
        for table in font["cmap"].tables:
            table.cmap[code] = name
    options = subset.Options()
    options.name_IDs = ["*"]
    options.layout_features = []
    subsetter = subset.Subsetter(options)
    subsetter.populate(unicodes=wanted)
    subsetter.subset(font)
    # What they say about where they begin is not true
    for name, (width, _) in font["hmtx"].metrics.items():
        glyph = font["glyf"][name]
        glyph.recalcBounds(font["glyf"])
        font["hmtx"][name] = (width, glyph.xMin)
    font.save(here / f"{weight}.ttf")
