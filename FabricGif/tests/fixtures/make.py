"""Writes the GIF fixtures Fabric GIF's tests decode, and Pillow's decode of each as raw RGBA.

Run it from this folder: python3 make.py

Most fixtures are written by the small GIF writer below, so each feature is used exactly as the
test needs it (code sizes, clear codes, interlacing, palettes, disposal); two come from Pillow's
and ImageMagick's own writers. Next to each `name.gif` it writes `name.rgba`, every frame's
pixels one after another, and `name.info`: width, height, frame count, loop count (-1 for none)
and each frame's delay in milliseconds. The expected pixels are Pillow's decode: of the whole
file for a still image, and of each frame on its own for an animation, drawn onto the canvas as
browsers draw it (see `composited`)."""
import io, os, random, struct, subprocess
from PIL import Image

random.seed(7)
W, H = 37, 23


def lzw(indices, min_size, clear_when_full=True):
    """LZW codes for `indices`, packed into bytes least significant bit first, as GIF wants."""
    clear, end = 1 << min_size, (1 << min_size) + 1
    out, acc, nbits = bytearray(), 0, 0
    size = min_size + 1

    def emit(code):
        nonlocal acc, nbits
        acc |= code << nbits
        nbits += size
        while nbits >= 8:
            out.append(acc & 0xff)
            acc >>= 8
            nbits -= 8

    def reset():
        return {(i,): i for i in range(clear)}, end + 1

    table, nxt = reset()
    emit(clear)
    w = ()
    for k in indices:
        wk = w + (k,)
        if wk in table:
            w = wk
            continue
        emit(table[w])
        if nxt < 4096:
            table[wk] = nxt
            if nxt == (1 << size) and size < 12:
                size += 1
            nxt += 1
        elif clear_when_full:
            emit(clear)
            table, nxt = reset()
            size = min_size + 1
        w = (k,)
    if w:
        emit(table[w])
    emit(end)
    if nbits:
        out.append(acc & 0xff)
    return bytes(out)


def blocks(data):
    """Data split into sub-blocks of up to 255 bytes, then the empty block that ends them."""
    out = b''
    for i in range(0, len(data), 255):
        part = data[i:i + 255]
        out += bytes([len(part)]) + part
    return out + b'\x00'


def table_bits(palette):
    """The size field of a colour table: 2^(n+1) entries."""
    n = 0
    while (2 << n) < len(palette) // 3:
        n += 1
    return n


def padded(palette):
    n = table_bits(palette)
    return palette + bytes((2 << n) * 3 - len(palette))


def frame(indices, w, h, x=0, y=0, palette=None, interlaced=False, transparent=None, disposal=0, delay=0,
          min_size=None, clear_when_full=True, gce=True):
    out = b''
    if gce:
        flags = (disposal << 2) | (1 if transparent is not None else 0)
        out += b'\x21\xf9\x04' + struct.pack('<BHB', flags, delay, transparent or 0) + b'\x00'
    flags = 0
    if palette:
        flags |= 0x80 | table_bits(palette)
    if interlaced:
        flags |= 0x40
    out += b'\x2c' + struct.pack('<HHHHB', x, y, w, h, flags)
    if palette:
        out += padded(palette)
    rows = [indices[r * w:(r + 1) * w] for r in range(h)]
    if interlaced:
        order = list(range(0, h, 8)) + list(range(4, h, 8)) + list(range(2, h, 4)) + list(range(1, h, 2))
        rows = [rows[r] for r in order]
    flat = [v for row in rows for v in row]
    if min_size is None:
        min_size = max(2, (max(flat) if flat else 1).bit_length())
    return out + bytes([min_size]) + blocks(lzw(flat, min_size, clear_when_full))


def gif(w, h, frames, palette=None, loops=None, background=0, version=b'89a', comment=None):
    flags = (0x80 | 0x70 | table_bits(palette)) if palette else 0x70
    out = b'GIF' + version + struct.pack('<HHBBB', w, h, flags, background, 0)
    if palette:
        out += padded(palette)
    if loops is not None:
        out += b'\x21\xff\x0bNETSCAPE2.0\x03\x01' + struct.pack('<H', loops) + b'\x00'
    if comment:
        out += b'\x21\xfe' + blocks(comment)
    return out + b''.join(frames) + b'\x3b'


# A 256-colour palette: a colour cube with a grey ramp
PAL256 = bytes(v for i in range(256) for v in ((i * 37) % 256, (i * 91) % 256, (i * 53 + 17) % 256))
# A picture: gradients with a few hard edges
PICTURE = [((x * 7 + y * 3) + (64 if (x // 9 + y // 6) % 2 else 0)) % 256 for y in range(H) for x in range(W)]
FOUR = bytes([255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255])


def write(name, data):
    open(name + '.gif', 'wb').write(data)


# GIF87a, with no graphic control extension
write('still', gif(W, H, [frame(PICTURE, W, H, min_size=8, gce=False)], PAL256, version=b'87a'))
write('interlaced', gif(W, H, [frame(PICTURE, W, H, interlaced=True, min_size=8)], PAL256, comment=b'interlaced rows'))
# Four colours, the smallest code size, so codes start at 3 bits
write('four', gif(W, H, [frame([(x // 3 + y // 2) % 4 for y in range(H) for x in range(W)], W, H, min_size=2)], FOUR))
# Random indexes over a larger image fill the code table, with a clear code each time
NOISE_W, NOISE_H = 96, 64
noise = [random.randrange(256) for _ in range(NOISE_W * NOISE_H)]
write('noise', gif(NOISE_W, NOISE_H, [frame(noise, NOISE_W, NOISE_H, min_size=8)], PAL256))
# The same with no clear code once the table is full: the decoder must keep 12-bit codes
write('noclear', gif(NOISE_W, NOISE_H, [frame(noise, NOISE_W, NOISE_H, min_size=8, clear_when_full=False)], PAL256))
# Only a local palette, a frame smaller than the canvas, and a transparent index
local = bytes([10, 20, 30, 200, 100, 50, 0, 128, 255, 250, 250, 0])
write('local', gif(W, H, [frame([(x + y) % 4 for y in range(15) for x in range(20)], 20, 15, x=5, y=4, palette=local, transparent=2)]))

# Animations: a still background, then frames over part of it with each disposal method
BG = [(x // 4 + y // 4) % 2 * 3 + 1 for y in range(H) for x in range(W)]
ANIM_PAL = bytes([0, 0, 0, 230, 230, 230, 200, 40, 40, 40, 40, 200, 40, 160, 40, 250, 200, 0, 120, 0, 120, 0, 200, 200])


def patch(w, h, colour, hole=None):
    """A w x h patch of `colour`, with index 0 (transparent in these frames) in its middle."""
    return [hole if hole is not None and w // 4 <= x < w - w // 4 and h // 4 <= y < h - h // 4 else colour
            for y in range(h) for x in range(w)]


for disposal, name in [(1, 'anim_none'), (2, 'anim_background'), (3, 'anim_previous')]:
    frames = [
        frame(BG, W, H, delay=10),
        frame(patch(12, 10, 2, hole=0), 12, 10, x=3, y=2, transparent=0, disposal=disposal, delay=20),
        frame(patch(10, 8, 5), 10, 8, x=20, y=12, disposal=disposal, delay=30, interlaced=True),
        # A frame with its own palette
        frame(patch(9, 9, 1), 9, 9, x=14, y=5, palette=bytes([0, 0, 0, 255, 0, 255]), transparent=0, delay=0),
    ]
    write(name, gif(W, H, frames, ANIM_PAL, loops=0 if disposal != 3 else 3))
# The first frame doesn't cover the canvas, and disposes to the background: the canvas starts
# transparent, and the first frame's area becomes transparent again
write('anim_partial', gif(W, H, [
    frame(patch(16, 12, 3), 16, 12, x=2, y=3, disposal=2, delay=50),
    frame(patch(10, 10, 4), 10, 10, x=12, y=8, disposal=1, delay=50),
], ANIM_PAL))

# Pillow's and ImageMagick's own animated writers
pics = []
for i in range(4):
    im = Image.new('RGB', (W, H), (20 * i, 80, 160))
    for y in range(H):
        for x in range(W):
            if (x - 6 * i) ** 2 + (y - 11) ** 2 < 30:
                im.putpixel((x, y), (250, 220 - 40 * i, 10))
    pics.append(im)
pics[0].save('pillow_anim.gif', save_all=True, append_images=pics[1:], duration=[40, 80, 120, 160], loop=2, optimize=False)
subprocess.run(['magick', '-size', f'{W}x{H}', 'gradient:red-blue', '-delay', '15',
                '(', '-size', f'{W}x{H}', 'plasma:fractal', '-seed', '3', ')', '-loop', '0', '-layers', 'Optimize', 'magick_anim.gif'], check=True)


def split(data):
    """The canvas size, global palette and frames of a GIF, each frame's bytes still compressed."""
    w, h, flags = struct.unpack('<HHB', data[6:11])
    at, palette, gce, frames = 13, b'', b'', []
    if flags & 0x80:
        palette = data[at:at + 3 * (2 << (flags & 7))]
        at += len(palette)

    def skip_blocks(at):
        while data[at]:
            at += 1 + data[at]
        return at + 1

    while at < len(data) and data[at] != 0x3b:
        kind, at = data[at], at + 1
        if kind == 0x21:
            label, start = data[at], at + 1
            at = skip_blocks(start)
            if label == 0xf9:
                gce = data[start + 1:start + 5]
        else:
            x, y, fw, fh, f = struct.unpack('<HHHHB', data[at:at + 9])
            at += 9
            local = b''
            if f & 0x80:
                local = data[at:at + 3 * (2 << (f & 7))]
                at += len(local)
            start = at
            at = skip_blocks(at + 1)
            frames.append(dict(x=x, y=y, w=fw, h=fh, interlaced=f & 0x40, palette=local or palette, gce=gce, data=data[start:at]))
            gce = b''
    return w, h, frames


def frame_alone(f):
    """One frame as a GIF of its own, for Pillow to decode by itself."""
    bits = len(f['palette']) // 3
    n = 0
    while (2 << n) < bits:
        n += 1
    out = b'GIF89a' + struct.pack('<HHBBB', f['w'], f['h'], 0x80 | 0x70 | n, 0, 0) + f['palette']
    if f['gce'] and f['gce'][0] & 1:
        out += b'\x21\xf9\x04' + bytes([1, 0, 0, f['gce'][3]]) + b'\x00'
    return out + b'\x2c' + struct.pack('<HHHHB', 0, 0, f['w'], f['h'], f['interlaced']) + f['data'] + b'\x3b'


def composited(path):
    """Every frame of an animation drawn onto the canvas as browsers draw it. Pillow decodes each
    frame's own pixels; the drawing follows browsers rather than Pillow, whose canvas starts with
    the background colour and which can't clear an image without transparency to transparent.
    The canvas starts transparent; disposal 2 clears the frame's area to transparent, and 3 puts
    back what was there before the frame."""
    w, h, frames = split(open(path, 'rb').read())
    canvas = bytearray(w * h * 4)
    out, disposal, area, saved = [], 0, None, None
    for f in frames:
        if disposal == 2:
            x0, y0, fw, fh = area
            for y in range(y0, min(y0 + fh, h)):
                for x in range(x0, min(x0 + fw, w)):
                    canvas[(y * w + x) * 4:(y * w + x) * 4 + 4] = bytes(4)
        elif disposal == 3:
            canvas = bytearray(saved)
        gce = f['gce'] or bytes(4)
        disposal, area = (gce[0] >> 2) & 7, (f['x'], f['y'], f['w'], f['h'])
        saved = bytes(canvas)
        pixels = Image.open(io.BytesIO(frame_alone(f))).convert('RGBA').tobytes()
        for y in range(f['h']):
            for x in range(f['w']):
                cx, cy = f['x'] + x, f['y'] + y
                p = pixels[(y * f['w'] + x) * 4:(y * f['w'] + x) * 4 + 4]
                if cx < w and cy < h and p[3]:
                    canvas[(cy * w + cx) * 4:(cy * w + cx) * 4 + 4] = p
        out.append((bytes(canvas), struct.unpack('<H', gce[1:3])[0] * 10))
    return out


for name in sorted(f[:-4] for f in os.listdir('.') if f.endswith('.gif')):
    im = Image.open(name + '.gif')
    loops = im.info.get('loop', -1)
    if getattr(im, 'n_frames', 1) == 1:
        frames = [(im.convert('RGBA').tobytes(), im.info.get('duration', 0))]
    else:
        frames = composited(name + '.gif')
    open(name + '.rgba', 'wb').write(b''.join(f for f, _ in frames))
    info = [im.size[0], im.size[1], len(frames), loops] + [int(d) for _, d in frames]
    open(name + '.info', 'w').write(' '.join(map(str, info)) + '\n')
    print(name, *info)
