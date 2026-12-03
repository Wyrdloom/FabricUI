"""Writes the JPEG fixtures Fabric JPEG's tests decode, and Pillow's decode of each as raw RGBA (`<name>.rgba`, width x
height x 4 bytes, row by row) for the tests to compare with. Run it from this folder: python3 make.py

Needs Pillow (which decodes with libjpeg-turbo) and libjpeg-turbo's cjpeg and djpeg. Each image is the same 37 x 23
picture, an odd size so the last blocks and MCUs are only partly in the picture: smooth gradients with a few hard
edges."""
import io, math, struct, subprocess
from PIL import Image, ImageOps

W, H = 37, 23


def picture():
    im = Image.new('RGB', (W, H))
    px = im.load()
    for y in range(H):
        for x in range(W):
            r, g, b = x * 255 // (W - 1), y * 255 // (H - 1), 128 + int(100 * math.sin(x / 5 + y / 7))
            if 20 <= x < 30 and 5 <= y < 15:
                r, g, b = 220, 30, 40   # a red square
            if abs(x - 2 * y) < 2:
                r, g, b = 10, 10, 200   # a blue line
            if x < 4 and y > 16:
                r, g, b = 255, 255, 255  # a white corner
            px[x, y] = (r, g, b)
    return im


def ppm():
    buf = io.BytesIO()
    picture().save(buf, 'PPM')
    return buf.getvalue()


def cjpeg(name, *args, source=None):
    out = subprocess.run(['cjpeg', '-quality', '90', *args], input=source or ppm(), capture_output=True, check=True).stdout
    open(name, 'wb').write(out)


def narrow(width):
    """The picture's left `width` columns, as PPM."""
    buf = io.BytesIO()
    picture().crop((0, 0, width, H)).save(buf, 'PPM')
    return buf.getvalue()


def pillow(name, im, **opts):
    im.save(name, 'JPEG', quality=90, **opts)


# A minimal baseline encoder, for YCCK, which neither Pillow nor cjpeg writes: 4:4:4, one quality table, and Huffman
# codes 8 bits long for every symbol used (a canonical code, never all ones, since at most 255 symbols are used).
ZIGZAG = [0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14,
          21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60,
          61, 54, 47, 55, 62, 63]


def fdct(block):
    out = [0.0] * 64
    for v in range(8):
        for u in range(8):
            s = 0.0
            for y in range(8):
                for x in range(8):
                    s += (block[y * 8 + x] - 128) * math.cos((2 * x + 1) * u * math.pi / 16) * math.cos((2 * y + 1) * v * math.pi / 16)
            cu = 1 / math.sqrt(2) if u == 0 else 1
            cv = 1 / math.sqrt(2) if v == 0 else 1
            out[v * 8 + u] = s * cu * cv / 4
    return out


def size_bits(v):
    v = abs(v)
    n = 0
    while v:
        n += 1
        v >>= 1
    return n


def ycck_jpeg(planes):
    """planes: four W x H lists of samples, the components as stored (Y, Cb, Cr, K)."""
    q = 4
    bw, bh = (W + 7) // 8, (H + 7) // 8
    symbols = []  # per block per component: (dc_size, dc_bits, [(rs, bits, size)])
    preds = [0] * 4
    for by in range(bh):
        for bx in range(bw):
            for c in range(4):
                block = [planes[c][min(by * 8 + y, H - 1) * W + min(bx * 8 + x, W - 1)] for y in range(8) for x in range(8)]
                coef = [int(round(v / q)) for v in fdct(block)]
                zz = [coef[ZIGZAG[k]] for k in range(64)]
                diff = zz[0] - preds[c]
                preds[c] = zz[0]
                acs, run = [], 0
                last = max([k for k in range(1, 64) if zz[k]] or [0])
                for k in range(1, last + 1):
                    if zz[k] == 0:
                        run += 1
                        continue
                    while run > 15:
                        acs.append((0xF0, 0, 0))
                        run -= 16
                    s = size_bits(zz[k])
                    acs.append(((run << 4) | s, zz[k], s))
                    run = 0
                if last < 63:
                    acs.append((0x00, 0, 0))
                symbols.append((c, size_bits(diff), diff, acs))
    dc_syms = sorted({s[1] for s in symbols})
    ac_syms = sorted({a[0] for s in symbols for a in s[3]})
    dc_code = {s: i for i, s in enumerate(dc_syms)}
    ac_code = {s: i for i, s in enumerate(ac_syms)}
    bits = []

    def put(value, n):
        for i in range(n - 1, -1, -1):
            bits.append((value >> i) & 1)

    def put_value(v, s):
        put(v if v >= 0 else v + (1 << s) - 1, s)

    for c, s, diff, acs in symbols:
        put(dc_code[s], 8)
        put_value(diff, s)
        for rs, v, size in acs:
            put(ac_code[rs], 8)
            put_value(v, size)
    while len(bits) % 8:
        bits.append(1)
    data = bytearray()
    for i in range(0, len(bits), 8):
        b = int(''.join(map(str, bits[i:i + 8])), 2)
        data.append(b)
        if b == 0xFF:
            data.append(0)

    def seg(marker, body):
        return struct.pack('>BBH', 0xFF, marker, len(body) + 2) + body

    out = b'\xff\xd8'
    out += seg(0xEE, b'Adobe' + struct.pack('>HHHB', 100, 0, 0, 2))  # transform 2: YCCK
    out += seg(0xDB, bytes([0]) + bytes([q] * 64))
    out += seg(0xC0, struct.pack('>BHHB', 8, H, W, 4) + b''.join(bytes([i + 1, 0x11, 0]) for i in range(4)))
    out += seg(0xC4, bytes([0x00]) + bytes([0] * 7 + [len(dc_syms)] + [0] * 8) + bytes(dc_syms))
    out += seg(0xC4, bytes([0x10]) + bytes([0] * 7 + [len(ac_syms)] + [0] * 8) + bytes(ac_syms))
    out += seg(0xDA, bytes([4]) + b''.join(bytes([i + 1, 0x00]) for i in range(4)) + bytes([0, 63, 0]))
    return out + bytes(data) + b'\xff\xd9'


def ycck_planes():
    """The picture as YCCK: libjpeg's CMYK -> YCCK takes R = 255 - C and so on, and keeps K."""
    rgb = picture().load()
    planes = [[0] * (W * H) for _ in range(4)]
    for y in range(H):
        for x in range(W):
            r, g, b = rgb[x, y]
            k = 255 - max(r, g, b) // 2  # some K, stored inverted as Adobe does
            # Stored C, M, Y (inverted): with K, they give back roughly the picture
            sc, sm, sy = r, g, b
            rr, gg, bb = 255 - sc, 255 - sm, 255 - sy
            yy = 0.299 * rr + 0.587 * gg + 0.114 * bb
            cb = -0.168736 * rr - 0.331264 * gg + 0.5 * bb + 128
            cr = 0.5 * rr - 0.418688 * gg - 0.081312 * bb + 128
            for c, v in enumerate([yy, cb, cr, k]):
                planes[c][y * W + x] = max(0, min(255, int(round(v))))
    return planes


im = picture()
pillow('baseline_444.jpg', im, subsampling=0)
pillow('baseline_422.jpg', im, subsampling=1)
pillow('baseline_420.jpg', im, subsampling=2)
cjpeg('baseline_411.jpg', '-sample', '4x1,1x1,1x1')
cjpeg('baseline_440.jpg', '-sample', '1x2,1x1,1x1')
cjpeg('mixed_factors.jpg', '-sample', '2x2,2x1,1x2')
cjpeg('odd_factors.jpg', '-sample', '3x2,1x1,1x1')
pillow('grayscale.jpg', im.convert('L'))
pillow('progressive_420.jpg', im, progressive=True, subsampling=2)
cjpeg('progressive_444.jpg', '-progressive', '-sample', '1x1,1x1,1x1')
cjpeg('progressive_gray.jpg', '-progressive', '-grayscale')
cjpeg('restart_420.jpg', '-restart', '1B', '-sample', '2x2,1x1,1x1')
cjpeg('restart_progressive.jpg', '-progressive', '-restart', '1')
pillow('cmyk.jpg', im.convert('CMYK'))
open('ycck.jpg', 'wb').write(ycck_jpeg(ycck_planes()))
exif = Image.Exif()
exif[0x0112] = 6
pillow('orientation6.jpg', im, exif=exif.tobytes())

NAMES = ['baseline_444', 'baseline_422', 'baseline_420', 'baseline_411', 'baseline_440', 'mixed_factors', 'odd_factors',
         'grayscale', 'progressive_420', 'progressive_444', 'progressive_gray', 'restart_420', 'restart_progressive', 'cmyk',
         'ycck', 'orientation6']
for name in NAMES:
    decoded = Image.open(name + '.jpg')
    assert decoded.size == (W, H), name
    open(name + '.rgba', 'wb').write(decoded.convert('RGBA').tobytes())

# Pictures 1 and 2 samples wide with chroma at half height, which libjpeg filters at any width (it leaves only
# half-width planes this narrow unfiltered)
for width in (1, 2):
    name = f'narrow{width}_440'
    cjpeg(name + '.jpg', '-sample', '1x2,1x1,1x1', source=narrow(width))
    decoded = Image.open(name + '.jpg')
    assert decoded.size == (width, H), name
    open(name + '.rgba', 'wb').write(decoded.convert('RGBA').tobytes())

# Files kept as they are, not made again, with Pillow's decode of each (libjpeg-turbo's djpeg gives the same):
# - no_dht.jpg: a 64 x 48 baseline JPEG with its DHT segments taken out, as Motion-JPEG frames and some cameras' pictures
#   leave them out; libjpeg decodes it with the standard tables of the JPEG standard's Annex K.
# - unused_table.jpg: a 34 x 10 progressive JPEG with a byte changed so that a scan refining DC coefficients names DC
#   table 6 and AC table 5 for a component, which the scan never reads and libjpeg doesn't check.
# - two_exif.jpg: a 13 x 9 picture with two EXIF segments, saying orientation 6 (with the "Exif" header written twice,
#   as Pillow wrote it for years) and then 3; Pillow and browsers take the first.
for name, size in (('no_dht', (64, 48)), ('unused_table', (34, 10)), ('two_exif', (13, 9))):
    decoded = Image.open(name + '.jpg')
    assert decoded.size == size, name
    open(name + '.rgba', 'wb').write(decoded.convert('RGBA').tobytes())
assert ImageOps.exif_transpose(Image.open('two_exif.jpg')).size == (9, 13)

# Progressive pictures cut short, with djpeg's decode of each: libjpeg-turbo smooths a progressive picture whose first
# AC coefficients aren't all known exactly, as it does by default. Each is cut halfway through its first scan's data
# (only DC values, some of them), after its second scan (the end marker in place of the third), and two thirds of the
# way through, in a later scan's data
CUT_SHORT = []
for base in ('progressive_420', 'progressive_444', 'progressive_gray', 'restart_progressive'):
    data = open(base + '.jpg', 'rb').read()
    sos = [i for i in range(len(data) - 1) if data[i:i + 2] == b'\xff\xda']
    # The first scan's data, up to the marker after it
    start = sos[0] + 2 + struct.unpack('>H', data[sos[0] + 2:sos[0] + 4])[0]
    end = next(i for i in range(start, len(data)) if data[i] == 0xFF and data[i + 1] not in (0, *range(0xD0, 0xD8)))
    for suffix, cut in (('dc_cut', data[:(start + end) // 2]), ('2scans', data[:sos[2]] + b'\xff\xd9'),
                        ('cut', data[:len(data) * 2 // 3])):
        name = f'{base}_{suffix}'
        open(name + '.jpg', 'wb').write(cut)
        decoded = Image.open(io.BytesIO(subprocess.run(['djpeg', '-pnm'], input=cut, capture_output=True).stdout))
        assert decoded.size == (W, H), name
        open(name + '.rgba', 'wb').write(decoded.convert('RGBA').tobytes())
        CUT_SHORT.append(name)

# The damaged files libjpeg-turbo recovers from, written bit by bit, with djpeg's decode of each
subprocess.run(['python3', 'damaged.py'], check=True)
