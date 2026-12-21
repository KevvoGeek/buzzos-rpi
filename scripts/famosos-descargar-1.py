# descarga cada programa de su sitio oficial y comprueba la suma publicada; apunta todo en manifest.tsv
import json,re,subprocess,sys,hashlib,os
from concurrent.futures import ThreadPoolExecutor
def c(u,t=40): return subprocess.run(["curl","-fsSL","-m",str(t),u],capture_output=True,text=True).stdout
G={ "vscodium":("VSCodium/vscodium",r"^VSCodium-linux-x64-[\d.]+\.tar\.gz$"),"telegram-desktop":("telegramdesktop/tdesktop",r"^td-setup-linux-x64-.*xz$"),"keepassxc":("keepassxreboot/keepassxc",r"^KeePassXC-[\d.]+-x86_64.AppImage$"),
"qbittorrent":("qbittorrent/qBittorrent",r"^qbittorrent-[\d.]+_x86_64.AppImage$"),"localsend":("localsend/localsend",r"^LocalSend-[\d.]+-linux-x86-64.tar.gz$"),"neovim":("neovim/neovim",r"^nvim-linux-x86_64.tar.gz$"),
"fastfetch":("fastfetch-cli/fastfetch",r"^fastfetch-linux-amd64.tar.gz$"),"ripgrep":("BurntSushi/ripgrep",r"x86_64.*musl.tar.gz$"),"fd":("sharkdp/fd",r"x86_64.*musl.tar.gz$"),"bat":("sharkdp/bat",r"x86_64.*musl.tar.gz$"),
"fzf":("junegunn/fzf",r"linux_amd64.tar.gz$"),"btop":("aristocratos/btop",r"x86_64.*musl"),"yt-dlp":("yt-dlp/yt-dlp",r"^yt-dlp$"),"gh":("cli/cli",r"linux_amd64.tar.gz$"),"lazygit":("jesseduffield/lazygit",r"(?i)linux_x86_64.tar.gz$"),
"eza":("eza-community/eza",r"^eza_x86_64.*musl.tar.gz$"),"zoxide":("ajeetdsouza/zoxide",r"x86_64.*musl.tar.gz$"),"helix":("helix-editor/helix",r"x86_64-linux.tar.xz$"),"rclone":("rclone/rclone",r"linux-amd64.zip$"),"zellij":("zellij-org/zellij",r"^zellij-x86_64.*musl.tar.gz$"),"fish":("fish-shell/fish-shell",r"linux-x86_64.tar.xz$")}
L=[]
for n,(r,x) in G.items():
    d=json.loads(c(f"https://api.github.com/repos/{r}/releases/latest") or "{}"); a=[a for a in d.get("assets",[]) if re.search(x,a["name"])]
    if not a: print("!! sin archivo",n,d.get("message")); continue
    a=a[0]; L.append((n,re.sub(r"^[^\d]*","",d["tag_name"]),a["browser_download_url"],(a.get("digest") or "").replace("sha256:","")))
def s(u,f): return next((l.split()[0] for l in c(u).splitlines() if f in l),"")
M="https://releases.mozilla.org/pub"
L+=[("firefox","162.0.1",f"{M}/firefox/releases/162.0.1/linux-x86_64/es-ES/firefox-162.0.1.tar.xz","04da15e31f60446e608f5ffe870c52f0a4e56c2f7ff43190648b0b1d9186b6d7"),
("thunderbird","162.0",f"{M}/thunderbird/releases/162.0/linux-x86_64/es-ES/thunderbird-162.0.tar.xz","3a151138a363101bf3ff2fac6772e2477afaaf57a78a2fd837bffff806a4809c")]
B="https://download.blender.org/release/Blender5.3/"; L.append(("blender","5.3.1",B+"blender-5.3.1-linux-x64.tar.xz",s(B+"blender-5.3.1.sha256","linux-x64")))
D="https://download.documentfoundation.org/libreoffice/stable/26.8.3/deb/x86_64/"
for n,f in(("libreoffice","LibreOffice_26.8.3_Linux_x86-64_deb.tar.gz"),("libreoffice-es","LibreOffice_26.8.3_Linux_x86-64_deb_langpack_es.tar.gz")): L.append((n,"26.8.3",D+f,(c(D+f+".sha256").split() or [""])[0]))
g="https://download.gimp.org/gimp/v3.2/linux/"; L.append(("gimp","3.2.8",g+"GIMP-3.2.8-x86_64.AppImage",s(g+"SHA256SUMS","GIMP-3.2.8-x86_64") or (c(g+"GIMP-3.2.8-x86_64.AppImage.sha256").split() or [""])[0]))
k="https://download.kde.org/stable/krita/6.0.5/krita-6.0.5-x86_64.AppImage"; L.append(("krita","6.0.5",k,(c(k+".sha256").split() or [""])[0]))
h=c("https://inkscape.org/release/inkscape-1.4.4/gnulinux/appimage/dl/"); m=re.search(r'href="([^"]*\.AppImage)"',h)
if m: u=m[1]; L.append(("inkscape","1.4.4",u if u.startswith("http") else "https://inkscape.org"+u,""))
else: print("!! inkscape sin enlace")
v="v26.15.1"; L.append(("nodejs",v[1:],f"https://nodejs.org/dist/{v}/node-{v}-linux-x64.tar.xz",s(f"https://nodejs.org/dist/{v}/SHASUMS256.txt","linux-x64.tar.xz")))
L.append(("go","1.27.5","https://go.dev/dl/go1.27.5.linux-amd64.tar.gz",next((f["sha256"] for r in json.loads(c("https://go.dev/dl/?mode=json") or "[]") for f in r["files"] if f["filename"]=="go1.27.5.linux-amd64.tar.gz"),"")))
def get(t):
    n,ver,u,h=t; f="dl/"+n+"__"+u.split("/")[-1]
    if not os.path.exists(f):
        r=subprocess.run(["curl","-fsSL","--retry","2","-m","900","-o",f+".p",u])
        if r.returncode: return f"!! {n}: curl {r.returncode} {u}"
        os.rename(f+".p",f)
    x=hashlib.file_digest(open(f,"rb"),"sha256").hexdigest()
    if h and x!=h.lower(): return f"!! {n}: la suma NO coincide"
    return "\t".join([n,ver,u,x,"oficial" if h else "SIN-SUMA",str(os.path.getsize(f)//10**6)+"MB"])
with ThreadPoolExecutor(5) as p: R=list(p.map(get,L))
open("manifest.tsv","w").write("\n".join(r for r in R if not r.startswith("!!"))+"\n"); print("\n".join(x if x.startswith("!!") else x.split("\t")[0]+" "+" ".join(x.split("\t")[i] for i in(1,4,5)) for x in R))
