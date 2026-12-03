"""Writes the PNG fixtures Fabric PNG's tests decode. Run it from this folder: python3 make_fixtures.py

Each holds the same 3 x 2 picture, written with a filter per row so every filter is decoded."""
import struct, zlib

PICTURE = [(255, 0, 0, 255), (0, 255, 0, 255), (0, 0, 255, 255), (255, 255, 255, 255), (128, 128, 128, 128), (0, 0, 0, 0)]
W, H = 3, 2

def chunk(kind, body):
    return struct.pack('>I', len(body)) + kind + body + struct.pack('>I', zlib.crc32(kind + body) & 0xffffffff)

def paeth(a, b, c):
    p = a + b - c
    pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
    return a if pa <= pb and pa <= pc else (b if pb <= pc else c)

def filter_rows(rows, step, start_filter):
    out, prev = b'', bytes(len(rows[0])) if rows else b''
    for y, row in enumerate(rows):
        f = (start_filter + y) % 5
        enc = bytearray()
        for x, v in enumerate(row):
            a = row[x - step] if x >= step else 0
            b = prev[x]
            c = prev[x - step] if x >= step else 0
            pred = [0, a, b, (a + b) // 2, paeth(a, b, c)][f]
            enc.append((v - pred) & 0xff)
        out += bytes([f]) + bytes(enc)
        prev = row
    return out

def png(color, depth, rows_of, step, palette=None, trns=None, interlaced=False, start_filter=0):
    ihdr = struct.pack('>IIBBBBB', W, H, depth, color, 0, 0, 1 if interlaced else 0)
    if interlaced:
        raw = b''
        for i, (x0, y0, dx, dy) in enumerate([(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)]):
            xs = list(range(x0, W, dx)); ys = list(range(y0, H, dy))
            if xs and ys:
                raw += filter_rows([rows_of([(x, y) for x in xs]) for y in ys], step, i)
    else:
        raw = filter_rows([rows_of([(x, y) for x in range(W)]) for y in range(H)], step, start_filter)
    body = b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', ihdr)
    if palette: body += chunk(b'PLTE', palette)
    if trns: body += chunk(b'tRNS', trns)
    return body + chunk(b'IDAT', zlib.compress(raw, 9)) + chunk(b'IEND', b'')

px = lambda x, y: PICTURE[y * W + x]
rgba = lambda pts: bytes(v for p in pts for v in px(*p))
open('rgba.png', 'wb').write(png(6, 8, rgba, 4, start_filter=0))
open('interlaced.png', 'wb').write(png(6, 8, rgba, 4, interlaced=True))
rgba16 = lambda pts: b''.join(struct.pack('>H', v * 257) for p in pts for v in px(*p))
open('rgba16.png', 'wb').write(png(6, 16, rgba16, 8, start_filter=2))
pal = b''.join(bytes(p[:3]) for p in PICTURE)
index = lambda pts: bytes(y * W + x for x, y in pts)
open('palette.png', 'wb').write(png(3, 8, index, 1, palette=pal, trns=bytes(p[3] for p in PICTURE), start_filter=3))
# 2-bit grey, 4 x 1: 0, 1, 2, 3
W, H = 4, 1
open('grey2.png', 'wb').write(png(0, 2, lambda pts: bytes([0b00011011]), 1))
open('grey2trns.png', 'wb').write(png(0, 2, lambda pts: bytes([0b00011011]), 1, trns=struct.pack('>H', 1)))
# Data that inflates to more than the rows need, which libpng warns of and Pillow and browsers show:
# 4 x 4 RGB, every pixel (200, 10, 10), then 20 bytes more
W, H = 4, 4
raw = b''.join(b'\0' + bytes([200, 10, 10]) * W for _ in range(H)) + bytes(20)
open('extra.png', 'wb').write(b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', W, H, 8, 2, 0, 0, 0))
                              + chunk(b'IDAT', zlib.compress(raw, 9)) + chunk(b'IEND', b''))
# An index past the palette, which libpng and Pillow show as black: 2 x 1, a palette of red alone, indexes 0 and 5
W, H = 2, 1
open('palette_index.png', 'wb').write(png(3, 8, lambda pts: bytes([0, 5]), 1, palette=b'\xff\x00\x00'))
