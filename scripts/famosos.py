#!/usr/bin/env python3
"""Programas conocidos a partir de sus binarios oficiales (famosos/dl, sumas comprobadas por scripts/famosos-descargar-*.py, ejecutados desde famosos/).
uso: famosos.py preparar [nombre…]  → deja cada uno en famosos/p/NOMBRE y dice qué bibliotecas le faltan
     famosos.py empaquetar DIR [nombre…]"""
import glob,os,re,shutil,struct,subprocess,sys
from concurrent.futures import ThreadPoolExecutor
F="/root/lfs-pi5/famosos"; L="/mnt/lfs-pi5"; BPM="/root/lfs-pi5/buzzos/target/x86_64-unknown-linux-musl/release/bpm"; REV=1
def sh(*a,**k): return subprocess.run(a,check=True,**k)
VER={}; URL={}
for m in glob.glob(F+"/manifest*.tsv"):
    for l in open(m):
        c=l.rstrip("\n").split("\t")
        if len(c)>3: VER[c[0]]=c[1].replace("+","."); URL[c[0]]=c[2]
def src(n): return next(f for f in glob.glob(f"{F}/dl/{n}__*") if not f.endswith(".p"))
def ext(n):
    f,d=src(n),f"{F}/x/{n}"
    if os.path.exists(d+"/.ok"): return d
    shutil.rmtree(d,ignore_errors=True); os.makedirs(d)
    if ".tar." in f: sh("tar","-xf",f,"-C",d,"--no-same-owner")
    elif f.endswith(".zip"): sh("unzip","-q",f,"-d",d)
    elif f.endswith(".AppImage"):
        h=open(f,"rb").read(64); off=struct.unpack("<Q",h[40:48])[0]+struct.unpack("<HH",h[58:62])[0]*struct.unpack("<HH",h[58:62])[1]
        shutil.rmtree(d); sh("unsquashfs","-q","-n","-no-xattrs","-o",str(off),"-d",d,f,stdout=subprocess.DEVNULL)
    elif f.endswith(".deb"): deb(f,d)
    elif f.endswith(".bz2"): open(d+"/"+n,"wb").write(sh("bzip2","-dc",f,capture_output=True).stdout)
    else: shutil.copy(f,d+"/"+n)
    open(d+"/.ok","w"); return d
def deb(f,d):
    n=next(x for x in sh("ar","t",f,capture_output=True,text=True).stdout.split() if x.startswith("data.tar"))
    with subprocess.Popen(["ar","p",f,n],stdout=subprocess.PIPE) as p: sh("tar","-x",{"xz":"-J","zst":"--zstd","gz":"-z"}[n.split(".")[-1]],"-C",d,"--no-same-owner",stdin=p.stdout)
def one(d):   # si todo va dentro de una sola carpeta, esa
    l=[x for x in os.listdir(d) if x!=".ok"]; return d+"/"+l[0] if len(l)==1 and os.path.isdir(d+"/"+l[0]) else d
def put(p,s,m=0o755): os.makedirs(os.path.dirname(p),exist_ok=True); shutil.copy(s,p); os.chmod(p,m)
def txt(p,t,m=0o644): os.makedirs(os.path.dirname(p),exist_ok=True); open(p,"w").write(t); os.chmod(p,m)
def tree(a,b): os.makedirs(b,exist_ok=True); sh("cp","-a","--no-preserve=ownership",a+"/.",b); (os.path.exists(b+"/.ok") and os.remove(b+"/.ok"))
def lic(d,o,n):
    for f in glob.glob(d+"/**/*",recursive=True):
        if re.match(r"(?i)(licen[sc]e|copying|notice|unlicense)",os.path.basename(f)) and os.path.isfile(f) and f.count("/")-d.count("/")<3: put(f"{o}/usr/share/licenses/{n}/{os.path.basename(f)}",f,0o644)
def bins(n,names,o):
    d=ext(n); names=names or [n]
    for b in names:
        c=[f for f in glob.glob(d+"/**/"+b,recursive=True) if os.path.isfile(f)]; assert c,(n,b); put(f"{o}/usr/bin/{b}",c[0])
    for f in glob.glob(d+"/**/*.[1-8]",recursive=True):
        if os.path.isfile(f) and "/html/" not in f: put(f"{o}/usr/share/man/man{f[-1]}/{os.path.basename(f)}",f,0o644)
    lic(d,o,n)
def desk(o,id,name,com,ex,ic,cat,mime="",wm=""): txt(f"{o}/usr/share/applications/{id}.desktop",f"[Desktop Entry]\nType=Application\nName={name}\nComment={com}\nExec={ex}\nIcon={ic}\nTerminal=false\nCategories={cat}\n"+(f"MimeType={mime}\n" if mime else "")+(f"StartupWMClass={wm}\n" if wm else ""))
def icon(o,n,f):
    b=open(f,"rb").read(32)
    if f.endswith(".svg"): return put(f"{o}/usr/share/icons/hicolor/scalable/apps/{n}.svg",f,0o644)
    w=struct.unpack(">I",b[16:20])[0]; put(f"{o}/usr/share/icons/hicolor/{w}x{w}/apps/{n}.png",f,0o644)
def wrap(o,n,l): txt(f"{o}/usr/bin/{n}","#!/bin/sh\n"+l+"\n",0o755)
def mozilla(n,name,com,cat,mime,o):
    tree(one(ext(n)),f"{o}/opt/{n}"); wrap(o,n,f'export MOZ_ENABLE_WAYLAND=1\nexec /opt/{n}/{n} "$@"')
    for s in (16,32,48,64,128): icon(o,n,f"{o}/opt/{n}/{'browser/' if n=='firefox' else ''}chrome/icons/default/default{s}.png")
    desk(o,n,name,com,n+" %u",n,cat,mime,n); txt(f"{o}/etc/{n}/policies/policies.json",'{ "policies": { "DisableAppUpdate": true, "DontCheckDefaultBrowser": true } }\n')
def electron(d,n,exe,name,com,cat,ic,o,mime="",fl="--password-store=basic "):
    tree(d,f"{o}/opt/{n}"); sb=f"{o}/opt/{n}/chrome-sandbox"; os.chmod(sb,0o4755)
    wrap(o,n,f'export DBUS_SESSION_BUS_ADDRESS=${{DBUS_SESSION_BUS_ADDRESS:-disabled:}}\nexec /opt/{n}/{exe} --ozone-platform=wayland {fl}"$@"'); icon(o,n,ic); desk(o,n,name,com,n+" %U",n,cat,mime)
def appimage(n,name,com,cat,o,env="",ic=None,mime=""):
    d=ext(n); tree(d,f"{o}/opt/{n}"); wrap(o,n,f'export APPDIR=/opt/{n} {env}\nexec /opt/{n}/AppRun "$@"')
    ic=ic or next((f for f in sorted(glob.glob(d+"/*.svg")+glob.glob(d+"/*.png")) if os.path.isfile(f)),None); assert ic,n; icon(o,n,os.path.realpath(ic)); desk(o,n,name,com,n+" %F",n,cat,mime); lic(d,o,n)
B={}  # nombre: (descripción, función, dependencias extra)
def b(n,d,names=None,dep=()): B[n]=(d,lambda o:bins(n,names,o),list(dep))
def a(n,d,fn,dep=()): B[n]=(d,fn,list(dep))
b("bat","cat con colores y números de línea"); b("btop","Monitor de recursos para la terminal"); b("eza","ls moderno, con colores e iconos"); b("fd","Busca archivos, más sencillo que find"); b("fzf","Buscador interactivo para la terminal"); b("ripgrep","Busca texto en archivos, muy rápido",["rg"])
b("gh","GitHub desde la terminal",dep=["git"]); b("git-delta","Diferencias de git con colores",["delta"],["git"]); b("git-lfs","Archivos grandes en git",dep=["git"]); b("hugo","Generador de sitios web"); b("just","Ejecuta las tareas de un proyecto"); b("lazygit","git en la terminal, con ventanas",dep=["git"])
b("opentofu","Infraestructura como código (Terraform libre)",["tofu"]); b("rclone","Copia y sincroniza con la nube"); b("ruff","Revisa y da formato a código Python"); b("uv","Gestor de paquetes y proyectos de Python",["uv","uvx"]); b("zellij","Terminal dividida en paneles y pestañas"); b("zoxide","cd que recuerda tus carpetas"); b("fish","Intérprete de órdenes fácil de usar")
b("k9s","Kubernetes en la terminal"); b("kubectl","Cliente de Kubernetes"); b("caddy","Servidor web con HTTPS automático"); b("restic","Copias de seguridad cifradas"); b("cloudflared","Túneles de Cloudflare"); b("nexttrace","Traceroute que muestra el AS y el lugar de cada salto"); b("starship","Indicador de la terminal a tu gusto"); b("micro","Editor de texto sencillo para la terminal")
a("tealdeer","Ejemplos de uso de cada orden (tldr)",lambda o:put(o+"/usr/bin/tldr",ext("tealdeer")+"/tealdeer")); b("duf","Espacio en disco, con tabla y colores"); b("dust","Qué carpetas ocupan más"); b("hyperfine","Mide cuánto tarda una orden"); b("yazi","Explorador de archivos para la terminal",["yazi","ya"]); b("deno","Ejecuta JavaScript y TypeScript"); b("bun","JavaScript rápido: ejecutar, instalar paquetes y probar"); b("syncthing","Sincroniza carpetas entre tus equipos"); b("yt-dlp","Descarga vídeos y audio de la web",dep=["ffmpeg"])
def nvim(o): d=one(ext("neovim")); tree(d,o+"/usr"); lic(d,o,"neovim")
a("neovim","Editor de texto Neovim",nvim)
def ff(o): tree(ext("fastfetch")+"/fastfetch-linux-amd64/usr",o+"/usr")
a("fastfetch","Resumen del sistema con logotipo",ff)
def hx(o):
    d=one(ext("helix")); put(o+"/usr/lib/helix/hx",d+"/hx"); tree(d+"/runtime",o+"/usr/lib/helix/runtime"); wrap(o,"hx",'export HELIX_RUNTIME=${HELIX_RUNTIME:-/usr/lib/helix/runtime}\nexec /usr/lib/helix/hx "$@"'); lic(d,o,"helix")
a("helix","Editor de código modal para la terminal (hx)",hx)
def node(o):
    d=one(ext("nodejs"))
    for x in("bin","lib","include","share"): tree(d+"/"+x,o+"/usr/"+x)
    lic(d,o,"nodejs")
a("nodejs","JavaScript fuera del navegador, con npm",node)
def go(o):
    d=one(ext("go")); tree(d,o+"/usr/lib/go"); os.makedirs(o+"/usr/bin"); [os.symlink("../lib/go/bin/"+x,o+"/usr/bin/"+x) for x in("go","gofmt")]; lic(d,o,"go"); shutil.rmtree(o+"/usr/lib/go/test",ignore_errors=True)
a("go","Lenguaje Go: compilador y herramientas",go)
def rust(o):
    d=one(ext("rust"))
    for c in open(d+"/components").read().split():
        if c in("rust-docs","rust-docs-json-preview") or "analysis" in c: continue
        tree(d+"/"+c,o+"/usr"); m=o+"/usr/manifest.in"; os.path.exists(m) and os.remove(m)
    if os.path.isdir(o+"/usr/etc"): tree(o+"/usr/etc",o+"/etc"); shutil.rmtree(o+"/usr/etc")
    shutil.rmtree(o+"/usr/share/doc",ignore_errors=True); lic(d,o,"rust")
a("rust","Lenguaje Rust: rustc, cargo, clippy, rustfmt y rust-analyzer",rust)
def jdk(o):
    d=one(ext("openjdk")); tree(d,o+"/usr/lib/jvm/openjdk-25"); os.makedirs(o+"/usr/bin"); [os.symlink("../lib/jvm/openjdk-25/bin/"+x,o+"/usr/bin/"+x) for x in("java","javac","jar","javadoc","jshell","keytool","jcmd","jstack","jmap")]
    txt(o+"/etc/profile.d/openjdk.sh","export JAVA_HOME=${JAVA_HOME:-/usr/lib/jvm/openjdk-25}\n"); lic(d,o,"openjdk")
a("openjdk","Java 25 (OpenJDK Temurin): ejecutar y compilar",jdk)
def japp(n,ex):
    def f(o): d=one(ext(n)); tree(d,f"{o}/opt/{n}"); wrap(o,ex,f'export JAVA_HOME=${{JAVA_HOME:-/usr/lib/jvm/openjdk-25}}\nexec /opt/{n}/bin/{ex} "$@"'); lic(d,o,n)
    return f
a("maven","Compila proyectos de Java (mvn)",japp("maven","mvn"),["openjdk"]); a("gradle","Compila proyectos de Java y Kotlin",japp("gradle","gradle"),["openjdk"])
a("firefox","Navegador web Firefox (binario oficial, en español)",lambda o:mozilla("firefox","Firefox","Navega por la web","Network;WebBrowser;","text/html;x-scheme-handler/http;x-scheme-handler/https;",o)); a("thunderbird","Correo, calendario y contactos (binario oficial, en español)",lambda o:mozilla("thunderbird","Thunderbird","Correo y calendario","Network;Email;","x-scheme-handler/mailto;message/rfc822;",o))
def tg(o):
    put(o+"/opt/telegram-desktop/Telegram",ext("telegram-desktop")+"/Telegram/Telegram"); tree(ext("telegram-desktop")+"/Telegram/TelegramHelpers",o+"/opt/telegram-desktop/TelegramHelpers")
    wrap(o,"telegram-desktop",'export QT_QPA_PLATFORM=wayland\nexec /opt/telegram-desktop/Telegram "$@"'); desk(o,"telegram-desktop","Telegram","Mensajería","telegram-desktop -- %u","telegram","Network;InstantMessaging;","x-scheme-handler/tg;")
a("telegram-desktop","Mensajería Telegram (binario oficial)",tg)
def codium(o): d=one(ext("vscodium")); electron(d,"vscodium","codium","VSCodium","Editor de código","Development;IDE;",d+"/resources/app/resources/linux/code.png",o,"text/plain;"); os.symlink("vscodium",o+"/usr/bin/codium"); [os.remove(f) for f in glob.glob(o+"/opt/vscodium/resources/app/extensions/microsoft-authentication/dist/*msal*")]  # binario propietario de Microsoft
a("vscodium","Editor de código: VS Code libre, sin telemetría",codium)
def edeb(n,dirn,exe,name,com,cat):
    def f(o): d=ext(n); ic=sorted(glob.glob(d+"/usr/share/icons/hicolor/*x*/apps/*.png"),key=os.path.getsize)[-1]; electron(d+"/opt/"+dirn,n,exe,name,com,cat,ic,o)
    return f
a("signal-desktop","Mensajería cifrada Signal (binario oficial)",edeb("signal-desktop","Signal","signal-desktop","Signal","Mensajería cifrada","Network;InstantMessaging;")); a("bitwarden","Gestor de contraseñas Bitwarden",edeb("bitwarden","Bitwarden","bitwarden","Bitwarden","Gestor de contraseñas","Utility;Security;"))
def joplin(o): d=ext("joplin"); ic=sorted(glob.glob(d+"/usr/share/icons/hicolor/*x*/apps/*.png"),key=os.path.getsize)[-1]; e=next(x for x in("joplin","@joplinapp-desktop") if os.path.exists(d+"/"+x)); electron(d,"joplin",e,"Joplin","Notas y tareas","Office;",ic,o,fl="")
a("joplin","Notas y tareas con sincronización",joplin)
def ls(o):
    d=ext("localsend"); e=next(x for x in os.listdir(d) if x.startswith("localsend") and os.access(d+"/"+x,os.X_OK)); tree(d,o+"/opt/localsend"); wrap(o,"localsend",f'exec /opt/localsend/{e} "$@"'); icon(o,"localsend",next(glob.iglob(d+"/data/flutter_assets/assets/img/logo-256.png"))); desk(o,"localsend","LocalSend","Envía archivos a equipos cercanos","localsend","localsend","Network;FileTransfer;")
a("localsend","Envía archivos a equipos y móviles de tu red",ls)
Q="QT_QPA_PLATFORM=wayland"
def kp(o):
    appimage("keepassxc","KeePassXC","Gestor de contraseñas","Utility;Security;",o,Q)
    wrap(o,"keepassxc",'export QT_QPA_PLATFORM=wayland\nexec /opt/keepassxc/usr/bin/keepassxc "$@"')   # su AppRun copia iconos y accesos en la carpeta personal
a("keepassxc","Gestor de contraseñas KeePassXC",kp); a("keepassxc-x","",lambda o:appimage("keepassxc","KeePassXC","Gestor de contraseñas","Utility;Security;",o,Q)); a("qbittorrent","Cliente de BitTorrent",lambda o:appimage("qbittorrent","qBittorrent","Cliente de BitTorrent","Network;FileTransfer;",o,Q,mime="application/x-bittorrent;x-scheme-handler/magnet;"))
a("gimp","Editor de imágenes GIMP",lambda o:appimage("gimp","GIMP","Editor de imágenes","Graphics;",o,"GDK_BACKEND=wayland",mime="image/x-xcf;")); a("inkscape","Dibujo vectorial Inkscape",lambda o:appimage("inkscape","Inkscape","Dibujo vectorial","Graphics;VectorGraphics;",o,"GDK_BACKEND=wayland",mime="image/svg+xml;"))
a("krita","Pintura digital Krita",lambda o:appimage("krita","Krita","Pintura digital","Graphics;",o,Q,mime="application/x-krita;")); a("freecad","Diseño 3D paramétrico FreeCAD",lambda o:fcad(o)); a("audacity","Editor de audio Audacity",lambda o:auda(o))
def fcad(o):
    appimage("freecad","FreeCAD","Diseño 3D paramétrico","Graphics;Engineering;",o,"FREECAD_QT_QPA_PLATFORM=wayland")
    # su OpenGL no encuentra el Mesa del sistema: se usa el de BuzzOS (libgl-egl)
    for f in glob.glob(o+"/opt/freecad/usr/lib/lib*.so*"):
        if re.match(r"lib(EGL|GL|OpenGL|GLX|GLdispatch|GLESv?\d*[^.]*)\.so",os.path.basename(f)): os.remove(f)
def auda(o):
    appimage("audacity","Audacity","Editor de audio","AudioVideo;Audio;",o); wrap(o,"audacity",'export APPDIR=/opt/audacity\nexec /opt/audacity/AppRun -platform wayland "$@"')
def blend(o): d=one(ext("blender")); tree(d,o+"/opt/blender"); wrap(o,"blender",'exec /opt/blender/blender "$@"'); icon(o,"blender",d+"/blender.svg"); desk(o,"blender","Blender","Modelado y animación 3D","blender %f","blender","Graphics;3DGraphics;","application/x-blender;")
a("blender","Modelado, animación y render 3D",blend)
def godot(o): d=ext("godot"); put(o+"/usr/bin/godot",glob.glob(d+"/Godot*")[0]); desk(o,"godot","Godot","Motor de juegos","godot --display-driver wayland --rendering-driver opengl3","applications-games","Development;IDE;")
a("godot","Motor para crear juegos 2D y 3D",godot)
def dbe(o): d=one(ext("dbeaver")); tree(d,o+"/opt/dbeaver"); wrap(o,"dbeaver",'export GDK_BACKEND=wayland\nexec /opt/dbeaver/dbeaver "$@"'); icon(o,"dbeaver",d+"/dbeaver.png"); desk(o,"dbeaver","DBeaver","Gestor de bases de datos","dbeaver","dbeaver","Development;Database;")
a("dbeaver","Gestor de bases de datos (PostgreSQL, MySQL, SQLite…)",dbe)
def lo(o):
    t=F+"/x/lo-debs"; shutil.rmtree(t,ignore_errors=True); os.makedirs(t)
    for n in("libreoffice","libreoffice-es"):
        for f in sorted(glob.glob(ext(n)+"/**/*.deb",recursive=True)):
            if not re.search(r"kde-integration|onlineupdate|dict-fr|python-script-provider-x",f): deb(f,t)
    tree(t,o); d=glob.glob(o+"/opt/libreoffice*")[0]; b0=os.path.basename(d)
    for x in glob.glob(o+"/usr/bin/*")+glob.glob(o+"/usr/local/bin/*"): os.remove(x)
    shutil.rmtree(o+"/usr/local",ignore_errors=True); wrap(o,"libreoffice",f'export SAL_USE_VCLPLUGIN=${{SAL_USE_VCLPLUGIN:-gtk3}} GDK_BACKEND=wayland\nexec /opt/{b0}/program/soffice "$@"'); os.symlink("libreoffice",o+"/usr/bin/soffice"); lic(d,o,"libreoffice")
    for f in glob.glob(o+"/usr/share/applications/*.desktop")+glob.glob(d+"/share/xdg/*.desktop"):
        if os.path.isfile(f): s=open(f).read(); open(f,"w").write(re.sub(r"(?m)^(Try)?Exec=libreoffice[\d.]+",r"\1Exec=libreoffice",s))
a("libreoffice","Oficina completa LibreOffice, en español",lo)
B.pop("keepassxc-x"); B.pop("signal-desktop"); B.pop("localsend")   # Signal exige X11; LocalSend, bibliotecas de bandeja que no hay
# --- bibliotecas
def elf(f):
    try:
        with open(f,"rb") as h: return h.read(4)==b"\x7fELF"
    except OSError: return False
OWN={}
def owners():
    for p in glob.glob(L+"/var/lib/bpm/local/*/files"):
        n=p.split("/")[-2]
        for l in open(p,errors="replace"):
            l=l.strip()
            if re.match(r"usr/lib/[^/]+\.so",l): OWN[os.path.basename(l)]=n
    for f in glob.glob(L+"/usr/lib/*.so*"): OWN.setdefault(os.path.basename(f),"buzzos-base")
def need(o):
    have,want={},{}
    for r,_,fs in os.walk(o):
        for x in fs:
            f=r+"/"+x; have[x]=1
            if not os.path.islink(f) and elf(f):
                q=subprocess.run(["objdump","-p",f],capture_output=True,text=True,errors="replace").stdout
                for m in re.findall(r"NEEDED\s+(\S+)",q): want.setdefault(m,f[len(o):])
                for m in re.findall(r"SONAME\s+(\S+)",q): have[m]=1
    w={k:v for k,v in want.items() if k not in have}; return {OWN[k] for k in w if k in OWN},{k:v for k,v in w.items() if k not in OWN}
def prep(n):
    o=f"{F}/p/{n}"; shutil.rmtree(o,ignore_errors=True); os.makedirs(o)
    try: B[n][1](o)
    except Exception as e: return n,None,repr(e)[:300]
    dep,miss=need(o); dep={"gtk3-x11" if x=="gtk3" else x for x in dep}; open(o+".dep","w").write("\n".join(sorted((dep|set(B[n][2])|{"buzzos-base"})-{n}))); return n,dep,miss
def pack(n):
    o=f"{F}/p/{n}"; sh("chown","-R","root:root",o); sh("chmod","-R","u=rwX,go=rX",o)
    for f in glob.glob(o+"/opt/*/chrome-sandbox"): os.chmod(f,0o4755)
    c=[BPM,"pack",o,"--name",n,"--version",f"{VER[n]}-{REV}","--description",B[n][0],"-o",sys.argv[2]]
    dp=set(open(o+".dep").read().split())
    if glob.glob(o+"/usr/share/applications/*") and n!="neovim": dp|={"mesa","wayland","libxkbcommon","fontconfig","liberation-fonts","alsa-lib"}   # las cargan al vuelo
    for d in sorted(dp): c+=["--depends",d]
    if os.path.exists(f"{F}/{n}.install"): c+=["--script",f"{F}/{n}.install"]
    r=subprocess.run(c,capture_output=True,text=True); return n+(" ok" if not r.returncode else " FALLO "+r.stderr[-300:])
if __name__=="__main__":
    k=sys.argv[1]; sel=sys.argv[2 if k=="preparar" else 3:] or list(B); owners()
    with ThreadPoolExecutor(5) as p:
        if k=="preparar":
            for n,d,m in p.map(prep,sel): print(n,"OK" if d is not None and not m else ("FALLO" if d is None else "FALTAN"),m if m else "")
        else: print(*p.map(pack,sel),sep="\n")
