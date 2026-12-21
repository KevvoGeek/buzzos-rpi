# descarga cada programa de su sitio oficial y comprueba la suma publicada; apunta todo en manifest2.tsv
import json,re,subprocess,sys,hashlib,os
from concurrent.futures import ThreadPoolExecutor
def c(u,t=40): return subprocess.run(["curl","-fsSL","-m",str(t),u],capture_output=True,text=True).stdout
def s(u,f): return next((l.split()[0] for l in c(u).splitlines() if f in l),"")
def gh(n,r,x):
    h=subprocess.run(["curl","-sI","-m","25",f"https://github.com/{r}/releases/latest"],capture_output=True,text=True).stdout
    t=re.search(r"(?i)^location:.*/tag/(\S+)",h,re.M)[1]; h=c(f"https://github.com/{r}/releases/expanded_assets/{t}")
    for m in re.finditer(r'href="(/[^"]+/releases/download/[^"]+)"(.*?)(?=href="/[^"]+/releases/download/|$)',h,re.S):
        if re.search(x,m[1].split("/")[-1]):
            d=re.search(r"sha256:([0-9a-f]{64})",m[2]); v=re.search(r"\d[\w.+-]*",re.sub("%2B","+",t))[0]; return (n,v,"https://github.com"+m[1],d[1] if d else "")
    print("!! sin archivo",n,t)
G=[("openjdk","adoptium/temurin25-binaries",r"^OpenJDK25U-jdk_x64_linux_hotspot.*tar.gz$"),("deno","denoland/deno",r"^deno-x86_64-unknown-linux-gnu.zip$"),("bun","oven-sh/bun",r"^bun-linux-x64-baseline.zip$"),("uv","astral-sh/uv",r"^uv-x86_64.*musl.tar.gz$"),("ruff","astral-sh/ruff",r"^ruff-x86_64.*musl.tar.gz$"),
("opentofu","opentofu/opentofu",r"linux_amd64.tar.gz$"),("git-lfs","git-lfs/git-lfs",r"linux-amd64.*tar.gz$"),("git-delta","dandavison/delta",r"^delta.*x86_64.*musl.tar.gz$"),("hugo","gohugoio/hugo",r"^hugo_[\d.]+_linux-amd64.tar.gz$"),("just","casey/just",r"x86_64-unknown-linux-musl.tar.gz$"),("k9s","derailed/k9s",r"^k9s_Linux_amd64.tar.gz$"),
("caddy","caddyserver/caddy",r"linux_amd64.tar.gz$"),("syncthing","syncthing/syncthing",r"^syncthing-linux-amd64.*tar.gz$"),("restic","restic/restic",r"linux_amd64.bz2$"),("cloudflared","cloudflare/cloudflared",r"^cloudflared-linux-amd64$"),("godot","godotengine/godot",r"stable_linux.x86_64.zip$"),("bitwarden","bitwarden/clients",r"^oss-Bitwarden-.*amd64.deb$"),
("joplin","laurent22/joplin",r"^Joplin-[\d.]+.AppImage$"),("dbeaver","dbeaver/dbeaver",r"linux-x86_64.tar.gz$"),("freecad","FreeCAD/FreeCAD",r"Linux-x86_64.AppImage$"),("audacity","audacity/audacity",r"linux.*x86_64.AppImage$"),("starship","starship/starship",r"^starship-x86_64.*musl.tar.gz$"),("micro","micro-editor/micro",r"linux64-static.tar.gz$"),("tealdeer","tealdeer-rs/tealdeer",r"^tealdeer-linux-x86_64-musl$"),
("duf","muesli/duf",r"linux_x86_64.tar.gz$"),("dust","bootandy/dust",r"x86_64.*musl.tar.gz$"),("hyperfine","sharkdp/hyperfine",r"x86_64.*musl.tar.gz$"),("yazi","sxyazi/yazi",r"^yazi-x86_64.*musl.zip$"),("nexttrace","nxtrace/NTrace-core",r"^nexttrace_linux_amd64$")]
with ThreadPoolExecutor(4) as p: L=[x for x in p.map(lambda t:gh(*t),G) if x]
L+=[("rust","1.100.1","https://static.rust-lang.org/dist/rust-1.100.1-x86_64-unknown-linux-gnu.tar.xz","cf0d1dc00dbccc0bc63ec0bdb3da8bafe3e969cb3fbfa36dc5e6205467a50fea"),
("signal-desktop","5.9.0","https://updates.signal.org/desktop/apt/pool/main/s/signal-desktop/signal-desktop_5.9.0_amd64.deb","908ccb91a2af5474e08fc748b3f57519f917490f8456de4cac069605568abede"),
("gradle","9.9.4","https://services.gradle.org/distributions/gradle-9.9.4-bin.zip",c("https://services.gradle.org/distributions/gradle-9.9.4-bin.zip.sha256").strip()),
("kubectl","1.38.0","https://dl.k8s.io/release/v1.38.0/bin/linux/amd64/kubectl",c("https://dl.k8s.io/release/v1.38.0/bin/linux/amd64/kubectl.sha256").strip())]
m="https://dlcdn.apache.org/maven/maven-3/3.10.3/binaries/apache-maven-3.10.3-bin.tar.gz"; h5=(c(m.replace("dlcdn","downloads")+".sha512").split() or [""])[0]; L.append(("maven","3.10.3",m,""))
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
open("manifest2.tsv","w").write("\n".join(r for r in R if not r.startswith("!!"))+"\n"); print("\n".join(x if x.startswith("!!") else x.split("\t")[0]+" "+" ".join(x.split("\t")[i] for i in(1,4,5)) for x in R))

import glob
f=glob.glob("dl/maven__*gz")[0]; print("maven sha512", hashlib.file_digest(open(f,"rb"),"sha512").hexdigest()==h5 and "coincide" or "NO")
