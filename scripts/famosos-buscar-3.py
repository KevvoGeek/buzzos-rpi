# tercera tanda: busca la última versión oficial de cada programa (sin descargar nada grande) y lo apunta en buscar3.tsv
import re,subprocess,sys
from concurrent.futures import ThreadPoolExecutor
def c(u,t=40): return subprocess.run(["curl","-fsSL","-m",str(t),u],capture_output=True,text=True).stdout
def gh(n,r,x,pre=False):
    h=subprocess.run(["curl","-sI","-m","25",f"https://github.com/{r}/releases/latest"],capture_output=True,text=True).stdout
    m=re.search(r"(?i)^location:.*/tag/(\S+)",h,re.M)
    if not m: return (n,"","","!! sin release "+r)
    t=m[1]; h=c(f"https://github.com/{r}/releases/expanded_assets/{t}")
    for m in re.finditer(r'href="(/[^"]+/releases/download/[^"]+)"(.*?)(?=href="/[^"]+/releases/download/|$)',h,re.S):
        if re.search(x,m[1].split("/")[-1]):
            d=re.search(r"sha256:([0-9a-f]{64})",m[2]); v=re.search(r"\d[\w.+-]*",re.sub("%2B","+",t))
            return (n,v[0] if v else t,"https://github.com"+m[1],d[1] if d else "")
    return (n,t,"","!! sin archivo: "+" ".join(re.findall(r'/releases/download/[^"]+/([^"/]+)"',h))[:400])
G=[("shotcut","mltframework/shotcut",r"x86_64.*\.AppImage$"),("darktable","darktable-org/darktable",r"x86_64\.AppImage$"),
("rawtherapee","RawTherapee/RawTherapee",r"\.AppImage$"),("musescore","musescore/MuseScore",r"x86_64\.AppImage$"),
("lmms","LMMS/lmms",r"x86_64\.AppImage$"),("calibre","kovidgoyal/calibre",r"x86_64\.txz$"),("xournalpp","xournalpp/xournalpp",r"x86_64\.AppImage$"),
("luanti","luanti-org/luanti",r"(?i)linux.*\.(AppImage|tar\.\w+)$|\.AppImage$"),("supertuxkart","supertuxkart/stk-code",r"linux-x86_64\.tar\.\w+$"),
("dosbox-staging","dosbox-staging/dosbox-staging",r"linux.*x86_64.*\.tar\.\w+$"),("prismlauncher","PrismLauncher/PrismLauncher",r"Linux-x86_64\.AppImage$"),
("nextcloud","nextcloud-releases/desktop",r"x86_64\.AppImage$"),("borg","borgbackup/borg",r"^borg-linux-glibc2\d+$"),("clamav","Cisco-Talos/clamav",r"linux\.x86_64\.deb$"),
("imagemagick","ImageMagick/ImageMagick",r"gcc-x86_64\.AppImage$"),("kdenlive-gh","KDE/kdenlive",r"AppImage$"),("0ad-gh","0ad/0ad",r"AppImage$")]
with ThreadPoolExecutor(6) as p: L=list(p.map(lambda t:gh(*t),G))
for l in L: print("\t".join(l))
