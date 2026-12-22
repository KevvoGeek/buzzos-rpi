#!/usr/bin/env python3
# leer-ubifs.py COPIA.bin [NOMBRE…]: saca archivos del sistema (UBIFS) de una copia del flash completo del Redmi AC2100
# hecha en Breed. No monta nada: busca los nodos de UBIFS en la partición «ubi» (0xa00000) y se queda con el más nuevo de cada uno.
# Sin nombres, lista los archivos que encuentra. Ej.: leer-ubifs.py full.bin brouter.log arranque.txt
import struct, sys, subprocess
F, NOMBRES = sys.argv[1], sys.argv[2:]
INI, TAM, PEB = 0xa00000, 0x7580000, 0x20000
d = open(F, "rb").read()[INI:INI + TAM]
dents, inos, datos = {}, {}, {}   # nombre -> (sqnum, inum); inum -> (sqnum, tamaño); (inum, bloque) -> (sqnum, compr, datos)
for p in range(0, len(d), PEB):
    b = d[p:p + PEB]
    if b[:4] != b"UBI#": continue
    vid, off = struct.unpack(">II", b[16:24])
    if b[vid:vid + 4] != b"UBI!" or struct.unpack(">I", b[vid + 8:vid + 12])[0] != 0: continue   # solo el volumen «rootfs»
    leb = b[off:]; i = 0
    while i + 24 <= len(leb):
        if leb[i:i + 4] != b"\x31\x18\x10\x06": i += 8; continue
        sq, ln, t = struct.unpack("<QIB", leb[i + 8:i + 21])
        if ln < 24 or i + ln > len(leb): i += 8; continue
        n = leb[i:i + ln]
        if t in (0, 1, 2):
            inum, k2 = struct.unpack("<II", n[24:32])
            if t == 0:
                tam = struct.unpack("<Q", n[48:56])[0]
                if inum not in inos or inos[inum][0] < sq: inos[inum] = (sq, tam)
            elif t == 1:
                key = (inum, k2 & 0x1FFFFFFF); compr = struct.unpack("<H", n[44:46])[0]
                if key not in datos or datos[key][0] < sq: datos[key] = (sq, compr, n[48:])
            else:
                hijo = struct.unpack("<Q", n[40:48])[0]; nl = struct.unpack("<H", n[50:52])[0]; nom = n[56:56 + nl].decode(errors="replace")
                if nom not in dents or dents[nom][0] < sq: dents[nom] = (sq, hijo)
        i += (ln + 7) & ~7
def bloque(compr, x):
    if compr == 0: return x
    if compr == 3: return subprocess.run(["zstd", "-dc"], input=x, capture_output=True).stdout
    if compr == 2:
        import zlib; return zlib.decompress(x, -15)
    return b"[lzo: no se puede leer]"
if not NOMBRES:
    for nom, (sq, inum) in sorted(dents.items()): print(inum, nom)
    sys.exit()
for nom in NOMBRES:
    if nom not in dents: print(f"=== {nom}: no está"); continue
    inum = dents[nom][1]; tam = inos.get(inum, (0, 0))[1]
    bs = sorted(k[1] for k in datos if k[0] == inum)
    out = b"".join(bloque(datos[(inum, k)][1], datos[(inum, k)][2]).ljust(4096, b"\0") for k in range(max(bs) + 1) if (inum, k) in datos) if bs else b""
    print(f"=== {nom} ({tam} bytes)"); sys.stdout.write(out[:tam].decode(errors="replace")); print()
