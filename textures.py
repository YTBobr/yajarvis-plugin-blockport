"""Generate original 8-pixel materials for the optional Java Edition 1.12 client pack."""
from pathlib import Path
import struct, zlib, zipfile, json

def chunk(tag, b):
    return struct.pack('>I',len(b))+tag+b+struct.pack('>I',zlib.crc32(tag+b))

def texture(colors, pattern):
    palette=[bytes.fromhex(c) for c in colors.split()]
    rows=pattern.split()
    assert len(rows)==8 and all(len(r)==8 for r in rows)
    data=b''.join(b'\0'+b''.join(palette[int(n)] for n in r) for r in rows)
    return (b'\x89PNG\r\n\x1a\n'+chunk(b'IHDR',struct.pack('>IIBBBBB',8,8,8,2,0,0,0))
            +chunk(b'IDAT',zlib.compress(data))+chunk(b'IEND',b''))

grain='11112111 00111112 12111011 11111110 11221111 11110111 02111101 11111221'
slab='11112221 12211111 11111000 00011111 11222111 21111122 11111011 00111111'
brick='22202222 11102111 11101111 00000000 20222202 10111101 10111101 00000000'
wood='22222222 11110011 22111112 00000000 22222222 10111122 11122111 00000000'
tiles={
 'grass_top':('aaaaaa c4c4c4 dadada',grain),
 'grass_side':('664f43 896248 9f7756 5a934c 80b357','44444444 33344333 11331131 12111011 11011121 21112111 10111111 11121101'),
 'dirt':('664f43 896248 9f7756',grain),
 'sand':('d9bd8f e8d2a3 f7e3b6',grain),
 'gravel':('726f78 888388 9c999b',grain),
 'clay':('919eaa a6b3be bbc8d4',slab),
 'snow':('c3d6e4 e3edf1 ffffff',grain),
 'stone':('777d83 878d91 94999c',slab),
 'bedrock':('282b36 3d4149 484d56',slab),
 'cobblestone':('535967 787f89 9199a0',brick),
 'stonebrick':('555c68 828b96 9fa6ac',brick),
 'brick':('d7c3ab ad5f51 c87862',brick),
 'sandstone_normal':('bca678 d7c392 f4e0ae',brick),
 'obsidian':('151528 23203b 312c57',slab),
 'netherrack':('592f3a 743e46 884e50',slab),
 'end_stone':('c5c892 ddddac edecbf',grain),
 'log_oak':('503929 714e38 855e43','12011101 11012101 01011102 01101111 02101210 12102110 11001101 11011101'),
}
for species,colors in {
 'oak':'775034 b88953 d9ac6e','spruce':'49312b 745243 90664e',
 'birch':'a98962 d7bc86 f2d89e','acacia':'8c4937 c26c48 df8855',
 'dark_oak':'37262a 583a30 754a36','jungle':'775040 ae7660 c99170'
}.items():
    tiles['planks_'+species]=(colors,wood)
out=Path(__file__).with_name('CraftNet-8x.zip')
with zipfile.ZipFile(out,'w') as archive:
    def write(name,data):
        archive.writestr(zipfile.ZipInfo(name),data,compress_type=zipfile.ZIP_DEFLATED)
    write('pack.mcmeta',json.dumps({'pack':{'pack_format':3,'description':'CraftNet 8x | YTBobr | Java 1.12.2'}}))
    for name,pair in tiles.items():
        write('assets/minecraft/textures/blocks/'+name+'.png',texture(*pair))
print(len(tiles),'materials')
