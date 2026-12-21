# tercera tanda (2026-12-20): descarga desde el sitio oficial y comprueba la suma publicada; apunta todo en manifest3.tsv. Ejecutar desde famosos/
import hashlib,os,re,subprocess,sys
from concurrent.futures import ThreadPoolExecutor
sys.path.insert(0,os.path.dirname(os.path.abspath(__file__)))
def c(u,t=40): return subprocess.run(["curl","-fsSL","-m",str(t),u],capture_output=True,text=True).stdout
exec(open(os.path.join(os.path.dirname(os.path.abspath(__file__)),"famosos-buscar-3.py")).read().split("G=[")[0])   # c() y gh()
G=[("shotcut","mltframework/shotcut",r"x86_64.*\.AppImage$"),("darktable","darktable-org/darktable",r"x86_64\.AppImage$"),
("rawtherapee","RawTherapee/RawTherapee",r"x86_64_release\.AppImage$"),("musescore","musescore/MuseScore",r"x86_64\.AppImage$"),
("lmms","LMMS/lmms",r"x86_64\.AppImage$"),("calibre","kovidgoyal/calibre",r"x86_64\.txz$"),("xournalpp","xournalpp/xournalpp",r"x86_64\.AppImage$"),
("supertuxkart","supertuxkart/stk-code",r"linux-x86_64\.tar\.\w+$"),("dosbox-staging","dosbox-staging/dosbox-staging",r"linux.*x86_64.*\.tar\.\w+$"),
("prismlauncher","PrismLauncher/PrismLauncher",r"Linux-x86_64\.AppImage$"),("nextcloud","nextcloud-releases/desktop",r"x86_64\.AppImage$"),
("borg","borgbackup/borg",r"^borg-linux-glibc235-x86_64-gh\.tgz$"),("clamav","Cisco-Talos/clamav",r"linux\.x86_64\.deb$"),("imagemagick","ImageMagick/ImageMagick",r"x86_64\.AppImage$")]
with ThreadPoolExecutor(5) as p: L=[x for x in p.map(lambda t:gh(*t),G)]
def sumline(u,f): return next((l.split()[0] for l in c(u).splitlines() if l.strip().endswith(f)),"")
k="https://download.kde.org/stable/kdenlive/26.12/linux/kdenlive-26.12.0-x86_64.AppImage"; L.append(("kdenlive","26.12.0",k,c(k+".sha256").split()[0] if c(k+".sha256") else ""))
z="https://releases.wildfiregames.com/0ad-0.28.0-x86_64.AppImage"; L.append(("0ad","0.28.0",z,(c(z+".sha256sum") or c(z+".sha256")).split()[0] if (c(z+".sha256sum") or c(z+".sha256")) else ""))
L.append(("scribus","1.6.7","https://downloads.sourceforge.net/project/scribus/scribus/1.6.7/scribus-1.6.7-linux-x86_64.AppImage",""))
L.append(("zig","0.17.1","https://ziglang.org/download/0.17.1/zig-x86_64-linux-0.17.1.tar.xz","3581863e3cbcfd0fce0efc682ce7e9e93da96668a977791d356a26d2a7e9b17a"))
L.append(("dotnet","11.0.101","https://builds.dotnet.microsoft.com/dotnet/Sdk/11.0.101/dotnet-sdk-11.0.101-linux-x64.tar.gz","sha512:"+__import__("json").loads(c("https://builds.dotnet.microsoft.com/dotnet/release-metadata/11.0/releases.json"))["releases"][0]["sdk"]["files"][[x["name"] for x in __import__("json").loads(c("https://builds.dotnet.microsoft.com/dotnet/release-metadata/11.0/releases.json"))["releases"][0]["sdk"]["files"]].index("dotnet-sdk-linux-x64.tar.gz")]["hash"]))
L.append(("tor-browser","16.0.4","https://dist.torproject.org/torbrowser/16.0.4/tor-browser-linux-x86_64-16.0.4.tar.xz","8c2a2a21b697264e5e6fdd9d0646429db14672d2c0d0b4dae3b5c93dca121855"))
L.append(("element","1.12.38","https://packages.element.io/debian/pool/main/e/element-desktop/element-desktop_1.12.38_amd64.deb","c2e855f604044a69fba961700031051dd7052e7bad41ecb40d31c56c91ff1583"))
L.append(("ncdu","2.9.1","https://dev.yorhel.nl/download/ncdu-2.9.1-linux-x86_64.tar.gz",""))
L.append(("testdisk","7.2","https://www.cgsecurity.org/testdisk-7.2.linux26-x86_64.tar.bz2",""))
e="Image-ExifTool-13.69.tar.gz"; L.append(("exiftool","13.69","https://exiftool.org/"+e,next((l.split()[-1] for l in c("https://exiftool.org/checksums.txt").splitlines() if "SHA2-256("+e+")" in l.replace(" ","")),"")))
def get(t):
    n,ver,u,h=t
    if not u: return f"!! {n}: {h}"
    f="dl/"+n+"__"+u.split("/")[-1]
    if not os.path.exists(f):
        r=subprocess.run(["curl","-fsSL","--retry","2","-m","1800","-o",f+".p",u])
        if r.returncode: return f"!! {n}: curl {r.returncode} {u}"
        os.rename(f+".p",f)
    alg="sha512" if h.startswith("sha512:") else "sha256"; want=h.split(":")[-1]
    x=hashlib.file_digest(open(f,"rb"),alg).hexdigest()
    if want and x!=want: os.rename(f,f+".mal"); return f"!! {n}: la suma no coincide"
    open("manifest3.tsv","a").write(f"{n}\t{ver}\t{u}\t{x}\t{'oficial' if want else 'sin suma publicada'}\t{os.path.getsize(f)//2**20}MB\n")
    return f"{n} {ver} {'comprobada' if want else 'SIN SUMA PUBLICADA'}"
open("manifest3.tsv","w").close()
with ThreadPoolExecutor(4) as p: print(*p.map(get,L),sep="\n")
