"""Writes the pictures Fabric UI's image tests decode: Fabric JPEG's orientation6 fixture (EXIF orientation 6, to be
turned 90 degrees clockwise) and its two_exif fixture (two EXIF segments, orientation 6 and then 3, of which the first
counts), and Pillow's decode of each turned upright as browsers show it, as raw RGBA (`<name>_upright.rgba`, width x
height x 4 bytes, row by row). Run it from this folder: python3 make.py

Needs Pillow. Copied here, rather than read from FabricJpeg, so the tests pass from this crate's own package."""
import shutil
from PIL import Image, ImageOps

for name, size in (('orientation6', (23, 37)), ('two_exif', (9, 13))):
    shutil.copyfile(f'../../FabricJpeg/tests/fixtures/{name}.jpg', f'{name}.jpg')
    upright = ImageOps.exif_transpose(Image.open(f'{name}.jpg'))
    assert upright.size == size, name
    open(f'{name}_upright.rgba', 'wb').write(upright.convert('RGBA').tobytes())
