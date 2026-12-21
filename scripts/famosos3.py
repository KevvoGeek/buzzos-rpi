#!/usr/bin/env python3
"""Tercera tanda de programas a partir de sus binarios oficiales (manifest3.tsv, descargados por famosos-descargar-3.py).
Usa las mismas piezas que famosos.py. uso: famosos3.py preparar [nombre…] | empaquetar DIR [nombre…]"""
import glob, os, shutil, subprocess, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import famosos as f
from famosos import a, appimage, desk, ext, icon, lic, one, put, tree, txt, wrap

f.B.clear()
Q, G, S = "QT_QPA_PLATFORM=wayland", "GDK_BACKEND=wayland", "SDL_VIDEODRIVER=wayland"

def tarx(n):
    """.txz y .tgz, que ext() de famosos.py no reconoce"""
    d = f"{f.F}/x/{n}"
    if os.path.exists(d + "/.ok") and len(os.listdir(d)) > 2: return d
    shutil.rmtree(d, ignore_errors=True); os.makedirs(d)
    subprocess.run(["tar", "-xf", f.src(n), "-C", d, "--no-same-owner"], check=True); open(d + "/.ok", "w"); return d

# --- multimedia y creación
# kdenlive: quitado (pesado, >100 MB) el 2026-12-20
# darktable: quitado (pesado, >100 MB) el 2026-12-20
a("rawtherapee", "Revelado de fotos RAW (RawTherapee)", lambda o: appimage("rawtherapee", "RawTherapee", "Revela fotos RAW", "Graphics;Photography;", o, G), ["libgpg-error", "libthai"])
# musescore: quitado (pesado, >100 MB) el 2026-12-20
a("xournalpp", "Notas a mano y firmar PDF (Xournal++)", lambda o: appimage("xournalpp", "Xournal++", "Notas a mano y PDF", "Office;Graphics;", o, G, mime="application/x-xopp;application/pdf;"), ["libgpg-error", "jack2"])

def calibre(o):
    d = tarx("calibre"); tree(d, o + "/opt/calibre"); [shutil.rmtree(o + "/opt/calibre/plugins/" + x, ignore_errors=True) for x in ("egldeviceintegrations", "texttospeech")]
    for x in ("calibre", "ebook-convert", "ebook-viewer", "ebook-edit", "ebook-meta", "calibredb"):
        wrap(o, x, f'export {Q}\nexec /opt/calibre/{x} "$@"')
    icon(o, "calibre", o + "/opt/calibre/resources/images/lt.png")
    desk(o, "calibre", "Calibre", "Biblioteca de libros electrónicos", "calibre %F", "calibre", "Office;Viewer;", "application/epub+zip;application/x-mobipocket-ebook;")
    lic(d, o, "calibre")
# calibre: quitado (pesado, >100 MB) el 2026-12-20

def magick(o):
    d = ext("imagemagick"); tree(d, o + "/opt/imagemagick"); wrap(o, "magick", 'export APPDIR=/opt/imagemagick\nexec /opt/imagemagick/AppRun "$@"')
    for x in ("convert", "identify", "mogrify", "composite", "montage", "compare"): wrap(o, x, f'exec /usr/bin/magick {x} "$@"')
    lic(d, o, "imagemagick")
a("imagemagick", "Convierte y edita imágenes desde la terminal (magick)", magick)

def exiftool(o):
    d = one(tarx("exiftool")); put(o + "/usr/lib/exiftool/exiftool", d + "/exiftool"); tree(d + "/lib", o + "/usr/lib/exiftool/lib")
    wrap(o, "exiftool", 'exec /usr/lib/exiftool/exiftool "$@"'); txt(o + "/usr/share/licenses/exiftool/LICENSE", "ExifTool es software libre: se distribuye con los mismos términos que Perl (Artistic License o GPL).\n")
a("exiftool", "Lee y cambia los metadatos de fotos y documentos", exiftool)

# --- juegos: quitados el 2026-12-20 a petición del usuario (0 A.D., SuperTuxKart, DOSBox Staging, Prism Launcher)

# --- internet
def tor(o):
    d = one(ext("tor-browser")); tree(d, o + "/opt/tor-browser")
    # Tor Browser guarda su perfil dentro de su carpeta: cada usuario usa su propia copia, que se renueva al actualizar
    wrap(o, "tor-browser", '''set -e
D="${XDG_DATA_HOME:-$HOME/.local/share}/tor-browser"; V=$(cat /opt/tor-browser/Browser/tbb_version.json)
if [ ! -d "$D" ] || [ "$(cat "$D/.version" 2>/dev/null)" != "$V" ]; then mkdir -p "$D"; cp -a --no-preserve=ownership /opt/tor-browser/. "$D/"; printf %s "$V" > "$D/.version"; fi
export MOZ_ENABLE_WAYLAND=1
exec "$D/Browser/start-tor-browser" "$@"''')
    icon(o, "tor-browser", d + "/Browser/browser/chrome/icons/default/default128.png")
    desk(o, "tor-browser", "Tor Browser", "Navega de forma anónima por la red Tor", "tor-browser %u", "tor-browser", "Network;WebBrowser;Security;"); lic(d, o, "tor-browser")
# tor-browser: quitado (pesado, >100 MB) el 2026-12-20
# element: quitado (pesado, >100 MB) el 2026-12-20

# --- desarrollo
def zig(o):
    d = one(ext("zig")); tree(d, o + "/usr/lib/zig"); shutil.rmtree(o + "/usr/lib/zig/doc", ignore_errors=True)
    os.makedirs(o + "/usr/bin"); os.symlink("../lib/zig/zig", o + "/usr/bin/zig"); lic(d, o, "zig")
a("zig", "Lenguaje Zig, que también compila C y C++", zig)

def dotnet(o):
    d = ext("dotnet"); tree(d, o + "/usr/lib/dotnet"); os.makedirs(o + "/usr/bin"); os.symlink("../lib/dotnet/dotnet", o + "/usr/bin/dotnet")
    # sin ICU en el sistema: modo invariante (fechas y textos sin reglas de cada idioma). Telemetría de la CLI apagada
    txt(o + "/etc/profile.d/dotnet.sh", "export DOTNET_ROOT=/usr/lib/dotnet DOTNET_CLI_TELEMETRY_OPTOUT=1 DOTNET_SYSTEM_GLOBALIZATION_INVARIANT=1 DOTNET_NOLOGO=1\n")
    for x in glob.glob(o + "/usr/lib/dotnet/shared/*/*/libcoreclrtraceptprovider.so"): os.remove(x)   # trazas LTTng, que no hay
    lic(d, o, "dotnet")
# dotnet: quitado (pesado, >100 MB) el 2026-12-20

# --- sistema y discos
def borg(o):
    d = tarx("borg"); b = next(x for x in glob.glob(d + "/**/borg.exe", recursive=True))
    tree(os.path.dirname(b), o + "/usr/lib/borg"); wrap(o, "borg", 'exec /usr/lib/borg/borg.exe "$@"'); os.symlink("borg", o + "/usr/bin/borgfs")
    txt(o + "/usr/share/licenses/borg/LICENSE", "BorgBackup: licencia BSD de 3 cláusulas. https://github.com/borgbackup/borg/blob/master/LICENSE\n")
a("borg", "Copias de seguridad con deduplicación y cifrado (BorgBackup)", borg)

def clamav(o):
    d = ext("clamav") + "/usr/local"
    for x in ("bin", "sbin", "lib", "share", "include"):
        if os.path.isdir(d + "/" + x): tree(d + "/" + x, o + "/usr/" + x)
    for x in glob.glob(o + "/usr/lib/*.a"): os.remove(x)
    os.makedirs(o + "/etc/clamav")
    for x in ("clamd", "freshclam"):
        s = open(f"{d}/etc/{x}.conf.sample").read().replace("\nExample", "\n#Example")
        s = s.replace("#DatabaseDirectory /var/lib/clamav", "DatabaseDirectory /var/lib/clamav").replace("#DatabaseOwner clamav", "DatabaseOwner clamav")
        txt(f"{o}/etc/clamav/{x}.conf", s)
    tree(d + "/etc/certs", o + "/etc/clamav/certs"); lic(ext("clamav"), o, "clamav")
    if not glob.glob(o + "/usr/share/licenses/clamav/*"): txt(o + "/usr/share/licenses/clamav/LICENSE", "ClamAV: GPL-2.0. https://github.com/Cisco-Talos/clamav/blob/main/COPYING.txt\n")
a("clamav", "Antivirus ClamAV (clamscan; «sudo freshclam» descarga las firmas)", clamav)

def ncdu(o): put(o + "/usr/bin/ncdu", ext("ncdu") + "/ncdu"); txt(o + "/usr/share/licenses/ncdu/LICENSE", "ncdu: licencia MIT. https://dev.yorhel.nl/ncdu\n")
a("ncdu", "Qué ocupa espacio en el disco, en la terminal", ncdu)

def testdisk(o):
    d = one(tarx("testdisk"))
    for x in ("testdisk", "photorec", "fidentify"): put(f"{o}/usr/bin/{x}", f"{d}/{x}_static")
    for m in glob.glob(d + "/*.8"): put(f"{o}/usr/share/man/man8/{os.path.basename(m)}", m, 0o644)
    lic(d, o, "testdisk")
a("testdisk", "Recupera particiones (testdisk) y archivos borrados (photorec)", testdisk)

if __name__ == "__main__":
    k = sys.argv[1]; sel = sys.argv[2 if k == "preparar" else 3:] or list(f.B); f.owners()
    from concurrent.futures import ThreadPoolExecutor
    with ThreadPoolExecutor(4) as p:
        if k == "preparar":
            for n, d, m in p.map(f.prep, sel): print(n, "OK" if d is not None and not m else ("FALLO" if d is None else "FALTAN"), m if m else "")
        else: print(*p.map(f.pack, sel), sep="\n")
