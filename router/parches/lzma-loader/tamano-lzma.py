# tamano-lzma.py ARCHIVO.lzma TAMAÑO: escribe el tamaño descomprimido en la cabecera .lzma (xz pone «desconocido»
# y el cargador lzma de OpenWrt lo necesita: si no, descomprime sin parar y se cuelga)
import sys, struct
p, n = sys.argv[1], int(sys.argv[2]); b = bytearray(open(p, "rb").read())
assert b[5:13] in (b"\xff" * 8, struct.pack("<Q", n)), "cabecera lzma inesperada"
b[5:13] = struct.pack("<Q", n); open(p, "wb").write(b)
