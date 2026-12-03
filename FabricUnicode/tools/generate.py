"""Writes FabricUnicode/src/tables.rs from the Unicode Character Database.

    python3 generate.py <folder holding the UCD files>

The files (from https://www.unicode.org/Public/16.0.0/ucd/): UnicodeData.txt, Scripts.txt,
PropertyValueAliases.txt, ArabicShaping.txt, BidiBrackets.txt, BidiMirroring.txt,
extracted/DerivedBidiClass.txt, emoji/emoji-data.txt, LineBreak.txt, CompositionExclusions.txt.
Without CompositionExclusions.txt, Python's own copy of the same UCD version (unicodedata) says
which characters are excluded from composition. Each table is a sorted list of ranges, merged where neighbours share a value."""
import os, re, sys, unicodedata

UCD = sys.argv[1]
VERSION = '16.0.0'
OUT = os.path.join(os.path.dirname(__file__), '..', 'src', 'tables.rs')

def path(name):
    """A UCD file, where an unpacked UCD has it (extracted/, emoji/) or loose in the folder."""
    for candidate in (name, os.path.basename(name)):
        full = os.path.join(UCD, candidate)
        if os.path.exists(full):
            return full
    raise FileNotFoundError(os.path.join(UCD, name))

def lines(name):
    for line in open(path(name), encoding='utf-8'):
        line = line.split('#', 1)[0].strip()
        if line:
            yield [f.strip() for f in line.split(';')]

def cps(field):
    a, _, b = field.partition('..')
    return int(a, 16), int(b or a, 16)

def ranges(values, default):
    """values: dict cp -> value. Merged (start, end, value) ranges, leaving out the default."""
    out = []
    for cp in sorted(values):
        v = values[cp]
        if v == default:
            continue
        if out and out[-1][1] == cp - 1 and out[-1][2] == v:
            out[-1][1] = cp
        else:
            out.append([cp, cp, v])
    return out

def fill(values, a, b, v):
    for cp in range(a, b + 1):
        values[cp] = v

# General category, for marks; canonical combining classes and decompositions, for normalising
gc = {}
ccc = {}
decomposition = {}
first = None
for f in lines('UnicodeData.txt'):
    cp = int(f[0], 16)
    if f[1].endswith(', First>'):
        first = cp
        continue
    if f[1].endswith(', Last>'):
        fill(gc, first, cp, f[2])
    else:
        gc[cp] = f[2]
    ccc[cp] = int(f[3])
    if f[5] and not f[5].startswith('<'):
        decomposition[cp] = [int(x, 16) for x in f[5].split()]

# Compositions: each two-character decomposition, unless its character is excluded from
# composition (Full_Composition_Exclusion) or isn't a starter. Hangul is worked out, not listed.
try:
    excluded = {cps(f[0])[0] for f in lines('CompositionExclusions.txt')}
except FileNotFoundError:
    if unicodedata.unidata_version != VERSION:
        sys.exit(f'CompositionExclusions.txt is needed (Python has UCD {unicodedata.unidata_version}, not {VERSION})')
    excluded = {cp for cp, d in decomposition.items() if len(d) == 2 and not unicodedata.is_normalized('NFC', chr(cp))}
compositions = sorted((d[0], d[1], cp) for cp, d in decomposition.items()
                      if len(d) == 2 and cp not in excluded and ccc[cp] == 0 and ccc.get(d[0], 0) == 0)

# Bidi classes: the @missing defaults, then each listed code point
BIDI = ['L', 'R', 'AL', 'EN', 'ES', 'ET', 'AN', 'CS', 'NSM', 'BN', 'B', 'S', 'WS', 'ON', 'LRE', 'LRO', 'RLE', 'RLO', 'PDF', 'LRI', 'RLI', 'FSI', 'PDI']
LONG = {'Left_To_Right': 'L', 'Right_To_Left': 'R', 'Arabic_Letter': 'AL', 'European_Terminator': 'ET', 'Boundary_Neutral': 'BN'}
bidi = {}
for line in open(path('extracted/DerivedBidiClass.txt'), encoding='utf-8'):
    m = re.match(r'# @missing: ([0-9A-F.]+); (\w+)', line)
    if m:
        a, b = cps(m.group(1))
        if (a, b) != (0, 0x10FFFF):
            fill(bidi, a, b, LONG[m.group(2)])
for f in lines('extracted/DerivedBidiClass.txt'):
    a, b = cps(f[0])
    fill(bidi, a, b, f[1])

brackets = [(int(f[0], 16), int(f[1], 16), f[2]) for f in lines('BidiBrackets.txt')]
mirror = sorted((int(f[0], 16), int(f[1], 16)) for f in lines('BidiMirroring.txt'))

# Scripts, by their four-letter codes
codes = {}
for f in lines('PropertyValueAliases.txt'):
    if f[0] == 'sc':
        codes[f[2]] = f[1]
        for alias in f[3:]:
            codes[alias] = f[1]
script_names = sorted(set(codes.values()))
for special in ['Zinh', 'Zyyy', 'Zzzz']:
    script_names.remove(special)
script_names = ['Zzzz', 'Zyyy', 'Zinh'] + script_names
script = {}
for f in lines('Scripts.txt'):
    a, b = cps(f[0])
    fill(script, a, b, codes[f[1]])

# Arabic joining: listed in ArabicShaping.txt; otherwise marks and format characters are
# transparent, and everything else doesn't join
joining = {}
for cp, cat in gc.items():
    if cat in ('Mn', 'Me', 'Cf'):
        joining[cp] = 'T'
for f in lines('ArabicShaping.txt'):
    joining[int(f[0], 16)] = f[2]

# Each mark's category: 1 Mn, 2 Mc, 3 Me
MARK_CATS = ['Mn', 'Mc', 'Me']
marks = {cp: MARK_CATS.index(cat) + 1 for cp, cat in gc.items() if cat in MARK_CATS}

EMOJI_PROPS = ['Emoji', 'Emoji_Presentation', 'Emoji_Modifier', 'Emoji_Modifier_Base', 'Emoji_Component', 'Extended_Pictographic']
emoji = {}
for f in lines('emoji/emoji-data.txt'):
    a, b = cps(f[0])
    bit = 1 << EMOJI_PROPS.index(f[1])
    for cp in range(a, b + 1):
        emoji[cp] = emoji.get(cp, 0) | bit

# Line breaking, as far as Fabric UI wraps: where a break may come between two characters
# that aren't spaces (ideographs), and characters a line mustn't start with
LB_IDEOGRAPHIC = {'ID', 'H2', 'H3', 'JL', 'JV', 'JT', 'CJ', 'EB', 'EM'}
LB_NO_START = {'CL', 'CP', 'EX', 'IS', 'NS'}
breaks = {}
for f in lines('LineBreak.txt'):
    a, b = cps(f[0])
    v = 1 if f[1] in LB_IDEOGRAPHIC else 2 if f[1] in LB_NO_START else 0
    fill(breaks, a, b, v)

def table(name, rows, kind, fmt):
    body = ''.join(f'    ({a:#x}, {b:#x}, {fmt(v)}),\n' for a, b, v in rows)
    return f'pub(crate) static {name}: &[(u32, u32, {kind})] = &[\n{body}];\n\n'

out = f'// Made by tools/generate.py from the Unicode Character Database {VERSION}. Don\'t edit by hand.\n\n'
out += f'pub const UNICODE_VERSION: &str = "{VERSION}";\n\n'
out += '#[cfg(feature = "scripts")]\npub(crate) static SCRIPT_CODES: &[&str] = &[' + ', '.join(f'"{c}"' for c in script_names) + '];\n\n'
out += table('MARKS', ranges(marks, 0), 'u8', str)
out += table('EMOJI', ranges(emoji, 0), 'u8', str)
out += table('LINE_BREAK', ranges(breaks, 0), 'u8', str)
out += '#[cfg(feature = "bidi")]\n' + table('BIDI', ranges(bidi, 'L'), 'u8', lambda v: str(BIDI.index(v)))
out += '#[cfg(feature = "bidi")]\npub(crate) static BRACKETS: &[(u32, u32, bool)] = &[\n' + ''.join(f'    ({a:#x}, {b:#x}, {"true" if t == "o" else "false"}),\n' for a, b, t in brackets) + '];\n\n'
out += '#[cfg(feature = "bidi")]\npub(crate) static MIRROR: &[(u32, u32)] = &[\n' + ''.join(f'    ({a:#x}, {b:#x}),\n' for a, b in mirror) + '];\n\n'
out += '#[cfg(feature = "scripts")]\n' + table('SCRIPTS', ranges(script, 'Zzzz'), 'u8', lambda v: str(script_names.index(v)))
JT = ['U', 'T', 'R', 'L', 'D', 'C']
out += '#[cfg(feature = "scripts")]\n' + table('JOINING', ranges(joining, 'U'), 'u8', lambda v: str(JT.index(v)))
out += '#[cfg(feature = "normalization")]\n' + table('COMBINING_CLASS', ranges(ccc, 0), 'u8', str)
out += '#[cfg(feature = "normalization")]\npub(crate) static DECOMPOSITIONS: &[(u32, u32, u32)] = &[\n' + ''.join(f'    ({cp:#x}, {d[0]:#x}, {d[1] if len(d) > 1 else 0:#x}),\n' for cp, d in sorted(decomposition.items())) + '];\n\n'
out += '#[cfg(feature = "normalization")]\npub(crate) static COMPOSITIONS: &[(u32, u32, u32)] = &[\n' + ''.join(f'    ({a:#x}, {b:#x}, {ab:#x}),\n' for a, b, ab in compositions) + '];\n\n'
open(OUT, 'w').write(out)
print(f'wrote {OUT}: {len(out) // 1024} KB')
