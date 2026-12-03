"""Writes the damaged JPEG fixtures, small grey pictures written bit by bit, and libjpeg-turbo's decode of each as raw
RGBA (`<name>.rgba`), which Fabric JPEG's tests expect it to match: libjpeg recovers from each and shows the picture.
Run it from this folder: python3 damaged.py

Needs libjpeg-turbo's djpeg."""
import struct, subprocess

DC_COUNTS = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0]
DC_VALS = list(range(12))
AC_COUNTS = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7D]
AC_VALS = bytes.fromhex(
    "01020300041105122131410613516107227114328191a1082342b1c11552d1f02433627282090a161718191a25262728292a3435363738393a434445464748494a5354"
    "55565758595a636465666768696a737475767778797a838485868788898a92939495969798999aa2a3a4a5a6a7a8a9aab2b3b4b5b6b7b8b9bac2c3c4c5c6c7c8c9cad2"
    "d3d4d5d6d7d8d9dae1e2e3e4e5e6e7e8e9eaf1f2f3f4f5f6f7f8f9fa")


def codes(counts, vals):
    c, k, t = 0, 0, {}
    for l in range(1, 17):
        for _ in range(counts[l - 1]):
            t[vals[k]] = (c, l)
            c += 1
            k += 1
        c <<= 1
    return t


DC, AC = codes(DC_COUNTS, DC_VALS), codes(AC_COUNTS, list(AC_VALS))


class Bits:
    def __init__(s):
        s.bits = []

    def put(s, v, n):
        s.bits += [(v >> i) & 1 for i in range(n - 1, -1, -1)]

    def sym(s, t, x):
        s.put(*t[x])

    def val(s, v):
        n = abs(v).bit_length() if v else 0
        if n:
            s.put(v if v > 0 else v + (1 << n) - 1, n)
        return n

    def dc(s, d):
        s.sym(DC, abs(d).bit_length() if d else 0)
        s.val(d)

    def block(s, d, acs=()):
        s.dc(d)
        for r, v in acs:
            s.sym(AC, r << 4 | abs(v).bit_length())
            s.val(v)
        s.sym(AC, 0x00)

    def bytes(s):
        b = s.bits + [1] * (-len(s.bits) % 8)
        out = bytearray()
        for i in range(0, len(b), 8):
            out.append(int("".join(map(str, b[i:i + 8])), 2))
            if out[-1] == 0xFF:
                out.append(0)
        return bytes(out)


def seg(m, body):
    return bytes([0xFF, m]) + struct.pack(">H", len(body) + 2) + body


def dht(cls, i, counts, vals):
    return seg(0xC4, bytes([cls << 4 | i]) + bytes(counts) + bytes(vals))


DQT = seg(0xDB, bytes([0]) + bytes([4] * 64))
TABLES = dht(0, 0, DC_COUNTS, DC_VALS) + dht(1, 0, AC_COUNTS, AC_VALS)


def jpeg(scan, dri=None, ids=(1,), sos_ids=None):
    """A sequential 32 x 8 picture (four blocks across) of one scan, of components `ids`, all 1 x 1."""
    out = b"\xff\xd8" + DQT + seg(0xC0, struct.pack(">BHHB", 8, 8, 32, len(ids)) + b"".join(bytes([i, 0x11, 0]) for i in ids))
    out += TABLES
    if dri:
        out += seg(0xDD, struct.pack(">H", dri))
    sos = sos_ids or ids
    return out + seg(0xDA, bytes([len(sos)]) + b"".join(bytes([i, 0]) for i in sos) + bytes([0, 63, 0])) + scan + b"\xff\xd9"


def progressive(scans):
    out = b"\xff\xd8" + DQT + seg(0xC2, struct.pack(">BHHB", 8, 8, 32, 1) + bytes([1, 0x11, 0])) + TABLES
    for ss, se, ah, al, data in scans:
        out += seg(0xDA, bytes([1, 1, 0x00, ss, se, ah << 4 | al])) + data
    return out + b"\xff\xd9"


def four(dcs=(40, -20, 30, -50)):
    w = Bits()
    for d in dcs:
        w.block(d)
    return w


files = {}

# A run past the end of block 0: three runs of 16 zeros take it to 49, and a run of 15 to 64, whose value libjpeg
# still reads, and puts in the last coefficient
w = Bits()
w.dc(40)
for _ in range(3):
    w.sym(AC, 0xF0)
w.sym(AC, 0xF1)
w.put(1, 1)
for d in (-20, 30, -50):
    w.block(d)
files["run_past_block"] = jpeg(w.bytes())

# An AC code no table has: libjpeg reads 17 bits and takes symbol 0 (end of block), and decodes on
w = Bits()
w.dc(40)
w.put((1 << 17) - 1, 17)
for d in (-20, 30, -50):
    w.block(d)
files["code_not_in_table"] = jpeg(w.bytes())

# Progressive scans of band 1..=5 whose block 0 places a coefficient past the band: a first pass, at 11, and a
# refinement, at 6
dc = Bits()
for _ in range(4):
    dc.dc(0)
a = Bits()
a.sym(AC, 0xA1)
a.put(1, 1)
for _ in range(3):
    a.sym(AC, 0x06)
    a.val(-40)
    a.sym(AC, 0x00)
files["run_past_band_first"] = progressive([(0, 0, 0, 0, dc.bytes()), (1, 5, 0, 0, a.bytes())])
a = Bits()
for _ in range(4):
    a.sym(AC, 0x01)
    a.put(1, 1)
    a.sym(AC, 0x00)
r = Bits()
r.sym(AC, 0x51)
r.put(1, 1)
r.put(0, 1)
for _ in range(3):
    r.sym(AC, 0x01)
    r.put(1, 1)
    r.put(1, 1)
    r.sym(AC, 0x00)
files["run_past_band_refine"] = progressive([(0, 0, 0, 0, dc.bytes()), (1, 5, 0, 1, a.bytes()), (1, 5, 1, 0, r.bytes())])

# A quantization table of precision 2, which libjpeg reads as 16 bits, as it does any but 0
files["dqt_precision"] = jpeg(four().bytes()).replace(DQT, seg(0xDB, bytes([0x20]) + bytes([0, 4] * 64)))

# Restart intervals of one MCU, with RST1 lost: interval 2 has no data of its own, and interval 3 is still read
# from the data after RST2, as libjpeg finds its place
parts = [four([d]).bytes() for d in (40, -20, 30, -50)]
files["restart_lost"] = jpeg(parts[0] + b"\xff\xd0" + parts[1] + parts[2] + b"\xff\xd2" + parts[3], dri=1)

# An earlier restart marker before the one expected, which libjpeg passes over
files["restart_behind"] = jpeg(parts[0] + b"\xff\xd0" + parts[1] + b"\xff\xd7\xff\xd1" + parts[2] + b"\xff\xd2" + parts[3], dri=1)

# Fill bytes of 0xFF before a stuffed zero: still a data byte of 0xFF
scan = four((1021, -20, 30, -50)).bytes()
assert b"\xff\x00" in scan[:-2]
files["fill_before_stuffing"] = jpeg(scan.replace(b"\xff\x00", b"\xff\xff\xff\x00"))

# Data cut off in block 2's coefficients: libjpeg finishes that block with zero bits and keeps it
w = Bits()
for d, acs in ((40, ()), (-20, ()), (30, ((0, 100), (2, -77), (0, 33))), (-50, ((1, 5),))):
    w.block(d, acs)
files["cut_in_block"] = jpeg(w.bytes()[:5])

# Three components, two with one id: each in the scan is the first with its id not yet in it
w = Bits()
for d in (40, -20, 30, -50, 10, 5, 7, 9, -3, 50, -60, 2):
    w.block(d)
files["shared_ids"] = jpeg(w.bytes(), ids=(1, 1, 2))

# An APP5 segment with a length of 0, which libjpeg reads on after
picture = jpeg(four().bytes())
files["short_segment"] = picture[:2] + b"\xff\xe5\x00\x00" + picture[2:]

# A Huffman table with too many codes that no scan uses
files["unused_bad_table"] = picture[:2] + dht(0, 3, [3] + [0] * 15, [0, 1, 2]) + picture[2:]

# Three components in scans of their own, the third in none: it names quantization table 9, which libjpeg only
# checks for a component a scan reads
y, cb = four((40, -20, 30, -50)), four((10, 20, -30, 5))
head = b"\xff\xd8" + DQT + seg(0xC0, struct.pack(">BHHB", 8, 8, 32, 3) + bytes([1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 9])) + TABLES
scan = lambda i, data: seg(0xDA, bytes([1, i, 0, 0, 63, 0])) + data
files["unscanned_component"] = head + scan(1, y.bytes()) + scan(2, cb.bytes()) + b"\xff\xd9"

for name, data in files.items():
    open(f"{name}.jpg", "wb").write(data)
    ppm = subprocess.run(["djpeg", "-rgb", "-pnm"], input=data, capture_output=True).stdout
    assert ppm.startswith(b"P6\n32 8\n255\n"), name
    rgb = ppm[len(b"P6\n32 8\n255\n"):]
    open(f"{name}.rgba", "wb").write(b"".join(rgb[i:i + 3] + b"\xff" for i in range(0, len(rgb), 3)))
