"""Writes the WebP fixtures Fabric WebP's tests decode, and what Pillow (libwebp) decodes each to.

Run it from this folder: python3 make.py. It needs Pillow (with WebP), and libwebp itself
(libwebp.so, called through ctypes) for the encoder options Pillow doesn't offer: the simple loop
filter, sharpness, token partitions, segments.

For each NAME.webp it writes NAME.rgba, every frame's RGBA one after the other, and NAME.info:
width, height, frame count, loop count, then each frame's delay in milliseconds."""
import ctypes, ctypes.util, io, math, random, struct
from PIL import Image


def picture(w, h, seed, alpha=False):
    """Gradients, hard edges, a disc and a band of noise, so every prediction mode and token size
    turns up; with alpha, a soft edge, a see-through corner and opaque parts."""
    rnd = random.Random(seed)
    im = Image.new('RGBA', (w, h))
    px = im.load()
    for y in range(h):
        for x in range(w):
            r, g, b = x * 255 // max(w - 1, 1), y * 255 // max(h - 1, 1), (x * 3 + y * 5 + seed * 40) % 256
            if (x + 2 * y) // 7 % 3 == 0:
                r, g, b = 255 - r, b, g
            if (x - w * 0.6) ** 2 + (y - h * 0.4) ** 2 < (min(w, h) * 0.3) ** 2:
                r, g, b = 250, 40 + seed * 30 % 200, 20
            if h * 0.7 < y < h * 0.85:
                n = rnd.randint(-60, 60)
                r, g, b = [max(0, min(255, c + n)) for c in (r, g, b)]
            a = 255
            if alpha:
                d = math.hypot(x - w / 2, y - h / 2) / (min(w, h) / 2)
                a = max(0, min(255, int(300 - d * 200)))
                if x < w // 4 and y < h // 4:
                    a = 0
            px[x, y] = (r, g, b, a)
    return im


def flat(w, h):
    """Mostly one colour, with a few small shapes, so most macroblocks have nothing to code."""
    im = Image.new('RGBA', (w, h), (90, 140, 200, 255))
    px = im.load()
    for y in range(h):
        for x in range(w):
            if (x // 20 + y // 20) % 5 == 0 and x % 20 < 6 and y % 20 < 6:
                px[x, y] = (250, 200, 40, 255)
    return im


def few_colours(w, h, n):
    colours = [(255, 0, 0, 255), (0, 128, 255, 255), (20, 200, 40, 128), (0, 0, 0, 0), (250, 250, 0, 255), (90, 30, 160, 255),
               (10, 10, 10, 255), (200, 200, 200, 255), (128, 64, 0, 255), (0, 255, 255, 200), (255, 0, 255, 255), (60, 120, 90, 255)][:n]
    im = Image.new('RGBA', (w, h))
    for y in range(h):
        for x in range(w):
            im.putpixel((x, y), colours[((x // 3) + (y // 2) * 2 + x * y // 7) % n])
    return im


def chunks(data):
    """The chunks of a RIFF WebP file, inside VP8X if there is one."""
    out, at = [], 12
    while at + 8 <= len(data):
        kind, size = data[at:at + 4], struct.unpack('<I', data[at + 4:at + 8])[0]
        out.append((kind, data[at + 8:at + 8 + size]))
        at += 8 + size + (size & 1)
    return out


def chunk(kind, body):
    return kind + struct.pack('<I', len(body)) + body + (b'\0' if len(body) % 2 else b'')


def u24(v):
    return struct.pack('<I', v)[:3]


def riff(body):
    return b'RIFF' + struct.pack('<I', len(body) + 4) + b'WEBP' + body


def encoded(im, _raw=False, **options):
    """The image chunks (ALPH and VP8, or VP8L) Pillow encodes `im` to, or the whole file."""
    buf = io.BytesIO()
    im.save(buf, 'WEBP', **options)
    if _raw:
        return buf.getvalue()
    return b''.join(chunk(k, b) for k, b in chunks(buf.getvalue()) if k in (b'ALPH', b'VP8 ', b'VP8L'))


def animation(name, w, h, frames, loops):
    """An animation made by hand, so each frame's place, blending and disposal is chosen: frames
    are (image, x, y, delay, blend, dispose, Pillow options)."""
    body = chunk(b'VP8X', bytes([0x12, 0, 0, 0]) + u24(w - 1) + u24(h - 1))
    body += chunk(b'ANIM', bytes([255, 255, 255, 255]) + struct.pack('<H', loops))
    for im, x, y, delay, blend, dispose, options in frames:
        flags = (0 if blend else 2) | (1 if dispose else 0)
        header = u24(x // 2) + u24(y // 2) + u24(im.width - 1) + u24(im.height - 1) + u24(delay) + bytes([flags])
        body += chunk(b'ANMF', header + encoded(im, **options))
    open(name + '.webp', 'wb').write(riff(body))


class Config(ctypes.Structure):
    """libwebp's WebPConfig (encode.h, encoder ABI 0x0210)."""
    _fields_ = [(n, ctypes.c_float if n in ('quality', 'target_PSNR') else ctypes.c_int) for n in (
        'lossless quality method image_hint target_size target_PSNR segments sns_strength filter_strength filter_sharpness '
        'filter_type autofilter alpha_compression alpha_filtering alpha_quality pass_ show_compressed preprocessing partitions '
        'partition_limit emulate_jpeg_size thread_level low_memory near_lossless exact use_delta_palette use_sharp_yuv qmin qmax').split()]


class Picture(ctypes.Structure):
    """libwebp's WebPPicture."""
    _fields_ = [('use_argb', ctypes.c_int), ('colorspace', ctypes.c_int), ('width', ctypes.c_int), ('height', ctypes.c_int),
                ('y', ctypes.c_void_p), ('u', ctypes.c_void_p), ('v', ctypes.c_void_p), ('y_stride', ctypes.c_int), ('uv_stride', ctypes.c_int),
                ('a', ctypes.c_void_p), ('a_stride', ctypes.c_int), ('pad1', ctypes.c_uint32 * 2), ('argb', ctypes.c_void_p), ('argb_stride', ctypes.c_int),
                ('pad2', ctypes.c_uint32 * 3), ('writer', ctypes.c_void_p), ('custom_ptr', ctypes.c_void_p), ('extra_info_type', ctypes.c_int),
                ('extra_info', ctypes.c_void_p), ('stats', ctypes.c_void_p), ('error_code', ctypes.c_int), ('progress_hook', ctypes.c_void_p),
                ('user_data', ctypes.c_void_p), ('pad3', ctypes.c_uint32 * 3), ('pad4', ctypes.c_void_p), ('pad5', ctypes.c_void_p),
                ('pad6', ctypes.c_uint32 * 8), ('memory_', ctypes.c_void_p), ('memory_argb_', ctypes.c_void_p), ('pad7', ctypes.c_void_p * 2)]


class MemoryWriter(ctypes.Structure):
    _fields_ = [('mem', ctypes.POINTER(ctypes.c_uint8)), ('size', ctypes.c_size_t), ('max_size', ctypes.c_size_t), ('pad', ctypes.c_uint32)]


def libwebp(name, im, **options):
    """Encodes `im` (RGB) with libwebp directly, setting any WebPConfig field."""
    lib = ctypes.CDLL(ctypes.util.find_library('webp') or 'libwebp.so')
    config, pic, writer = Config(), Picture(), MemoryWriter()
    assert lib.WebPConfigInitInternal(ctypes.byref(config), 0, ctypes.c_float(75), 0x0210)
    for k, v in options.items():
        setattr(config, k, v)
    assert lib.WebPValidateConfig(ctypes.byref(config))
    assert lib.WebPPictureInitInternal(ctypes.byref(pic), 0x0210)
    pic.width, pic.height = im.width, im.height
    rgb = im.convert('RGB').tobytes()
    assert lib.WebPPictureImportRGB(ctypes.byref(pic), rgb, im.width * 3)
    lib.WebPMemoryWriterInit(ctypes.byref(writer))
    pic.writer = ctypes.cast(lib.WebPMemoryWrite, ctypes.c_void_p).value
    pic.custom_ptr = ctypes.addressof(writer)
    assert lib.WebPEncode(ctypes.byref(config), ctypes.byref(pic)), pic.error_code
    open(name + '.webp', 'wb').write(ctypes.string_at(writer.mem, writer.size))
    lib.WebPPictureFree(ctypes.byref(pic))
    lib.WebPMemoryWriterClear(ctypes.byref(writer))


def hand_alpha(name, im, filter):
    """Lossy with an ALPH chunk made here: raw, unfiltered (0) or with `filter` (1 horizontal,
    2 vertical, 3 gradient) applied, which Pillow can't be asked for."""
    w, h = im.size
    a = list(im.getchannel('A').tobytes())
    out = []
    for y in range(h):
        for x in range(w):
            i = y * w + x
            if filter == 0 or x == 0 and y == 0:
                # Unfiltered values are stored as they are
                pred = 0
            elif y == 0:
                pred = a[i - 1]
            elif x == 0:
                pred = a[i - w]
            elif filter == 1:
                pred = a[i - 1]
            elif filter == 2:
                pred = a[i - w]
            else:
                pred = max(0, min(255, a[i - 1] + a[i - w] - a[i - w - 1]))
            out.append((a[i] - pred) & 255)
    vp8 = [b for k, b in chunks(encoded(im.convert('RGB'), quality=60, _raw=True)) if k == b'VP8 '][0]
    body = chunk(b'VP8X', bytes([0x10, 0, 0, 0]) + u24(w - 1) + u24(h - 1)) + chunk(b'ALPH', bytes([filter << 2]) + bytes(out)) + chunk(b'VP8 ', vp8)
    open(name + '.webp', 'wb').write(riff(body))


def expect(name):
    """Writes what Pillow decodes NAME.webp to."""
    im = Image.open(name + '.webp')
    frames, delays = [], []
    for i in range(getattr(im, 'n_frames', 1)):
        im.seek(i)
        frames.append(im.convert('RGBA').tobytes())
        delays.append(im.info.get('duration', 0) if getattr(im, 'n_frames', 1) > 1 else 0)
    open(name + '.rgba', 'wb').write(b''.join(frames))
    info = [im.width, im.height, len(frames), im.info.get('loop', 0)] + delays
    open(name + '.info', 'w').write(' '.join(str(v) for v in info) + '\n')


still = {
    # Lossy at a low, middling, high and top quality, so segments and filter strengths vary
    'lossy_q5': lambda: picture(37, 23, 1).convert('RGB').save('lossy_q5.webp', quality=5),
    'lossy_q50': lambda: picture(37, 23, 2).convert('RGB').save('lossy_q50.webp', quality=50, method=6),
    'lossy_q95': lambda: picture(37, 23, 3).convert('RGB').save('lossy_q95.webp', quality=95),
    'lossy_q100': lambda: picture(37, 23, 4).convert('RGB').save('lossy_q100.webp', quality=100, method=0),
    'lossy_big': lambda: picture(96, 64, 5).convert('RGB').save('lossy_big.webp', quality=70),
    # libwebp itself sets what Pillow can't: the simple loop filter, sharpness, eight and four
    # token partitions (which it only writes with method 0), one segment. Flat pictures at method 0
    # skip macroblocks, and a grey one keeps segments without a segment map
    'lossy_simple': lambda: libwebp('lossy_simple', picture(45, 33, 6), filter_type=0, filter_strength=60, quality=30),
    'lossy_parts': lambda: libwebp('lossy_parts', picture(48, 136, 7), partitions=3, filter_sharpness=6, quality=60, method=0),
    'lossy_noseg': lambda: libwebp('lossy_noseg', picture(40, 40, 8), segments=1, sns_strength=0, filter_strength=0, quality=80),
    'lossy_flat': lambda: libwebp('lossy_flat', flat(112, 64), quality=30, method=0, partitions=2),
    'lossy_grey': lambda: libwebp('lossy_grey', Image.new('RGB', (64, 48), (128, 128, 128)), quality=30, method=0),
    # Lossy with alpha: compressed (Pillow's default) and filtered, raw, and raw with each filter
    'alpha': lambda: picture(37, 23, 9, True).save('alpha.webp', quality=60),
    'alpha_filtered': lambda: picture(37, 23, 11, True).save('alpha_filtered.webp', quality=60, method=6),
    'alpha_lossy': lambda: picture(37, 23, 12, True).save('alpha_lossy.webp', quality=60, alpha_quality=40),
    'alpha_raw': lambda: hand_alpha('alpha_raw', picture(37, 23, 10, True), 0),
    'alpha_horizontal': lambda: hand_alpha('alpha_horizontal', picture(37, 23, 16, True), 1),
    'alpha_vertical': lambda: hand_alpha('alpha_vertical', picture(37, 23, 17, True), 2),
    'alpha_gradient': lambda: hand_alpha('alpha_gradient', picture(37, 23, 18, True), 3),
    # Metadata chunks, which are skipped
    'lossy_exif': lambda: picture(21, 17, 19).convert('RGB').save('lossy_exif.webp', quality=80, exif=b'Exif\0\0MM\0*\0\0\0\x08\0\0', xmp=b'<x:xmpmeta/>'),
    # Lossless: a picture, few colours (packed 1, 2 and 4 bits a pixel), and a bigger one
    'lossless': lambda: picture(37, 23, 13, True).save('lossless.webp', lossless=True, exact=True),
    'lossless_2': lambda: few_colours(29, 7, 2).save('lossless_2.webp', lossless=True, exact=True),
    'lossless_4': lambda: few_colours(29, 7, 4).save('lossless_4.webp', lossless=True, exact=True),
    'lossless_12': lambda: few_colours(29, 7, 12).save('lossless_12.webp', lossless=True, exact=True),
    'lossless_big': lambda: picture(128, 96, 14, True).save('lossless_big.webp', lossless=True, quality=100, method=6, exact=True),
    'lossless_fast': lambda: picture(128, 96, 15).convert('RGB').save('lossless_fast.webp', lossless=True, quality=0, method=0),
}

if __name__ == '__main__':
    for name, make in still.items():
        make()
        expect(name)
    # Animations: lossy, lossless, and mixed, with every blending and disposal
    a, b, c = picture(20, 14, 20, True), picture(10, 8, 21, True), picture(12, 6, 22)
    animation('anim_lossless', 24, 18, [
        (a, 0, 0, 100, True, False, {'lossless': True, 'exact': True}),
        (b, 4, 6, 50, True, True, {'lossless': True, 'exact': True}),
        (b, 10, 2, 70, True, False, {'lossless': True, 'exact': True}),
        (c, 2, 10, 80, False, True, {'lossless': True}),
        (b, 0, 8, 90, True, False, {'lossless': True, 'exact': True}),
    ], 0)
    animation('anim_lossy', 24, 18, [
        (picture(24, 18, 23), 0, 0, 40, False, False, {'quality': 70}),
        (b, 4, 6, 60, True, False, {'quality': 50}),
        (b, 12, 8, 60, True, True, {'quality': 50}),
        (c, 2, 2, 60, False, False, {'quality': 80}),
        (a, 2, 2, 60, True, False, {'quality': 90}),
        (picture(24, 18, 24), 0, 0, 60, True, False, {'quality': 60}),
    ], 3)
    animation('anim_mixed', 24, 18, [
        (b, 2, 2, 30, True, True, {'quality': 75}),
        (c, 6, 4, 30, True, True, {'lossless': True}),
        (a, 4, 4, 30, True, False, {'lossless': True, 'exact': True}),
    ], 1)
    expect('anim_lossless')
    expect('anim_lossy')
    expect('anim_mixed')
    # An animation as Pillow's encoder makes it, choosing its own sub-rectangles and disposal
    frames = [picture(30, 20, 30 + i, True) for i in range(4)]
    for i, f in enumerate(frames[1:]):
        f.paste(frames[0].crop((0, 0, 30, 10)), (0, 0))
    frames[0].save('anim_pillow.webp', save_all=True, append_images=frames[1:], duration=[100, 200, 150, 250], loop=2, lossless=False, quality=80)
    expect('anim_pillow')
    # Kept as it is, not made again: lossless.webp with a byte of its data changed, so that its coded pixels run a
    # few bits past the VP8L chunk into its pad byte, where libwebp's demuxer (and so Pillow and browsers) still
    # decodes it
    expect('lossless_pad')
