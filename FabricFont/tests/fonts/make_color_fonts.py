"""Writes the two colour test fonts with fontTools: python3 make_color_fonts.py

- ColrTest.ttf: U+2605 as two COLR v0 layers, a red square under a smaller blue one.
- SbixTest.ttf: U+2605 as an sbix PNG at 32 pixels to the em: a green 16 x 16 square.
"""
import struct, zlib
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import newTable
from fontTools.ttLib.tables.C_O_L_R_ import LayerRecord
from fontTools.ttLib.tables.C_P_A_L_ import Color

def square(x0, y0, x1, y1):
    pen = TTGlyphPen(None)
    pen.moveTo((x0, y0)); pen.lineTo((x0, y1)); pen.lineTo((x1, y1)); pen.lineTo((x1, y0)); pen.closePath()
    return pen.glyph()

def empty():
    return TTGlyphPen(None).glyph()

def base(name, glyphs, order):
    fb = FontBuilder(1000, isTTF=True)
    fb.setupGlyphOrder(order)
    fb.setupCharacterMap({0x2605: 'star'})
    fb.setupGlyf(glyphs)
    fb.setupHorizontalMetrics({g: (1000, 0) for g in order})
    fb.setupHorizontalHeader(ascent=800, descent=-200)
    fb.setupNameTable({'familyName': name, 'styleName': 'Regular'})
    fb.setupOS2(sTypoAscender=800, usWinAscent=800, usWinDescent=200)
    fb.setupPost()
    return fb

# COLR v0
order = ['.notdef', 'star', 'layer1', 'layer2']
fb = base('Colr Test', {'.notdef': empty(), 'star': square(0, 0, 1000, 1000), 'layer1': square(0, 0, 1000, 1000), 'layer2': square(250, 250, 750, 750)}, order)
fb.setupCOLR({'star': [('layer1', 0), ('layer2', 1)]})
fb.setupCPAL([[(1.0, 0.0, 0.0, 1.0), (0.0, 0.0, 1.0, 1.0)]])
fb.save('ColrTest.ttf')

# sbix
def png(w, h, rgba):
    raw = b''.join(b'\x00' + bytes(rgba) * w for _ in range(h))
    chunk = lambda k, b: struct.pack('>I', len(b)) + k + b + struct.pack('>I', zlib.crc32(k + b) & 0xffffffff)
    return b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', w, h, 8, 6, 0, 0, 0)) + chunk(b'IDAT', zlib.compress(raw)) + chunk(b'IEND', b'')

order = ['.notdef', 'star']
fb = base('Sbix Test', {'.notdef': empty(), 'star': empty()}, order)
font = fb.font
from fontTools.ttLib.tables._s_b_i_x import table__s_b_i_x
from fontTools.ttLib.tables.sbixStrike import Strike
from fontTools.ttLib.tables.sbixGlyph import Glyph
sbix = table__s_b_i_x()
sbix.version = 1; sbix.flags = 1; sbix.strikes = {}
strike = Strike(ppem=32, resolution=72)
strike.glyphs['.notdef'] = Glyph(glyphName='.notdef')
strike.glyphs['star'] = Glyph(glyphName='star', graphicType='png ', originOffsetX=4, originOffsetY=2, imageData=png(16, 16, (0, 200, 0, 255)))
sbix.strikes[32] = strike
font['sbix'] = sbix
font.save('SbixTest.ttf')
print('ok')
