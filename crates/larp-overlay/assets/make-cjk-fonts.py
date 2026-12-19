"""VODKA custom: makes the Chinese fonts the overlays fall back to from Archivo.

Each font holds the characters the translations in src/i18n/zh_cn.rs (Simplified,
the SC fonts) or src/i18n/zh_tw.rs (Traditional, the TC fonts) use that Archivo
lacks, and the common Chinese punctuation. Run it again whenever a translation
uses a character the fonts lack; the tests in src/text.rs name it.

    python make-cjk-fonts.py DIR

DIR holds NotoSansSC-Medium.otf, NotoSansSC-Bold.otf, NotoSansTC-Medium.otf and
NotoSansTC-Bold.otf from https://github.com/notofonts/noto-cjk (Sans/SubsetOTF),
which licenses them under the SIL Open Font License 1.1 (OFL.txt here).
Requires fonttools (tested with 4.66.0).
"""

import re
import sys
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont

HERE = Path(__file__).resolve().parent
CRATE = HERE.parent
ENTRY = re.compile(r'^\s*\("((?:[^"\\]|\\.)*)", "((?:[^"\\]|\\.)*)"\),$', re.M)
PUNCTUATION = "，。、；：！？（）「」『』【】《》〈〉—～·％　"


def translations(table):
    text = (CRATE / "src" / "i18n" / table).read_text(encoding="utf-8")
    return "".join(to for _, to in ENTRY.findall(text))


def main():
    source = Path(sys.argv[1])
    archivo = set(TTFont(HERE / "Regular.ttf").getBestCmap())
    for region, table in (("SC", "zh_cn.rs"), ("TC", "zh_tw.rs")):
        chars = {ord(c) for c in translations(table) + PUNCTUATION} - archivo
        for weight in ("Medium", "Bold"):
            name = f"NotoSans{region}-{weight}.otf"
            font = TTFont(source / name)
            missing = sorted(chars - set(font.getBestCmap()))
            assert not missing, f"{name} lacks {''.join(map(chr, missing))}"
            options = subset.Options()
            options.layout_features = []
            options.hinting = False
            options.notdef_outline = True
            options.name_IDs = [0, 1, 2, 3, 4, 5, 6, 13, 14]
            subsetter = subset.Subsetter(options)
            subsetter.populate(unicodes=sorted(chars))
            subsetter.subset(font)
            font.save(HERE / "cjk" / name)
            print(f"{name}: {len(chars)} characters, {(HERE / 'cjk' / name).stat().st_size} bytes")


if __name__ == "__main__":
    main()
