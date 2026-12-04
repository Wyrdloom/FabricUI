"""Writes FabricShape/src/syllabic_tables.rs: what the Indic, Khmer, Myanmar and Universal shapers
need to know about each character.

    python3 generate.py <folder holding the UCD files>

The files (from https://www.unicode.org/Public/16.0.0/ucd/, the version FabricUnicode's tables are
made from): IndicSyllabicCategory.txt, IndicPositionalCategory.txt, Blocks.txt, ArabicShaping.txt,
DerivedCoreProperties.txt, UnicodeData.txt, Scripts.txt and PropertyValueAliases.txt.

The shaping categories are HarfBuzz's, worked out by its own generators (harfbuzz/, with the
Microsoft data they read, under their licences: harfbuzz/COPYING, harfbuzz/ms-use/COPYING), so
characters are classed exactly as HarfBuzz classes them. Those generators pack their tables with
HarfBuzz's packTab; harfbuzz/packTab.py stands in for it and hands the values over instead, and
this writes them as sorted lists of ranges, merged where neighbours share a value.

Every file in harfbuzz/ but packTab.py is HarfBuzz's own, unchanged, from HarfBuzz HB_VERSION
(below): its generators, the Microsoft data, and the syllable machines (*.rl) and Indic header
whose numbering of the categories and positions the tables and the shapers' `cat` and `pos`
constants use. The numbers are read from those files and checked against the shapers' constants,
so a HarfBuzz that renumbers them stops this with an error instead of misclassing characters. To
move to a newer HarfBuzz, copy its files over these, run this, and compare the shapers with it."""
import json, os, re, subprocess, sys, tempfile

UCD = sys.argv[1]
VERSION = '16.0.0'
HB_VERSION = '15.0.0'
HERE = os.path.dirname(os.path.abspath(__file__))
HB = os.path.join(HERE, 'harfbuzz')
OUT = os.path.join(HERE, '..', 'src', 'syllabic_tables.rs')

def ucd(name):
    return os.path.join(UCD, name)

def lines(path):
    for line in open(path, encoding='utf-8'):
        line = line.split('#', 1)[0].strip()
        if line:
            yield [f.strip() for f in line.split(';')]

def run(script, args):
    """One of HarfBuzz's generators: the values it packs (codepoint -> value) and its default, and
    what it printed."""
    with tempfile.TemporaryDirectory() as tmp:
        out = os.path.join(tmp, 'pack.json')
        env = dict(os.environ, PYTHONPATH=HB, PACK_OUT=out)
        printed = subprocess.run([sys.executable, script, '--rust'] + args, cwd=HB, env=env, capture_output=True, text=True, check=True).stdout
        data = json.load(open(out))
    return {int(k): v for k, v in data['data'].items()}, data['default'], printed

def ranges(values, default):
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

# The categories' numbers, as HarfBuzz's syllable machines export them (Indic, Khmer and Myanmar
# share one numbering), and the positions, as its Indic header numbers them
def exports(name):
    return [(k, int(v)) for k, v in re.findall(r'^export\s+(\w+)\s*=\s*(\d+)\s*;', open(os.path.join(HB, name), encoding='utf-8').read(), re.M)]
INDIC_CATS = {}
for machine in ('hb-ot-shaper-indic-machine.rl', 'hb-ot-shaper-khmer-machine.rl', 'hb-ot-shaper-myanmar-machine.rl'):
    for k, v in exports(machine):
        assert INDIC_CATS.setdefault(k, v) == v, f'{machine} numbers {k} {v}, another machine {INDIC_CATS[k]}'
USE_CATS = dict(exports('hb-ot-shaper-use-machine.rl'))
header = open(os.path.join(HB, 'hb-ot-shaper-indic.hh'), encoding='utf-8').read()
POSITIONS = {k: int(v) for k, v in re.findall(r'\bPOS_(\w+)\s*=\s*(\d+)', header.split('enum ot_position_t', 1)[1].split('};', 1)[0])}
assert INDIC_CATS and USE_CATS and POSITIONS

def constants(path, module):
    """A shaper's `mod <module> { pub const NAME: u8 = N; ... }`."""
    src = open(os.path.join(HERE, '..', 'src', path), encoding='utf-8').read()
    body = re.search(r'pub\(crate\) mod ' + module + r' \{(.*?)\n\}', src, re.S).group(1)
    return {k: int(v) for k, v in re.findall(r'pub const (\w+): u8 = (\d+);', body)}
def check(path, module, numbers):
    named = {k.upper(): v for k, v in numbers.items()}
    for k, v in constants(path, module).items():
        assert named.get(k) == v, f'{path} {module}::{k} is {v}; HarfBuzz {HB_VERSION} numbers it {named.get(k)}'
check('indic.rs', 'cat', INDIC_CATS)
check('indic.rs', 'pos', POSITIONS)
check('universal.rs', 'cat', USE_CATS)

# Indic, Khmer and Myanmar: each character's category and position
values, default, printed = run('gen-indic-table.py', [ucd('IndicSyllabicCategory.txt'), ucd('IndicPositionalCategory.txt'), ucd('Blocks.txt')])
short = {s: long for long, s in re.findall(r'use (\w+)\s+as\s+(\w+);', printed)}
def indic_value(v):
    cat, pos = re.match(r'indic_combine_categories\((\w+), (\w+)\)', v).groups()
    return (INDIC_CATS[short[cat][len('OT_'):]], POSITIONS[short[pos][len('POS_'):]])
indic = ranges({cp: indic_value(v) for cp, v in values.items()}, indic_value(default))
assert indic_value(default) == (INDIC_CATS['X'], POSITIONS['END'])

# The Universal Shaping Engine: each character's category
values, default, _ = run('gen-use-table.py', [ucd(f) for f in ('IndicSyllabicCategory.txt', 'IndicPositionalCategory.txt', 'ArabicShaping.txt', 'DerivedCoreProperties.txt', 'UnicodeData.txt', 'Blocks.txt', 'Scripts.txt')] + [os.path.join(HB, 'ms-use', 'IndicSyllabicCategory-Additional.txt'), os.path.join(HB, 'ms-use', 'IndicPositionalCategory-Additional.txt')])
assert default == 'O'
use = ranges({cp: USE_CATS[v] for cp, v in values.items()}, 0)

# Vowel constraints: sequences of characters that look like another vowel, in which a dotted circle
# goes before the last, for the script of the first (by its OpenType tag)
iso_of = {f[2]: f[1] for f in lines(ucd('PropertyValueAliases.txt')) if f[0] == 'sc'}
script_of = {}
for f in lines(ucd('Scripts.txt')):
    a, _, b = f[0].partition('..')
    for cp in range(int(a, 16), int(b or a, 16) + 1):
        script_of[cp] = f[1]
def tag(iso):
    special = {'Nkoo': 'nko ', 'Laoo': 'lao ', 'Yiii': 'yi  ', 'Vaii': 'vai '}
    return special.get(iso, iso.lower())
constraints = []
for f in lines(os.path.join(HB, 'ms-use', 'IndicShapingInvalidCluster.txt')):
    seq = [int(x, 16) for x in f[0].split()]
    assert 2 <= len(seq) <= 3, seq
    constraints.append((tag(iso_of[script_of[seq[0]]]), seq))
constraints.sort(key=lambda c: (c[0], c[1]))

# Characters after which a word starts, for Indic's `init`: those of general category Cc, N*, P*,
# S* or Z* (HarfBuzz's categories outside FORMAT..NON_SPACING_MARK)
gc = {}
first = None
for f in lines(ucd('UnicodeData.txt')):
    cp = int(f[0], 16)
    if f[1].endswith(', First>'):
        first = cp
        continue
    if f[1].endswith(', Last>'):
        for c in range(first, cp + 1):
            gc[c] = f[2]
    else:
        gc[cp] = f[2]
word_starts_after = ranges({cp: 1 for cp, cat in gc.items() if cat == 'Cc' or cat[0] in 'NPSZ'}, 0)

out = "// Made by tools/generate.py from HarfBuzz's generators (tools/harfbuzz) and the Unicode Character\n"
out += f"// Database {VERSION}, HarfBuzz {HB_VERSION}. Don't edit by hand.\n\n"
out += "/// Each character's Indic, Khmer and Myanmar category and position (others: X and END).\n"
out += "pub(crate) static INDIC: &[(u32, u32, (u8, u8))] = &[\n" + ''.join(f'    ({a:#x}, {b:#x}, ({v[0]}, {v[1]})),\n' for a, b, v in indic) + "];\n\n"
out += "/// Each character's Universal Shaping Engine category (others: O, 0).\n"
out += "pub(crate) static USE: &[(u32, u32, u8)] = &[\n" + ''.join(f'    ({a:#x}, {b:#x}, {v}),\n' for a, b, v in use) + "];\n\n"
out += "/// Character sequences that look like another vowel, by script: a dotted circle goes before the\n/// last (0: no third character).\n"
out += "pub(crate) static VOWEL_CONSTRAINTS: &[(&[u8; 4], [u32; 3])] = &[\n" + ''.join('    (b"{}", [{}]),\n'.format(t, ', '.join(f'{c:#x}' for c in (seq + [0])[:3])) for t, seq in constraints) + "];\n\n"
out += "/// Characters after which a word starts (general category Cc, N*, P*, S* or Z*).\n"
out += "pub(crate) static WORD_STARTS_AFTER: &[(u32, u32)] = &[\n" + ''.join(f'    ({a:#x}, {b:#x}),\n' for a, b, _ in word_starts_after) + "];\n"
open(OUT, 'w', encoding='utf-8').write(out)
print(f'wrote {OUT}: {len(indic)} Indic, {len(use)} USE, {len(constraints)} constraints, {len(word_starts_after)} word ranges')
