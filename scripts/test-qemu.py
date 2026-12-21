#!/usr/bin/env python3
"""Prueba automática de la ISO de BuzzOS en QEMU.
uso: test-qemu.py install|boot-bios|boot-uefi|desktop  (trabaja en /root/lfs/iso/test)"""
import codecs, os, socket, subprocess, sys, time, re

ISO = os.environ.get("BUZZ_ISO", "/root/lfs/iso/BuzzOS-0.1-x86_64.iso")
W = os.environ.get("BUZZ_W", "/root/lfs/iso/test")
DISK = f"{W}/disk.qcow2"
os.makedirs(W, exist_ok=True)
FWD = None   # puerto del anfitrión que llega al 3389 de la VM (prueba rdp)

def qemu(extra, serial_sock, mon_sock):
    for s in (serial_sock, mon_sock):
        if os.path.exists(s): os.remove(s)
    cmd = ["qemu-system-x86_64", "-enable-kvm", "-m", os.environ.get("BUZZ_MEM", "4096"), "-smp", "4"] + (["-cpu", os.environ["BUZZ_CPU"]] if os.environ.get("BUZZ_CPU") else []) + ([] if "-display" in extra else ["-display", "none"]) + [
           "-serial", f"unix:{serial_sock},server,nowait", "-monitor", f"unix:{mon_sock},server,nowait",
           "-netdev", "user,id=n0" + (f",hostfwd=tcp:127.0.0.1:{FWD}-:3389" if FWD else ""), "-device", os.environ.get("BUZZ_NIC", "virtio-net-pci") + ",netdev=n0"] + extra
    import atexit
    def stop(p):   # no dejar VMs huérfanas y esperar a que suelten el disco
        if p.poll() is None: p.kill()
        p.wait()
    # la VM de la prueba anterior puede tener aún bloqueado el disco: QEMU sale enseguida y se reintenta
    for _ in range(10):
        p = subprocess.Popen(cmd, stdout=open(f"{W}/qemu.log", "w"), stderr=subprocess.STDOUT)
        atexit.register(stop, p)
        for _ in range(150):
            if os.path.exists(serial_sock) or p.poll() is not None: break
            time.sleep(0.1)
        time.sleep(0.5)
        if p.poll() is None and os.path.exists(serial_sock): break
        stop(p); time.sleep(2)
    else:
        raise RuntimeError("QEMU no arranca: " + open(f"{W}/qemu.log").read()[-800:])
    time.sleep(0.3)
    s = socket.socket(socket.AF_UNIX); s.connect(serial_sock); s.settimeout(0.5)
    return p, s

class Console:
    def __init__(self, sock, logname):
        self.s, self.buf, self.log = sock, "", open(f"{W}/{logname}", "w")
        self.dec = codecs.getincrementaldecoder("utf-8")(errors="replace")
    def read(self):
        try:
            d = self.dec.decode(self.s.recv(65536))
            self.buf += d; self.log.write(d); self.log.flush()
        except socket.timeout: pass
    def expect(self, pattern, timeout):
        end = time.time() + timeout
        while time.time() < end:
            self.read()
            m = re.search(pattern, self.buf)
            if m: self.buf = self.buf[m.end():]; return m
        raise TimeoutError(f"no apareció /{pattern}/ en {timeout}s; últimas líneas:\n{self.buf[-1500:]}")
    def send(self, text): self.s.sendall(text.encode())

def monitor(sock, cmd):
    m = socket.socket(socket.AF_UNIX); m.connect(sock); m.settimeout(2)
    time.sleep(0.2)
    try: m.recv(65536)
    except socket.timeout: pass
    m.sendall((cmd + "\n").encode()); time.sleep(1); m.close()

def extract_boot():
    if os.environ.get("BUZZ_KEEP_BOOT"): return
    """Kernel e initrd de la ISO para arrancar con console=ttyS0"""
    for f in ("vmlinuz", "initrd.img"):
        subprocess.run(["xorriso", "-osirrox", "on", "-indev", ISO, "-extract", f"/boot/{f}", f"{W}/{f}"],
                       check=True, capture_output=True)

def shell(c, cmd, timeout=60):
    mark = f"__FIN{int(time.time()*1000)}__"
    c.send(f"{cmd}; echo {mark} $?\n")
    m = c.expect(re.escape(mark) + r" (\d+)", timeout)
    return int(m.group(1))

def usb_iso(boot=""):
    """La ISO grabada en un USB: el kernel ve sus particiones (una HFS+ lleva la misma etiqueta), cosa que en un CD no pasa"""
    return ["-device", "qemu-xhci,id=xh", "-drive", f"if=none,id=usbiso,format=raw,readonly=on,file={ISO}", "-device", "usb-storage,bus=xh.0,drive=usbiso,removable=on" + boot]

def live_boot(extra=(), append="console=ttyS0,115200", usb=False):
    extract_boot()
    p, s = qemu([*(usb_iso() if usb else ["-cdrom", ISO]), "-kernel", f"{W}/vmlinuz", "-initrd", f"{W}/initrd.img", "-append", append,
                 "-drive", f"file={DISK},if=virtio,format=qcow2", *extra], f"{W}/serial.sock", f"{W}/mon.sock")
    c = Console(s, "live-serial.log")
    c.expect(r"buzzos-live login: root|root@buzzos-live|\]# |# $", 240)
    time.sleep(2); c.send("\n")
    c.expect(r"# $|\$ $", 30)
    c.send("export TERM=dumb PS1='# '\n"); c.expect(r"# $", 10)
    return p, c

def install():
    if os.path.exists(DISK): os.remove(DISK)
    subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", DISK, "20G"], check=True)
    p, c = live_boot(usb=True)
    print("· live arrancado desde USB; sysfetch:")
    shell(c, "sysfetch | sed 's/\\x1b\\[[0-9;]*m//g' | head -14")
    print(c.buf[-1200:])
    # protección: el medio live no se ofrece ni se acepta como destino
    rc = shell(c, "binstall --auto --machine --disk /dev/sda --source /run/buzzos/sfs")
    print(f"· instalar sobre el medio live -> código {rc} (se espera != 0)"); assert rc != 0
    print("· discos ofrecidos:", shell(c, "binstall --list-disks") == 0)
    extra = ""
    if os.environ.get("BUZZ_SESION"):   # sesión de la cuenta de Buzzster, como la deja la página «Cuenta» del instalador
        import atexit
        with socket.socket() as t: t.bind(("127.0.0.1", 0)); sp = t.getsockname()[1]
        r = subprocess.Popen([sys.executable, "-m", "http.server", str(sp), "--bind", "127.0.0.1", "-d", os.path.dirname(os.environ["BUZZ_SESION"])], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); atexit.register(r.kill); time.sleep(1.5)
        assert shell(c, f"for i in $(seq 30); do ip -4 route | grep -q default && break; sleep 1; done; umask 077; curl -fsS -o /run/buzzster-sesion http://10.0.2.2:{sp}/{os.path.basename(os.environ['BUZZ_SESION'])}") == 0
        extra = " --stats 0 --buzzster-session /run/buzzster-sesion"
    c.send("binstall --auto --machine --disk /dev/vda --hostname prueba --user tester --password tester --swap 1 --timezone Europe/Madrid --autologin 1 --profile " + os.environ.get("BUZZ_PROFILE", "desktop") + extra + "; echo FIN $?\n")
    m = c.expect(r"@DONE|@ERROR[^\n]*", 1200)
    print("· resultado:", m.group(0)); assert m.group(0) == "@DONE"
    c.expect(r"FIN 0", 30)
    c.send("sync; poweroff -f\n")
    p.wait(60); print("INSTALL_OK")

def usb_boot():
    """Arranque completo desde un USB (cargador incluido), en BIOS y UEFI, con un NVMe vacío: tercera entrada del menú, que escribe por la consola serie"""
    bad = []
    for fw in ("bios", "uefi"):
        subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", f"{W}/nvme.qcow2", "20G"], check=True)
        extra = usb_iso(",bootindex=0") + ["-drive", f"if=none,id=nv,format=qcow2,file={W}/nvme.qcow2", "-device", "nvme,drive=nv,serial=1"]
        if fw == "uefi":
            vars_ = f"{W}/OVMF_VARS.fd"; subprocess.run(["cp", "/usr/share/OVMF/OVMF_VARS_4M.fd", vars_])
            extra += ["-drive", "if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd", "-drive", f"if=pflash,format=raw,file={vars_}"]
        p, s = qemu(extra, f"{W}/serial.sock", f"{W}/mon.sock"); c = Console(s, f"usb-{fw}.log"); mon = f"{W}/mon.sock"
        try:
            # el menú sale a distinta hora según el firmware: se espera a que la pantalla pase a modo gráfico y quede quieta
            for _ in range(40):
                monitor(mon, f"screendump {W}/usb-{fw}.ppm"); d = open(f"{W}/usb-{fw}.ppm", "rb").read()
                w = int(d.split(b"\n", 2)[1].split()[0])
                if w >= 800 and len(set(d[-w * 3 * 400:][::997])) > 8: break
            subprocess.run(["convert", f"{W}/usb-{fw}.ppm", f"{W}/usb-{fw}.png"])
            for k in ("down", "down", "ret"): monitor(mon, f"sendkey {k}")
            c.expect(r"root@buzzos-live", 120); time.sleep(2)
            c.send("export TERM=dumb PS1='# '\n"); c.expect(r"# $", 10)
            c.send("grep /run/buzzos/medium /proc/mounts; ls -d /sys/firmware/efi; binstall --list-disks; echo FIN\n"); m = c.expect(r"(?s)echo FIN\r?\n(.*)FIN", 20)
            out = m.group(1); print(f"--- {fw}\n{out}")
            if "iso9660" not in out or "nvme0n1" not in out or "/dev/sda\t" in out or ("/sys/firmware/efi\r" in out) != (fw == "uefi"): bad.append(fw)
        except TimeoutError as e: print(f"--- {fw}: {e}"); bad.append(fw)
        p.kill(); p.wait()
    print("USB_OK" if not bad else f"USB_FAIL {bad}")
    if bad: sys.exit(1)

def boot_installed(uefi):
    extra = ["-drive", f"file={DISK},if=virtio,format=qcow2"]
    if uefi:
        vars_ = f"{W}/OVMF_VARS.fd"; subprocess.run(["cp", "/usr/share/OVMF/OVMF_VARS_4M.fd", vars_])
        extra += ["-drive", "if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd",
                  "-drive", f"if=pflash,format=raw,file={vars_}"]
    p, s = qemu(extra, f"{W}/serial.sock", f"{W}/mon.sock")
    c = Console(s, f"boot-{'uefi' if uefi else 'bios'}.log")
    c.expect(r"prueba login:", 300)
    time.sleep(2); monitor(f"{W}/mon.sock", f"screendump {W}/arranque.ppm")
    subprocess.run(["convert", f"{W}/arranque.ppm", f"{W}/arranque-{'uefi' if uefi else 'bios'}.png"])
    c.send("tester\n"); c.expect(r"[Pp]assword:", 30); c.send("tester\n")
    c.expect(r"\$ $", 60)
    c.send("export PS1='$ '; touch ~/.no-desktop\n"); c.expect(r"\$ $", 10)
    c.send("cat /etc/os-release | head -2; uname -r; bpm list | wc -l; bsvc list | head -12; /sbin/ip -br addr\n"); time.sleep(4); c.read()
    print(c.buf[-2000:])
    c.send("echo RED=$(ip -4 -br addr | grep -v '^lo' | grep -c UP)/$(getent hosts deb.debian.org >/dev/null && echo dns-ok || echo sin-dns)\n")
    m = c.expect(r"RED=(\d+)/(dns-ok|sin-dns)", 30); red = (m.group(1), m.group(2)); print("red:", red)
    c.send("echo PKGS=$(for p in binstall buzz-installer buzz-shell buzz-desktop mesa; do test -d /var/lib/bpm/local/$p && echo -n \"$p,\"; done)/$(command -v buzz-installer binstall | wc -l)/$(ls /etc/profile.d/buzz-session.sh 2>/dev/null | wc -l)END\n")
    m = c.expect(r"PKGS=([a-z,-]*)/(\d+)/(\d+)END", 30); pk = m.group(1).split(",")[:-1] if m.group(1) else []
    print("paquetes:", pk, "binarios del instalador:", m.group(2), "autoarranque gráfico:", m.group(3))
    minimal = os.environ.get("BUZZ_PROFILE") == "minimal"
    c.send("echo BOOTINFO=$(grep -c BOOT_IMAGE= /proc/cmdline)/$(grep -cw splash /proc/cmdline)/$(ls /etc/rc.d/rcS.d/ | grep -c splash)/$(test -e /run/buzz-splash.pid && echo vivo || echo parado)/$(ls /boot/efi/EFI/BuzzOS 2>/dev/null | tr '\\n' ,)END\n")
    bi = c.expect(r"BOOTINFO=(\d+)/(\d+)/(\d+)/(\w+)/([^E]*)END", 30)
    print("arranque: grub=%s splash-cmdline=%s splash-rc=%s splash=%s ESP=%s" % bi.groups())
    if uefi and bi.group(1) != "0":   # GRUB añade BOOT_IMAGE=, buzzboot no (la ESP solo la lee root)
        print("BOOT_FAIL: en UEFI no arrancó buzzboot"); sys.exit(1)
    if bi.group(4) != "parado":
        print("BOOT_FAIL: buzz-splash sigue en marcha tras el arranque"); sys.exit(1)
    c.send("echo TTY1=$(grep '^1:' /etc/inittab | grep -o 'buzz-dm\\|agetty' | head -1)END\n")
    tty1 = c.expect(r"TTY1=([a-z-]*)END", 30).group(1); print("tty1:", tty1)
    c.send("echo; awk '$2 ~ /^\\/(sys|dev\\/shm|sys\\/fs\\/cgroup|proc|run)?$/ {print $2, $4}' /proc/mounts; echo FIN""_CHECK\n")
    end = time.time() + 6
    while time.time() < end: c.read()
    mounts = "\n".join(l.strip() for l in c.buf.replace("\r", "").split("\n") if re.match(r"\s*/(sys|proc|run|dev/shm|sys/fs/cgroup)? rw", l))
    print(mounts.strip())
    # el escritorio debe volver a arrancar solo en la siguiente prueba
    c.send("rm -f ~/.no-desktop; sync\n"); time.sleep(2)
    monitor(f"{W}/mon.sock", "system_powerdown"); time.sleep(3); p.kill()
    if "binstall" in pk or "buzz-installer" in pk or m.group(2) != "0":
        print("BOOT_FAIL: el instalador quedó en el sistema instalado"); sys.exit(1)
    if minimal and (pk or m.group(3) != "0"):
        print("BOOT_FAIL: la instalación mínima tiene el escritorio:", pk); sys.exit(1)
    if not minimal and not {"buzz-shell", "buzz-desktop", "mesa"} <= set(pk):
        print("BOOT_FAIL: falta el escritorio en la instalación con escritorio:", pk); sys.exit(1)
    if tty1 != ("agetty" if minimal else "buzz-dm"):
        print("BOOT_FAIL: tty1 usa", tty1, "y debería usar", "agetty" if minimal else "buzz-dm"); sys.exit(1)
    if red[0] == "0" or red[1] != "dns-ok":
        print("BOOT_FAIL: sin red en el sistema instalado"); sys.exit(1)
    if not re.search(r"^/ rw", mounts, re.M) or "/sys/fs/cgroup" not in mounts:
        print("BOOT_FAIL: hay [ FAIL ] en el arranque o / no está en rw"); sys.exit(1)
    print(f"BOOT_{'UEFI' if uefi else 'BIOS'}_OK")

def splash():
    """Capturas de buzzboot + buzz-splash al arrancar el sistema instalado (UEFI) y al apagarlo"""
    vars_ = f"{W}/OVMF_VARS.fd"; subprocess.run(["cp", "/usr/share/OVMF/OVMF_VARS_4M.fd", vars_])
    extra = ["-drive", f"file={DISK},if=virtio,format=qcow2", "-vga", "none", "-device", os.environ.get("BUZZ_VGA", "virtio-vga"),
             "-drive", "if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd", "-drive", f"if=pflash,format=raw,file={vars_}"]
    p, s = qemu(extra, f"{W}/serial.sock", f"{W}/mon.sock")
    c = Console(s, "splash.log")
    mon = f"{W}/mon.sock"
    def shot(n):
        try: monitor(mon, f"screendump {W}/{n}.ppm")
        except OSError: return   # la VM ya se apagó
        subprocess.run(["convert", f"{W}/{n}.ppm", f"{W}/{n}.png"])
    t0 = time.time(); i = 0
    while time.time() - t0 < 45:
        shot(f"sp-boot-{i:02d}"); i += 1; c.read()
    c.expect(r"prueba login:", 200)
    c.send("root\n"); c.expect(r"[Pp]assword:", 30); c.send("buzzos\n"); c.expect(r"# $", 60)
    c.send("ls -l /run/buzz-splash.pid; grep -c splash /proc/cmdline; poweroff\n")
    t0 = time.time(); j = 0
    while time.time() - t0 < 25 and p.poll() is None:
        shot(f"sp-off-{j:02d}"); j += 1; c.read()
    print(c.buf[-1500:].replace("\r", ""))
    print(f"SPLASH_DONE capturas={i}+{j}")

def installed_desktop():
    """Disco instalado con gráficos: login automático en tty1 como usuario normal, diagnóstico por serie"""
    vga = os.environ.get("BUZZ_VGA", "virtio")
    gfx = (["-vga", "none", "-device", "virtio-vga"] if vga == "virtio" else
           ["-vga", "none", "-device", "virtio-vga-gl", "-display", "egl-headless,rendernode=/dev/dri/renderD128"] if vga == "virgl" else ["-vga", vga])
    p, s = qemu(["-drive", f"file={DISK},if=virtio,format=qcow2", "-usb", "-device", "usb-tablet"] + gfx,
                f"{W}/serial.sock", f"{W}/mon.sock")
    mon = f"{W}/mon.sock"
    c = Console(s, "inst-desktop.log")
    # sin tocar el teclado: tty1 entra sola y abre el escritorio
    c.expect(r"prueba login:", 300); time.sleep(35)
    monitor(mon, f"screendump {W}/inst-desktop.ppm"); subprocess.run(["convert", f"{W}/inst-desktop.ppm", f"{W}/inst-desktop.png"])
    c.send("tester\n"); c.expect(r"[Pp]assword:", 30); c.send("tester\n"); c.expect(r"\$ $", 60)
    c.send("ps -eo user,args | grep -E 'buzz|seatd|weston' | grep -v grep; tail -25 /run/user/*/buzz-shell.log /run/user/*/weston.log 2>&1; ls -l /run/user/ /dev/dri /run/seatd.sock; id\n")
    end = time.time() + 6
    while time.time() < end: c.read()
    print(c.buf[-3500:]); p.kill()

def vga_matrix():
    """Arranque live normal (GRUB) con varias tarjetas gráficas; una captura de cada una"""
    for vga in os.environ.get("BUZZ_VGAS", "std,virtio,qxl,cirrus,vmware").split(","):
        for fw in os.environ.get("BUZZ_FWS", "bios").split(","):
            gfx = (["-vga", "none", "-device", "virtio-vga"] if vga == "virtio" else
                   ["-vga", "none", "-device", "virtio-vga-gl", "-display", "egl-headless,rendernode=/dev/dri/renderD128"] if vga == "virgl" else ["-vga", vga])
            if fw == "uefi":
                vars_ = f"{W}/OVMF_VARS.fd"; subprocess.run(["cp", "/usr/share/OVMF/OVMF_VARS_4M.fd", vars_])
                gfx += ["-drive", "if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd",
                        "-drive", f"if=pflash,format=raw,file={vars_}"]
            p, s = qemu(["-cdrom", ISO, "-boot", "d", "-usb", "-device", "usb-tablet"] + gfx, f"{W}/serial.sock", f"{W}/mon.sock")
            time.sleep(80)
            name = f"vga-{vga}-{fw}"
            monitor(f"{W}/mon.sock", f"screendump {W}/{name}.ppm"); subprocess.run(["convert", f"{W}/{name}.ppm", "-resize", "640x", f"{W}/{name}.png"])
            p.kill(); p.wait(); print(name, flush=True)

def keyboard():
    """Teclear dentro del instalador (página Usuario) y capturar"""
    vga = os.environ.get("BUZZ_VGA", "virtio")
    gfx = ["-vga", "none", "-device", "virtio-vga"] if vga == "virtio" else ["-vga", vga]
    p, c = live_boot(extra=gfx + ["-usb", "-device", "usb-tablet"], append="console=tty0 console=ttyS0,115200")
    mon = f"{W}/mon.sock"
    time.sleep(25)
    def shot(n): monitor(mon, f"screendump {W}/{n}.ppm"); subprocess.run(["convert", f"{W}/{n}.ppm", f"{W}/{n}.png"])
    shot("k0")
    for k in "hola": monitor(mon, f"sendkey {k}"); time.sleep(0.2)
    time.sleep(2); shot("k1")
    c.send("pkill buzz-installer; sleep 1; WAYLAND_DISPLAY=wayland-1 XDG_RUNTIME_DIR=/run/user/0 BUZZ_DEMO=1 BUZZ_DEMO_PAGE=4 buzz-installer >/tmp/k.log 2>&1 &\n")
    time.sleep(12)
    for k in ["ctrl-a"] + list("pepe"): monitor(mon, f"sendkey {k}"); time.sleep(0.2)
    time.sleep(2); shot("k2")
    c.send("grep -iE 'key|xkb|error|warn' /tmp/k.log | tail; grep -iE 'xkb|key' /run/user/0/buzz-shell.log | tail -5; cat /proc/bus/input/devices | grep -E 'N: Name'\n")
    end = time.time() + 5
    while time.time() < end: c.read()
    print(c.buf[-2500:]); p.kill()

def settings_check():
    """Sistema instalado: permisos de badmin, grupos de usuarios nuevos, Ajustes y foot en la sesión de tester"""
    p, s = qemu(["-drive", f"file={DISK},if=virtio,format=qcow2", "-usb", "-device", "usb-tablet", "-vga", "none", "-device", "virtio-vga"],
                f"{W}/serial.sock", f"{W}/mon.sock")
    mon = f"{W}/mon.sock"
    def shot(n): monitor(mon, f"screendump {W}/{n}.ppm"); subprocess.run(["convert", f"{W}/{n}.ppm", f"{W}/{n}.png"])
    c = Console(s, "settings.log")
    c.expect(r"\w+ login:", 300); time.sleep(30)
    c.send("root\n"); c.expect(r"[Pp]assword:", 30); c.send("buzzos\n"); c.expect(r"# $", 60)
    c.send("export PS1='# '\n"); time.sleep(1)
    run = "WAYLAND_DISPLAY=wayland-1 XDG_RUNTIME_DIR=/run/user/1000 HOME=/home/tester USER=tester"
    cmds = ["ls -l /usr/bin/badmin", "grep ^GROUPS /etc/default/useradd", "useradd -m pepe && id pepe",
            "su tester -c 'badmin hostname colmena' && cat /etc/hostname",
            "su pepe -c 'badmin hostname malo'; echo rc=$?",
            "printf 'clave1\\n' | su tester -c 'badmin useradd ana 0' && id ana",
            f"su tester -c '{run} buzz-settings >/tmp/set.log 2>&1 &'"]
    for cmd in cmds:
        c.send(cmd + "\n"); end = time.time() + 4
        while time.time() < end: c.read()
    time.sleep(8); shot("s1-ajustes")
    def click(x, y):
        monitor(mon, f"mouse_move {x} {y}"); time.sleep(0.3); monitor(mon, "mouse_button 1"); time.sleep(0.15); monitor(mon, "mouse_button 0")
    # lo mismo que hace Ajustes al elegir un tema: el shell debe aplicarlo solo, en caliente
    c.send("su tester -c 'mkdir -p ~/.config/buzz-shell; echo Tela-circle-yellow-dark > ~/.config/buzz-shell/icon-theme'\n")
    time.sleep(5); shot("s2-tela")
    c.send(f"cd /home/tester; su tester -c '{run} foot >/tmp/foot.log 2>&1 &'; cd\n"); time.sleep(6); shot("s3-foot")
    c.send("cat /tmp/set.log /tmp/foot.log | tail -5\n"); end = time.time() + 3
    while time.time() < end: c.read()
    c.send("badmin hostname prueba; userdel -r pepe; userdel -r ana\n"); time.sleep(3)
    print(c.buf[-3500:]); p.kill()

def desktop():
    """Arranca la ISO con gráficos (entrada normal de GRUB) y recorre el escritorio con el teclado"""
    p, s = qemu(["-cdrom", ISO, "-boot", "d", "-vga", "none", "-device", "virtio-vga", "-usb", "-device", "usb-tablet"],
                f"{W}/serial.sock", f"{W}/mon.sock")
    mon = f"{W}/mon.sock"
    def shot(name):
        monitor(mon, f"screendump {W}/{name}.ppm"); subprocess.run(["convert", f"{W}/{name}.ppm", f"{W}/{name}.png"])
    time.sleep(75); shot("d1-instalador")
    monitor(mon, "sendkey alt-f4"); time.sleep(4); shot("d2-escritorio")
    monitor(mon, "sendkey meta_l"); time.sleep(4); shot("d3-lanzador")
    for k in "arc": monitor(mon, f"sendkey {k}")
    time.sleep(2); shot("d4-busqueda")
    monitor(mon, "sendkey ret"); time.sleep(15); shot("d5-archivos")
    p.kill(); print("capturas en", W)

def debug_desktop():
    """Escritorio en tty1 + consola serie para leer los registros"""
    vga = os.environ.get("BUZZ_VGA", "virtio")
    gfx = ["-vga", "none", "-device", "virtio-vga"] if vga == "virtio" else ([] if vga == "default" else
          ["-vga", "none", "-device", "virtio-vga-gl", "-display", "egl-headless,rendernode=/dev/dri/renderD128"] if vga == "virgl" else ["-vga", vga])
    p, c = live_boot(extra=gfx + ["-usb", "-device", "usb-tablet"], append="console=tty0 console=ttyS0,115200")
    time.sleep(30)
    cmds = os.environ.get("BUZZ_DBG", "tail -25 /run/user/0/buzz-shell.log").split(";;")
    for cmd in cmds:
        c.send(cmd + "\n")
        end = time.time() + (12 if "installer" in cmd else 3)
        while time.time() < end: c.read()
    print(c.buf[-7000:])
    monitor(f"{W}/mon.sock", f"screendump {W}/debug.ppm"); subprocess.run(["convert", f"{W}/debug.ppm", f"{W}/debug.png"])
    p.kill()

def dm():
    """buzz-dm: inicio automático solo al arrancar, pantalla de bloqueo/inicio de sesión al salir, bpower como usuario normal"""
    p, s = qemu(["-drive", f"file={DISK},if=virtio,format=qcow2", "-usb", "-device", "usb-tablet", "-vga", "none", "-device", "virtio-vga"],
                f"{W}/serial.sock", f"{W}/mon.sock")
    mon = f"{W}/mon.sock"
    def shot(n): monitor(mon, f"screendump {W}/{n}.ppm"); subprocess.run(["convert", f"{W}/{n}.ppm", f"{W}/{n}.png"])
    def keys(text):
        names = {" ": "spc", "\n": "ret"}
        for ch in text: monitor(mon, f"sendkey {names.get(ch, ch)}"); time.sleep(0.12)
    c = Console(s, "dm.log")
    c.expect(r"prueba login:", 300); time.sleep(30)
    shot("dm1-autologin")
    c.send("root\n"); c.expect(r"[Pp]assword:", 30); c.send("buzzos\n"); c.expect(r"# $", 60)
    c.send("export PS1='# '\n"); time.sleep(1)
    def q(cmd, pat, t=20):
        c.send(cmd + "\n"); return c.expect(pat, t)
    who = q("echo SES=$(ps -o user= -C buzz-shell | sort -u | tr '\\n' ,)/$(pgrep -x buzz-dm | wc -l)END", r"SES=([a-z0-9,]*)/(\d+)END").groups()
    print("sesión tras el arranque:", who)
    # terminar la sesión (como «Cerrar sesión»): buzz-dm debe mostrar la pantalla de inicio de sesión, no entrar otra vez solo
    c.send("for p in $(pgrep -u tester -x buzz-shell); do kill $p; done\n"); time.sleep(12)
    gre = q("echo GRE=$(ps -o user=,args= -C buzz-shell | grep -c 'buzzdm.*--greeter')/$(ps -o user= -C buzz-shell | grep -c tester)END", r"GRE=(\d+)/(\d+)END").groups()
    print("tras cerrar sesión (greeter, sesiones de tester):", gre)
    shot("dm2-bloqueo")
    keys("\n"); time.sleep(2); shot("dm3-login")
    keys("malaclave\n"); time.sleep(6); shot("dm4-error")
    keys("tester\n"); time.sleep(15); shot("dm5-escritorio")
    who2 = q("echo SES2=$(ps -o user= -C buzz-shell | sort -u | tr '\\n' ,)END", r"SES2=([a-z0-9,]*)END").groups()
    print("tras iniciar sesión:", who2)
    c.send("tail -8 /var/log/buzz-dm.log; ls -l /usr/bin/bpower\n"); time.sleep(3); c.read()
    print(c.buf[-1500:])
    # apagar como usuario normal (lo que hace el botón de apagado del menú Inicio)
    c.send("su - tester -c 'bpower poweroff; echo bpower-rc=$?'\n")
    t0 = time.time(); end = t0 + 180
    while time.time() < end and p.poll() is None:
        try: c.read()
        except Exception: break
    off = p.poll() is not None
    if not off: print(c.buf[-1500:]); p.kill()
    print("apagado con bpower:", off, f"en {time.time() - t0:.0f} s")
    print(c.buf[-1200:])
    ok = who[0].startswith("tester") and who[1] == "1" and gre == ("1", "0") and "tester" in who2[0] and off
    print("DM_OK" if ok else "DM_FAIL")
    if not ok: sys.exit(1)

def local_repo():
    """Sirve el repositorio de compilación con bpm-server (solo lectura) y devuelve la orden que apunta la VM a él:
    las pruebas no tocan el servidor de producción"""
    import atexit
    with socket.socket() as t: t.bind(("127.0.0.1", 0)); port = t.getsockname()[1]
    r = subprocess.Popen(["/root/lfs/buzzos/target/x86_64-unknown-linux-musl/release/bpm-server", "--dir", "/mnt/lfs/var/lib/bpm/repo",
                          "--listen", f"127.0.0.1:{port}", "--trusted-keys", "/mnt/lfs/etc/bpm/keys"], stderr=open(f"{W}/bpm-server.log", "w"))
    atexit.register(r.kill)
    return (f"grep '^url' /etc/bpm.conf; ! grep -q file:// /etc/bpm.conf && ! ls -d /var/lib/bpm/repo 2>/dev/null && "
            f"echo tester | sudo -S -p '' sed -i 's|^url = .*|url = \"http://10.0.2.2:{port}/core\"|' /etc/bpm.conf")

def upgrade_core():
    """Actualización completa de un equipo instalado: kernel, glibc y OpenSSL; reinicio con el kernel nuevo y vuelta al anterior. BIOS y UEFI.
    El repositorio de prueba lleva los mismos programas con revisión 90 y un kernel distinto (BUZZ_KNEW: .bpk con otro «uname -r»)"""
    import atexit, glob, shutil
    bpm = "/root/lfs/buzzos/target/x86_64-unknown-linux-musl/release/bpm"; rec = "/root/lfs/buzzos/recipes"
    repo = f"{W}/repo"; shutil.rmtree(repo, ignore_errors=True); os.makedirs(repo)
    src = {"linux": os.environ["BUZZ_KNEW"]} | {n: glob.glob(f"/mnt/lfs/var/lib/bpm/repo/core/{n}-[0-9]*.bpk")[-1] for n in ("glibc", "openssl")}
    for n, f in src.items():
        d = f"{W}/pk"; shutil.rmtree(d, ignore_errors=True); os.makedirs(d)
        subprocess.run(["tar", "--zstd", "-xpf", f, "-C", d], check=True); shutil.rmtree(f"{d}/.BPKG")
        os.makedirs(f"{d}/usr/share/prueba", exist_ok=True); open(f"{d}/usr/share/prueba/{n}", "w").write("r90\n")
        ver = re.search(r"-([0-9][^-]*)-\d+-x86_64", f).group(1)
        subprocess.run([bpm, "pack", d, "--name", n, "--version", f"{ver}-90", "--replaces", "buzzos-base", "-o", repo] + (["--script", f"{rec}/linux/linux.install"] if n == "linux" else []), check=True, stdout=subprocess.DEVNULL)
    subprocess.run([bpm, "repo-index", repo, "--name", "core"], check=True, stdout=subprocess.DEVNULL)
    with socket.socket() as t: t.bind(("127.0.0.1", 0)); port = t.getsockname()[1]
    r = subprocess.Popen([sys.executable, "-m", "http.server", str(port), "--bind", "127.0.0.1", "-d", repo], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); atexit.register(r.kill)
    bad = []
    for fw in os.environ.get("BUZZ_FWS", "bios,uefi").split(","):
        disk = f"{W}/up-{fw}.qcow2"; subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", "-F", "qcow2", "-b", DISK, disk], check=True)
        extra = ["-drive", f"file={disk},if=virtio,format=qcow2"]
        if fw == "uefi":
            vars_ = f"{W}/OVMF_VARS.fd"; subprocess.run(["cp", "/usr/share/OVMF/OVMF_VARS_4M.fd", vars_])
            extra += ["-drive", "if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd", "-drive", f"if=pflash,format=raw,file={vars_}"]
        p, sk = qemu(extra, f"{W}/serial.sock", f"{W}/mon.sock"); c = Console(sk, f"upgrade-{fw}.log"); mon = f"{W}/mon.sock"
        def login():
            c.expect(r"prueba login:", 150); c.send("tester\n"); c.expect(r"[Pp]assword:", 30); c.send("tester\n"); c.expect(r"\$ $", 60)
            c.send("export TERM=dumb PS1='$ '; su_() { echo tester | sudo -S -p '' \"$@\"; }\n"); c.expect(r"\$ $", 10)
        def run(name, cmd, t=60):
            c.buf = ""; c.send(cmd + "; echo FIN-$?\n"); m = c.expect(r"(?s)(.*)FIN-(\d+)", t)
            print(f"--- {fw} {name} -> {m.group(2)}\n{re.sub(chr(27) + r'[^a-zA-Z]*[a-zA-Z]', '', m.group(1))[-900:]}")
            if m.group(2) != "0": bad.append(f"{fw}:{name}")
            return m.group(1)
        try:
            login(); old = re.search(r"K=(\d\S+)", run("antes", "echo K=$(uname -r); bpm list | grep -E 'linux |glibc|openssl'")).group(1)
            run("red", "time (for i in $(seq 60); do getent hosts www.kernel.org && break; sleep 1; done); getent hosts www.kernel.org; ip -4 -br addr", 90)
            run("repo", f"printf '[[repo]]\\nname = \"core\"\\nurl = \"http://10.0.2.2:{port}\"\\nsigned = false\\n' > /tmp/c && su_ cp /tmp/c /etc/bpm.conf && su_ bpm update 2>&1 | grep actualizado")
            run("menu-30s", "su_ sed -i 's/^set timeout=.*/set timeout=30/' /boot/grub/grub.cfg; echo 30 > /tmp/t; su_ cp /tmp/t /etc/buzzboot/timeout")
            run("upgrade", "su_ bpm upgrade -y", 180)
            run("dueños", "[ $(cat /usr/share/prueba/* | grep -c r90) = 3 ] && [ $(ls /boot/vmlinuz-* | wc -l) = 2 ] && bpm owns /usr/lib/libc.so.6 | grep glibc && bpm owns /usr/lib/libssl.so* 2>/dev/null | grep openssl; su_ cat /boot/grub/kernels.cfg; ls /boot /usr/lib/modules; su_ ls /boot/efi/EFI/BuzzOS")
            run("no-se-quita", "! su_ bpm remove glibc && ! su_ bpm remove linux")
            run("sigue-vivo", "su_ bpm check | tail -3; openssl version && python3 -c 'import ssl; print(ssl.OPENSSL_VERSION)' && curl -fsS -o /dev/null https://www.kernel.org/ && sudo -V | head -1")
            for step, prefer_old in (("kernel-nuevo", False), ("kernel-anterior", True)):
                c.buf = ""; c.send("sync; su_ reboot\n"); t0 = time.time()
                while time.time() - t0 < 8: c.read()
                for i in range(60):   # hasta que el menú (fondo azul, texto blanco) esté en pantalla
                    monitor(mon, f"screendump {W}/menu-{fw}-{step}.ppm"); c.read(); d = open(f"{W}/menu-{fw}-{step}.ppm", "rb").read()
                    w, h = map(int, d.split(b"\n", 3)[1].split()); px = d[-w * h * 3:]; corner = px[(w * 5 + 5) * 3:][:3]
                    if corner[2] > corner[0] + 40 and px.count(b"\xff\xff\xff") > 300:
                        print(f"menú a los {time.time() - t0:.0f} s")
                        if time.time() - t0 > 40: bad.append(f"{fw}:{step}-menu-lento")
                        break
                else: bad.append(f"{fw}:{step}-sin-menu")
                subprocess.run(["convert", f"{W}/menu-{fw}-{step}.ppm", f"{W}/menu-{fw}-{step}.png"])
                for k in (["down"] if prefer_old else []) + ["ret"]: monitor(mon, f"sendkey {k}")
                login()
                if not prefer_old and os.environ.get("BUZZ_KCHECK"):   # kernel al estilo CachyOS: BORE, sched_ext, BBR, THP
                    run("cachy", "uname -r; cat /sys/kernel/sched_ext/state && test -e /proc/sys/kernel/sched_bore && grep -q bbr /proc/sys/net/ipv4/tcp_congestion_control && grep -q '\\[always\\]' /sys/kernel/mm/transparent_hugepage/enabled && zcat /proc/config.gz 2>/dev/null | grep -E 'CC_IS_CLANG|LTO_CLANG_THIN|HZ=' ; cat /proc/sys/kernel/sched_bore /proc/sys/net/ipv4/tcp_congestion_control")
                run(step, f"uname -r; [ $(uname -r) {'=' if prefer_old else '!='} {old} ] && su_ modprobe i915 && lsmod | grep -w ^i915 && for i in $(seq 20); do curl -fsS -m 5 -o /dev/null https://www.kernel.org/ && break; sleep 1; done; curl -fsS -m 8 -o /dev/null https://www.kernel.org/")
        except (TimeoutError, AttributeError) as e: print(f"--- {fw}: {e}"); bad.append(fw)
        p.kill(); p.wait(); os.remove(disk)
    shutil.rmtree(repo); shutil.rmtree(f"{W}/pk", ignore_errors=True)
    print("UPGRADE_OK" if not bad else f"UPGRADE_FAIL {bad}")
    if bad: sys.exit(1)

def undo():
    """Volver atrás: deshacer con el sistema en marcha y, desde el menú de arranque, una actualización que deja el sistema sin glibc (corte de luz incluido)"""
    import atexit, glob, shutil
    bpm = "/root/lfs/buzzos/target/x86_64-unknown-linux-musl/release/bpm"; fw = os.environ.get("BUZZ_FWS", "bios")
    repo = f"{W}/repo"; shutil.rmtree(repo, ignore_errors=True); os.makedirs(repo)
    def pack(name, ver, files, *extra):
        d = f"{W}/pk"; shutil.rmtree(d, ignore_errors=True)
        for f, data in files.items(): os.makedirs(os.path.dirname(f"{d}/{f}"), exist_ok=True); open(f"{d}/{f}", "w").write(data); os.chmod(f"{d}/{f}", 0o755)
        subprocess.run([bpm, "pack", d, "--name", name, "--version", ver, "-o", repo, *extra], check=True, stdout=subprocess.DEVNULL)
    pack("pruebilla", "1-1", {"usr/bin/pruebilla": "#!/bin/sh\necho uno\n"})
    pack("glibc", "99-1", {"usr/lib/libc.so.6": "rota", "usr/lib/ld-linux-x86-64.so.2": "rota", "usr/share/prueba/glibc": "r99"}, "--replaces", "buzzos-base")
    pack("nano", "99-1", {"usr/bin/nano": "#!/bin/sh\necho noventa y nueve\n"})
    subprocess.run([bpm, "repo-index", repo, "--name", "core"], check=True, stdout=subprocess.DEVNULL)
    with socket.socket() as t: t.bind(("127.0.0.1", 0)); port = t.getsockname()[1]
    r = subprocess.Popen([sys.executable, "-m", "http.server", str(port), "--bind", "127.0.0.1", "-d", repo], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); atexit.register(r.kill)
    extra = ["-drive", f"file={DISK},if=virtio,format=qcow2"]
    if fw == "uefi":
        vars_ = f"{W}/OVMF_VARS.fd"; subprocess.run(["cp", "/usr/share/OVMF/OVMF_VARS_4M.fd", vars_])
        extra += ["-drive", "if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd", "-drive", f"if=pflash,format=raw,file={vars_}"]
    p, sk = qemu(extra, f"{W}/serial.sock", f"{W}/mon.sock"); atexit.register(p.kill); c = Console(sk, f"undo-{fw}.log"); mon = f"{W}/mon.sock"; bad = []
    def shot(n): monitor(mon, f"screendump {W}/{n}.ppm"); time.sleep(.4); subprocess.run(["convert", f"{W}/{n}.ppm", f"{W}/{n}.png"]); return open(f"{W}/{n}.ppm", "rb").read()
    def login():
        c.expect(r"prueba login:", 150); c.send("tester\n"); c.expect(r"[Pp]assword:", 30); c.send("tester\n"); c.expect(r"\$ $", 60)
        c.send("export TERM=dumb PS1='$ '; su_() { echo tester | sudo -S -p '' \"$@\"; }\n"); c.expect(r"\$ $", 10)
    def run(name, cmd, t=60):
        c.buf = ""; c.send(cmd + "; echo FIN-$?\n"); m = c.expect(r"(?s)(.*)FIN-(\d+)", t)
        print(f"--- {fw} {name} -> {m.group(2)}\n{re.sub(chr(27) + r'[^a-zA-Z]*[a-zA-Z]', '', m.group(1))[-1500:]}")
        if m.group(2) != "0": bad.append(name)
        return m.group(1)
    def menu(n, downs):
        """espera al menú de arranque y elige la entrada número `downs`"""
        time.sleep(3)
        for i in range(60):
            d = shot(n); w, h = map(int, d.split(b"\n", 3)[1].split()); px = d[-w * h * 3:]; corner = px[(w * 5 + 5) * 3:][:3]
            if corner[2] > corner[0] + 40 and px.count(b"\xff\xff\xff") > 300: break
            c.read()
        else: bad.append(n)
        for k in ["down"] * downs: monitor(mon, f"sendkey {k}"); time.sleep(.3)
        shot(n); monitor(mon, "sendkey ret")
    # todo lo del sistema: ruta, tamaño, permisos, dueño y destino del enlace; y el contenido de lo que se va a cambiar
    S = "su_ find /usr /etc /boot /var/lib/bpm/local -xdev ! -path /etc/ld.so.cache ! -path /etc/resolv.conf ! -path '/boot/grub*' ! -path '*.pyc' ! -name __pycache__ \\( -type d -printf '%p %m %u %g\\n' -o -printf '%p %s %m %u %g %l\\n' \\) | sort > /home/tester/{0}; su_ sh -c 'sha256sum /usr/lib/libc.so.6 /usr/lib/ld-linux-x86-64.so.2 /usr/bin/nano /var/lib/bpm/local/*/files' >> /home/tester/{0}; wc -l /home/tester/{0}"
    login()
    run("repo", f"for i in $(seq 60); do ip -4 route | grep -q default && break; sleep 1; done; printf '[[repo]]\\nname = \"core\"\\nurl = \"http://10.0.2.2:{port}\"\\nsigned = false\\n' > /tmp/c && su_ cp /tmp/c /etc/bpm.conf && su_ rm -f /var/lib/bpm/sync/*; su_ bpm update 2>&1 | grep actualizado; su_ sed -i 's/^set timeout=.*/set timeout=20/' /boot/grub/grub.cfg; echo 20 > /tmp/t; su_ cp /tmp/t /etc/buzzboot/timeout", 90)
    run("estado", S.format("antes"), 60)
    run("instalar", "su_ bpm install -y pruebilla && pruebilla && su_ bpm history && cat /var/lib/bpm/undo.titulo")
    run("deshacer-vivo", "su_ bpm rollback -y; [ ! -e /usr/bin/pruebilla ] && ! bpm list | grep pruebilla && su_ bpm history && [ ! -e /var/lib/bpm/undo.titulo ]")
    run("igual-1", S.format("vuelta") + "; diff ~/antes ~/vuelta", 60)
    run("quitar", "su_ bpm remove zip && [ ! -e /usr/bin/zip ] && su_ bpm rollback -y && zip -v | head -2"); run("igual-2", S.format("vuelta") + "; diff ~/antes ~/vuelta", 60)
    run("candado", "echo 999999 > /tmp/l; su_ cp /tmp/l /var/lib/bpm/db.lck; su_ bpm install -y pruebilla"); run("estado-2", S.format("antes2"), 60)
    conf = run("menus", "su_ cat /boot/efi/EFI/BuzzOS/buzzboot.conf; echo N=$(su_ grep -c ^title /boot/efi/EFI/BuzzOS/buzzboot.conf) G=$(su_ grep -c ^menuentry /boot/grub/kernels.cfg); su_ grep -q rescue /boot/grub/kernels.cfg")
    n = int(re.search(r"N=(\d+)" if fw == "uefi" else r"G=(\d+)", re.sub(r"N=\$.*", "", conf)).group(1)) - 1
    c.buf = ""; c.send("su_ bpm upgrade -y; echo YA\n"); c.expect(r"(?s)glibc.*\nYA", 90); print("--- actualización que lo rompe\n" + c.buf[-900:]); c.buf = ""
    c.send("/usr/bin/ls /; echo ROTO=$?\n"); c.expect(r"ROTO=(12[67])", 20); print("ls ya no funciona"); time.sleep(1)
    monitor(mon, "system_reset"); c.buf = ""; menu("u1-menu", 0)
    time.sleep(12); c.read(); shot("u2-panico"); print("arranque normal:", "ARRANCA (mal)" if "login:" in c.buf else "no llega a iniciar, como se esperaba"); bad.extend(["arranca-roto"] if "login:" in c.buf else [])
    monitor(mon, "system_reset"); menu("u3-menu-deshacer", n); time.sleep(9); shot("u4-rescate"); monitor(mon, "sendkey ret"); time.sleep(2.5); shot("u5-hecho"); c.buf = ""
    login(); run("recuperado", "nano --version | head -1; bpm list | grep -E '^(glibc|nano) '; [ ! -e /usr/share/prueba ] && [ $(pruebilla) = uno ] && su_ bpm history && su_ bpm check | tail -1")
    run("igual-3", S.format("vuelta") + "; diff ~/antes2 ~/vuelta", 60); run("menu-al-dia", "su_ grep Deshacer /boot/grub/kernels.cfg && su_ grep 'Deshacer.*pruebilla' /boot/efi/EFI/BuzzOS/buzzboot.conf")
    run("menu-limpio", "su_ bpm rollback -y >/dev/null; ! su_ grep -i rescue /boot/grub/kernels.cfg /boot/efi/EFI/BuzzOS/buzzboot.conf")
    p.kill(); shutil.rmtree(repo); shutil.rmtree(f"{W}/pk", ignore_errors=True); print("UNDO_OK" if not bad else f"UNDO_FAIL {bad}")
    if bad: sys.exit(1)

def minima():
    """Instalación mínima recién hecha: sin escritorio, pero con cortafuegos, hora, red y el gestor de paquetes"""
    p, run, shot, click, key = desk("minima.log")
    run("preparar", "for i in $(seq 60); do ip -4 route | grep -q default && break; sleep 1; done; export PS1='$ '; su_() { echo tester | sudo -S -p '' \"$@\"; }; bpm list | sed 's/\\x1b\\[[0-9;]*m//g' | awk '{print $1}' | tr '\\n' ' '", 90)
    run("sin-escritorio", "! bpm list | grep -E 'mesa|buzz-(shell|apps|desktop)|craft|brave|binstall'")
    run("cortafuegos", "su_ bfw status | grep ': activo'; pgrep -a bfw && su_ nft list table inet buzzos | grep -c queue | grep -x 4 && for i in $(seq 40); do btime status && break; sleep 1; done; btime status", 60)
    run("red", "curl -fsS -m 12 -o /dev/null https://www.kernel.org/ && su_ bpm update 2>&1 | grep actualizado; su_ bpm check | tail -1 | grep presentes")
    p.kill(); print("MINIMA_OK" if not run.bad else f"MINIMA_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def wine():
    """Programas de Windows: instala Wine, abre instaladores de verdad, menú Inicio, iconos, escritorio, sonido, red y cierre"""
    import atexit
    with socket.socket() as t: t.bind(("127.0.0.1", 0)); port = t.getsockname()[1]
    r = subprocess.Popen([sys.executable, "-m", "http.server", str(port), "--bind", "127.0.0.1", "-d", f"{W}/web"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); atexit.register(r.kill)
    p, run, shot, click, key = desk("wine.log")
    u = f"http://10.0.2.2:{port}"
    run("bajar", f"export PS1='$ ' XDG_CURRENT_DESKTOP=BuzzOS; su_() {{ echo tester | sudo -S -p '' \"$@\"; }}; for i in $(seq 60); do ip -4 route | grep -q default && break; sleep 1; done; mkdir -p ~/Descargas; cd ~/Descargas; curl -fsS {u}/lista | while read f; do curl -fsSO {u}/$f || echo FALTA $f; done; ls; df -h / | tail -1", 200)
    run("sin-wine", "(xdg-open ~/Descargas/7z2606.exe >/tmp/w0.log 2>&1 &); sleep 4; pgrep -x buzz-wine"); shot("w0-falta"); run("cerrar0", "pkill -x buzz-wine; sleep 1; true")
    run("instalar", "t=$(date +%s); su_ bpm install -y --no-deps ~/Descargas/*.bpk 2>&1 | tail -3; echo $(( $(date +%s) - t )) s; rm ~/Descargas/*.bpk; wine --version; df -h / | tail -1", 300)
    run("pregunta", "(xdg-open ~/Descargas/npp.exe >/tmp/w1.log 2>&1 &); sleep 4; pgrep -x buzz-wine; ! test -e ~/.wine"); shot("w1-pregunta")
    click(*map(int, os.environ.get("BUZZ_YES", "766,508").split(","))); time.sleep(3); shot("w2-preparando")
    run("preparado", "t=$(date +%s); for i in $(seq 150); do pgrep -f 'npp.exe' >/dev/null && test -e ~/.wine/system.reg && ! pgrep -f wineboot >/dev/null && break; sleep 1; done; echo $(( $(date +%s) - t )) s; sleep 6; du -sh ~/.wine; tail -5 ~/.local/share/buzz-wine/ultimo.log | cut -c1-200", 220); shot("w3-npp-instalador")
    run("npp-cerrar", "wineserver -k; sleep 2; cd ~/Descargas; WINEDEBUG=-all timeout 100 wine npp.exe /S; WINEDEBUG=-all timeout 90 wine msiexec /qn /i 7z2606-x64.msi; WINEDEBUG=-all timeout 60 wine 7z2606.exe /S; sleep 6; find ~/.local/share/applications/wine ~/Escritorio -name '*.desktop'; find ~/.local/share/applications/wine -name 'Notepad*.desktop' -exec cat {} +; ls ~/.local/share/icons/hicolor/*/apps | head -20", 260)
    time.sleep(3); key("meta_l"); time.sleep(1.5)
    for ch in "notepad": key(ch)
    time.sleep(1); shot("w4-inicio"); key("ret"); run("npp", "for i in $(seq 30); do pgrep -f 'notepad++.exe' >/dev/null && break; sleep 1; done; sleep 6; pgrep -af 'notepad\\+\\+.exe' | head -2; cat /proc/$(pgrep -f 'notepad\\+\\+.exe' | head -1)/status | grep VmRSS", 60)
    for ch in "hola": key(ch)
    shot("w5-npp"); run("cerrar-npp", "wineserver -k; sleep 2; ! pgrep -x wineserver")
    run("7z32", "(wine 'C:\\Program Files (x86)\\7-Zip\\7zFM.exe' >/tmp/w7.log 2>&1 &); sleep 7; pgrep -f 7zFM.exe | head -1"); shot("w6-7zip")
    run("msi", "ls ~/.wine/drive_c/'Program Files'/7-Zip/7zFM.exe ~/.wine/drive_c/'Program Files (x86)'/7-Zip/7zFM.exe")
    run("app", "(buzz-wine >/tmp/w8.log 2>&1 &); sleep 5; pgrep -x buzz-wine"); shot("w7-app"); run("app-cerrar", "pkill -x buzz-wine; wineserver -k; sleep 1; true")
    run("propio", "cd ~/Descargas; timeout 60 wine prueba64.exe 2>/tmp/p64; timeout 60 wine prueba32.exe 2>/tmp/p32; timeout 60 wine net.exe 2>/tmp/pn | tail -3; su_ bfw conexiones 2>/dev/null | grep -i wine | head -3; tail -3 /tmp/p64 /tmp/p32 | cut -c1-200", 200)
    run("grafico", "(timeout 40 wine gl.exe >/tmp/gl.log 2>&1 &); sleep 8; head -3 /tmp/gl.log"); shot("w8-opengl"); run("fin", "wineserver -k; sleep 1; ! dmesg 2>/dev/null | grep -iE 'segfault.*(buzz|wine)'; pgrep -x buzz-shell")
    p.kill(); print("WINE_OK" if not run.bad else f"WINE_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def wine2():
    """Desarrollo: por qué se corta un programa Wayland"""
    p, run, shot, click, key = desk("wl.log")
    run("wl", "export PS1='$ '; (WAYLAND_DEBUG=1 timeout 12 brave-browser about:blank >/tmp/b.log 2>&1); grep -aE 'wl_display#1.error|icon|constraint|relative|rota' /tmp/b.log | cut -c1-230 | tail -25; echo ==; grep -a '^\\[' /tmp/b.log | tail -6 | cut -c1-200; tail -4 $XDG_RUNTIME_DIR/buzz-shell.log | cut -c1-300", 40, must=False)
    p.kill(); print("DBG_OK")

def nvidia():
    """Tesla P4 real pasada a la máquina virtual, con los paquetes: nvdriver, nvidia-cuda, llama-cpp y su motor CUDA"""
    global qemu
    plain = qemu
    gpu = ["-device", "vfio-pci,host=" + os.environ["BUZZ_GPU"]] if os.environ.get("BUZZ_GPU") else []
    def qemu(extra, a, b): return plain(extra + gpu + ["-drive", f"file={os.environ['BUZZ_KIT']},if=virtio,format=raw,readonly=on"], a, b)
    p, run, shot, click, key = desk("nvidia.log"); qemu = plain
    run("instalar", "export PS1='$ '; su_() { echo tester | sudo -S -p '' \"$@\"; }; su_ mkdir -p /kit; su_ mount -o ro /dev/vdb /kit; su_ bpm install -y --no-deps /kit/*.bpk 2>&1 | tail -12; ls -la /usr/lib/firmware/nvidia-rs/*/; su_ bpm check | tail -1; df -h / | tail -1", 240)
    run("cpu", "llama-bench --version 2>&1 | head -3; llama-bench -m /kit/mini.gguf -ngl 0 -p 32 -n 16 -r 1 2>&1 | tail -6", 120)
    run("servicio", "su_ bsvc start nvdriver; r=$?; su_ dmesg | grep -iE 'nvidia|nv_rs|BUG|Oops|WARN' | cut -c1-180 | tail -25; ls -la /dev/nvidia*; ls /var/lib/nvdriver; (exit $r)", 120)
    if gpu and not run.bad:
        run("smi", "timeout 60 nvidia-smi", 80)
        run("cuda", "timeout 100 python3 /kit/cuda.py && timeout 100 python3 /kit/cuda.py", 220)
        run("llama", "timeout 170 llama-bench -m /kit/mini.gguf -ngl 99 -p 256 -n 64 -r 2 2>&1 | tee /tmp/l | tail -8; nvidia-smi --query-gpu=temperature.gpu,power.draw,memory.used --format=csv; grep CUDA /tmp/l", 200)
        run("respuesta", "timeout 100 llama-cli -m /kit/mini.gguf -ngl 99 -n 24 --temp 0 -st -p 'What is the capital of France?' 2>/dev/null </dev/null >/tmp/r; sed 's/\\x1b\\[[0-9;]*m//g' /tmp/r | grep -a 'Paris\\|t/s'", 120)
        run("registro", "su_ dmesg | grep -iE 'nvidia|nv_rs|BUG:|Oops|Xid|timeout' | cut -c1-200 | tail -20; ! su_ dmesg | grep -E 'BUG:|Oops|general protection'")
        run("parar", "su_ bsvc stop nvdriver && ! test -e /dev/nvidia-uvm && su_ bsvc start nvdriver && timeout 100 python3 /kit/cuda.py", 260)
        run("sync", "sync"); run.console.send("su_ reboot\n"); time.sleep(8); run.login()
        run("reinicio", "grep nvidia_rs /proc/modules; timeout 100 python3 /kit/cuda.py || { echo tester | sudo -S -p '' mount -o ro /dev/vdb /kit; timeout 100 python3 /kit/cuda.py; }", 220)
        run("descargar", "echo tester | sudo -S -p '' bpm remove nvdriver; ! test -e /etc/rc.d/init.d/nvdriver && ! test -e /lib/firmware/nvidia-rs", 90)
    run.console.send("echo tester | sudo -S -p '' poweroff\n")
    try: p.wait(40)
    except subprocess.TimeoutExpired: p.kill()
    print("NVIDIA_OK" if not run.bad else f"NVIDIA_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def repocuda():
    """Desde el repositorio: «bpm install llama-cpp-cuda nvdriver» trae lo que necesita y el equipo sin tarjeta arranca igual"""
    import atexit
    with socket.socket() as t: t.bind(("127.0.0.1", 0)); port = t.getsockname()[1]
    r = subprocess.Popen([sys.executable, "-m", "http.server", str(port), "--bind", "127.0.0.1", "-d", f"{W}/repo"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); atexit.register(r.kill)
    p, run, shot, click, key = desk("repocuda.log")
    run("instalar", f"export PS1='$ '; su_() {{ echo tester | sudo -S -p '' \"$@\"; }}; for i in $(seq 60); do ip -4 route | grep -q default && break; sleep 1; done; su_ sed -i 's#https://bpk.buzzster.xyz#http://10.0.2.2:{port}#' /etc/bpm.conf; su_ bpm update | tail -2; su_ bpm install -y llama-cpp-cuda nvdriver 2>&1 | tail -14; ls -la /lib/firmware/nvidia-rs/580.178.04/gp10x.fw && bpm list | grep -E 'nvidia-cuda|nvdriver|llama'", 300)
    run("sync", "sync"); run.console.send("su_ reboot\n"); time.sleep(8); run.login()
    run("reinicio", "pgrep -x buzz-shell && ! grep nvidia_rs /proc/modules && llama-cli --version 2>&1 | tail -2 && echo tester | sudo -S -p '' bpm check | tail -1 | grep presentes")
    run("quitar", "echo tester | sudo -S -p '' bpm remove llama-cpp-cuda nvdriver nvidia-cuda llama-cpp; ! bpm list | grep -E 'nvidia-cuda|nvdriver|llama'", 90)
    p.kill(); print("REPOCUDA_OK" if not run.bad else f"REPOCUDA_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def vaapi():
    """Vídeo por hardware sin la Intel (la máquina virtual no la tiene): todo sigue por procesador; y el vigilante de temperatura con un termómetro simulado"""
    p, run, shot, click, key = desk("vaapi.log")
    run("piezas", "export PS1='$ '; su_() { echo tester | sudo -S -p '' \"$@\"; }; su_ sh -c 'ls /root/*.bpk && bpm install -y --no-deps /root/*.bpk' 2>&1 | tail -9; ffmpeg -hide_banner -hwaccels | grep vaapi; mpv --hwdec=help | grep -m2 vaapi; vainfo --display drm 2>&1 | tail -3; nm -D /usr/lib/dri/i965_drv_video.so | grep vaDriverInit; ! ldd /usr/lib/dri/i965_drv_video.so /usr/bin/ffmpeg /usr/bin/mpv /usr/bin/vainfo | grep 'not found'")
    run("crear", "cd ~/Vídeos; ffmpeg -hide_banner -loglevel error -y -f lavfi -i testsrc2=s=1280x720:r=30 -t 30 -c:v libx264 -preset ultrafast -pix_fmt yuv420p p.mp4; ls -la p.mp4; timeout 30 mpv --vo=null --ao=null --hwdec=vaapi-copy --length=2 p.mp4 2>&1 | tail -4", 90)
    run("app", "(buzz-video ~/Vídeos/p.mp4 >/tmp/v.log 2>&1 &); sleep 6; pgrep -x buzz-video; tail -3 /tmp/v.log"); shot("va1-video"); run("app2", "ps -o pcpu= -C buzz-video; pkill -x buzz-video")
    run("brave-opciones", "mkdir -p ~/.config; printf '# nota\\n--enable-features=Prueba\\n' > ~/.config/brave-flags.conf; (brave-browser about:blank >/tmp/b.log 2>&1 &); sleep 8; tr '\\0' ' ' < /proc/$(pgrep -o -x brave)/cmdline | grep -- '--enable-features=Prueba'; pkill -x brave; rm ~/.config/brave-flags.conf")
    run("vigila", "echo 50 > /tmp/t; (sleep 300 9</tmp/t &) ; su_ sh -c 'echo CADA=1 > /etc/nvdriver/vigila.conf; TEMP_FILE=/tmp/t DEV=/tmp/t$ setsid /usr/lib/nvdriver/vigila >/tmp/vg.log 2>&1 &'; sleep 3; pgrep -x vigila; pgrep -f 'sleep 300'; echo 86 > /tmp/t; sleep 3; pgrep -f 'sleep 300'"); shot("va2-aviso")
    run("vigila2", "echo 91 > /tmp/t; sleep 8; ! pgrep -f '[s]leep 300'; cat /tmp/vg.log"); shot("va3-limite"); run("vigila3", "su_ pkill -x vigila; su_ bsvc start nvdriver; sleep 6; ! pgrep -ax vigila"); run("servicio", "sed -e 's/^loaded() .*/loaded() { true; }/' -e 's#/usr/lib/nvdriver/bind_dev_nodes.sh#true#' -e 's/rmmod nvidia_rs/true/' /etc/rc.d/init.d/nvdriver > /tmp/nvi; su_ rm -f /tmp/t; su_ sh /tmp/nvi start; sleep 1; a=$(cat /run/nvdriver-vigila.pid); cat /proc/$a/comm | grep vigila; su_ sh /tmp/nvi start; sleep 4; b=$(cat /run/nvdriver-vigila.pid); echo $a $b; [ $a != $b ] && ! test -d /proc/$a && test -d /proc/$b && su_ sh /tmp/nvi stop; sleep 4; ! pgrep -ax vigila"); shot("va4-ciego")
    p.kill(); print("VAAPI_OK" if not run.bad else f"VAAPI_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def claves():
    """Claves SSH propias: un equipo nuevo las crea al arrancar sshd; uno instalado con una ISO antigua (BUZZ_VIEJO=1) cambia las repetidas al actualizar"""
    p, run, shot, click, key = desk("claves.log"); viejo = os.environ.get("BUZZ_VIEJO")
    run("inicio", "export PS1='$ '; su_() { echo tester | sudo -S -p '' \"$@\"; }; ls /etc/ssh; bpm list | grep openssh")
    if viejo:
        run("antes", "cat /etc/ssh/*.pub | md5sum > /tmp/a; sha256sum /etc/ssh/ssh_host_ed25519_key.pub | grep ^4fe0615e")
        run("actualizar", "su_ sh -c 'bpm install -y --no-deps /root/openssh*.bpk' 2>&1 | tail -3; cat /etc/ssh/*.pub | md5sum > /tmp/b; ! cmp /tmp/a /tmp/b && test $(ls /etc/ssh/ssh_host_*_key | wc -l) = 4")
        run("otra-vez", "su_ sh -c 'bpm install -y --no-deps /root/openssh*.bpk' >/dev/null 2>&1; cat /etc/ssh/*.pub | md5sum | cmp - /tmp/b")
    else: run("sin-claves", "! ls /etc/ssh/ssh_host_* 2>/dev/null")
    run("arrancar", "su_ bsvc start sshd; sleep 2; cat /etc/ssh/*.pub | md5sum > /tmp/c; ssh-keyscan -t ed25519 127.0.0.1 2>/dev/null | cut -c1-60 | grep ssh-ed25519; ! sha256sum /etc/ssh/ssh_host_ed25519_key.pub | grep ^4fe0615e")
    run("reiniciar", "su_ bsvc restart sshd; sleep 2; cat /etc/ssh/*.pub | md5sum | cmp - /tmp/c; su_ bpm check | tail -1 | grep presentes")
    p.kill(); print("CLAVES_OK" if not run.bad else f"CLAVES_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def pantallas():
    """Dos tarjetas gráficas con una pantalla cada una: ampliar, duplicar, pasar ventanas, quitar y poner pantallas, y arrancar con la tarjeta principal sin monitor"""
    global qemu
    plain = qemu
    def qemu(extra, a, b): return plain(extra + ["-device", "bochs-display,id=dos,xres=1024,yres=768", "-device", "usb-mouse"], a, b)
    p, run, shot, click, key = desk("pantallas.log"); qemu = plain
    mon = f"{W}/mon.sock"
    def shot2(n): shot(n + "-1"); monitor(mon, f"screendump {W}/{n}-2.ppm dos"); subprocess.run(["convert", f"{W}/{n}-2.ppm", f"{W}/{n}-2.png"])
    def rel(dx, dy, n=1):
        for _ in range(n): monitor_fast(mon, f"mouse_move {dx} {dy}")
    sc = "sc() { python3 -c \"import socket,sys,os; s=socket.socket(1); s.connect(os.environ['XDG_RUNTIME_DIR']+'/buzz-shell.sock'); s.send((' '.join(sys.argv[1:])+chr(10)).encode()); print(s.makefile().readline().strip())\" \"$@\"; }; "
    run("dos", sc + "export PS1='$ '; su_() { echo tester | sudo -S -p '' \"$@\"; }; ls -d /sys/class/drm/card?-*; cat /sys/class/drm/card?-*/status; sc outputs | tr '|' '\\n' | cut -c1-90; sc outputs | tr '|' '\\n' | grep -c 'current=[0-9]' | grep -x 2; cat /var/log/buzz-dm.log ~/.cache/buzz-shell.log 2>/dev/null | grep -iE 'tarjeta|pantalla|compone' | tail")
    shot2("p0"); run("ventana", "(buzz-files >/tmp/f.log 2>&1 &); sleep 4; pgrep -x buzz-files"); shot2("p1-archivos")
    key("shift-meta_l-right"); time.sleep(1); shot2("p2-pasada"); key("meta_l-up"); time.sleep(1.5); shot2("p3-maximizada"); key("meta_l-down")
    click.move(1270, 300); rel(120, 0, 3); time.sleep(0.5); shot2("p4-puntero")
    run("ajustes", "(buzz-settings --page display >/tmp/s.log 2>&1 &); sleep 4; pgrep -x buzz-settings"); shot2("p5-ajustes")
    run("duplicar", "sc screen layout mirror; sleep 2; sc outputs | tr '|' '\\n' | cut -c1-60; [ $(sc outputs | tr '|' '\\n' | grep -o 'current=[^ ]*x[0-9]*' | sort -u | wc -l) = 1 ]"); shot2("p6-duplicado")
    run("una", "sc screen layout first; sleep 1; sc outputs | grep -c 'current=off'; sc screen layout second; sleep 1; sc outputs | cut -c1-40 | grep Virtual-2"); time.sleep(1); shot2("p7-segunda")
    run("arriba", "sc screen layout extend; sc screen side Virtual-2 above; sleep 1"); shot2("p8-encima"); key("meta_l-p"); time.sleep(1); shot2("p9-win-p"); key("esc")
    run("principal", "sc screen primary Virtual-2; sleep 1; sc outputs | cut -c1-30 | grep Virtual-2"); time.sleep(1); shot2("p10-principal"); run("deshacer", "sc screen reload; sc outputs | cut -c1-30 | grep Virtual-1")
    off = lambda n, v: f"f=$(ls -d /sys/class/drm/card?-Virtual-{n}); su_ sh -c \"echo {v} > $f/status; echo change > $(dirname $(readlink -f $f))/uevent\"; sleep 3; "
    run("quitar-principal", off(1, "off") + "sc outputs | cut -c1-40 | grep '^name=Virtual-2 current=[0-9]'; pgrep -x buzz-shell"); shot2("p11-sin-la-1")
    run("quitar-todas", off(2, "off") + "sc outputs; pgrep -x buzz-shell"); run("poner", off(1, "detect") + off(2, "detect") + "sc outputs | tr '|' '\\n' | grep -c 'current=[0-9]' | grep -x 2; pgrep -x buzz-files"); shot2("p12-de-vuelta")
    run("sin-monitor-en-la-principal", off(1, "off") + "a=$(pgrep -x buzz-shell); (setsid sh -c \"sleep 1; kill $a\" >/dev/null 2>&1 &); sleep 14; b=$(pgrep -x buzz-shell); echo $a '->' $b; [ -n \"$b\" ] && [ \"$a\" != \"$b\" ]", 60); shot2("p13-arranque-sin-monitor")
    run("enchufar-luego", off(1, "detect") + "true"); shot2("p14-enchufada"); run("fin", "pgrep -x buzz-shell; ! dmesg 2>/dev/null | grep -iE 'segfault|BUG:'")
    p.kill(); print("PANTALLAS_OK" if not run.bad else f"PANTALLAS_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def recien():
    """Recién instalado desde la ISO: versiones, servicios, repositorio en línea, cortafuegos por programa y que no queden restos de la compilación"""
    p, run, shot, click, key = desk("recien.log")
    run("preparar", "for i in $(seq 60); do ip -4 route | grep -q default && break; sleep 1; done; export PS1='$ '; su_() { echo tester | sudo -S -p '' \"$@\"; }; uname -r | grep -x 7.3.8-buzzos5", 90)
    run("servicios", "su_ bfw status; su_ nft list table inet buzzos | grep -c queue | grep -x 4; pgrep -a bfw; pgrep -af 'buzz-firewall --agent' && for i in $(seq 40); do btime status && break; sleep 1; done; cat /var/log/bfw.log; ! [ -s /var/log/bfw.log ]", 60)
    run("red", "curl -fsS -m 12 -o /dev/null https://www.kernel.org/ && sleep .5; su_ bfw conexiones | grep '/usr/bin/curl .*kernel.org'")
    run("bloquear", "badmin firewall app bloquear /usr/bin/curl; sleep .6; ! curl -fsS -m 5 -o /dev/null https://www.kernel.org/ && badmin firewall app olvidar /usr/bin/curl; sleep .6; curl -fsS -m 12 -o /dev/null https://www.kernel.org/")
    run("paquetes", "cat /etc/bpm.conf | grep bpk.buzzster; su_ bpm check | tail -1 | grep presentes; bpm list | wc -l; bpm list | grep -E 'bpm |buzz-installer'; ! bpm list | grep -E 'buzz-installer|bpm-server'; bpm history; su_ ls -A /var/lib/bpm /root; ! su_ ls /var/lib/bpm/repo 2>/dev/null")
    run("instalar", "su_ bpm update 2>&1 | tail -2; su_ bpm install -y tree 2>&1 | tail -2; tree --version && su_ bpm history && su_ bpm rollback -y 2>&1 | tail -2; [ ! -e /usr/bin/tree ]", 90)
    run("abrir", "export WAYLAND_DISPLAY=$(cd $XDG_RUNTIME_DIR; ls | grep -E '^wayland-[0-9]+$' | head -1); (setsid buzz-firewall >/dev/null 2>&1 &); sleep 4; pgrep -af '^buzz-firewall$|/buzz-firewall$|buzz-firewall' "); shot("n1-cortafuegos")
    p.kill(); print("RECIEN_OK" if not run.bad else f"RECIEN_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def cortafuegos():
    """Filtro por programa, destinos, rastreadores, preguntas, conexiones entrantes y servicio caído, con el kernel y los paquetes nuevos"""
    import atexit, shutil, urllib.request
    bpm = "/root/lfs/buzzos/target/x86_64-unknown-linux-musl/release/bpm"; repo = f"{W}/repo"; shutil.rmtree(repo, ignore_errors=True); os.makedirs(repo + "/core")
    d = os.environ.get("BUZZ_NEXT", "/mnt/lfs/var/lib/bpm/repo/core")
    for f in os.listdir(d):
        if f.endswith(".bpk"): os.symlink(f"{d}/{f}", f"{repo}/core/{f}")
    subprocess.run([bpm, "repo-index", repo + "/core", "--name", "core", "--sign", "/root/lfs/keys/buzzos.key"], check=True, stdout=subprocess.DEVNULL)
    def port():
        with socket.socket() as t: t.bind(("127.0.0.1", 0)); return t.getsockname()[1]
    rp, fp = port(), port()
    r = subprocess.Popen([sys.executable, "-m", "http.server", str(rp), "--bind", "127.0.0.1", "-d", repo], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); atexit.register(r.kill)
    usb = f"{W}/usb.img"; subprocess.run(["truncate", "-s", "300M", usb]); subprocess.run(["mkfs.vfat", "-F", "32", "-n", "COPIAS", usb], check=True, stdout=subprocess.DEVNULL)
    global qemu; plain = qemu
    def qemu(extra, a, b): return plain(extra + ["-netdev", f"user,id=n9,net=10.0.9.0/24,hostfwd=tcp:127.0.0.1:{fp}-:9999", "-device", "e1000,netdev=n9", "-device", "qemu-xhci", "-drive", f"if=none,id=u1,file={usb},format=raw", "-device", "usb-storage,drive=u1,removable=on"], a, b)
    p, run, shot, click, key = desk("cortafuegos.log"); qemu = plain
    def outside():
        try: return urllib.request.urlopen(f"http://127.0.0.1:{fp}/", timeout=4).status == 200
        except Exception: return False
    def check(name, ok): print(f"--- {name} -> {0 if ok else 1}\n"); run.bad.extend([] if ok else [name])
    C = "curl -fsS -m 12 -o /dev/null"
    run("repo", f"for i in $(seq 60); do ip -4 route | grep -q default && break; sleep 1; done; export PS1='$ '; su_() {{ echo tester | sudo -S -p '' \"$@\"; }}; sed 's#https://bpk.buzzster.xyz#http://10.0.2.2:{rp}#' /etc/bpm.conf > /tmp/c; su_ cp /tmp/c /etc/bpm.conf; su_ bpm update 2>&1 | grep actualizado", 90)
    G = 'for i in 1 2 3; do for u in www.gnu.org www.debian.org www.kernel.org; do curl -sS -m 6 -o /dev/null -w "$u %{http_code} %{remote_ip} %{time_total}\\n" https://$u/; done; done'
    run("control-antes", G, must=False)
    run("actualizar", "su_ bpm upgrade -y 2>&1 | tail -20; su_ bfw apply && su_ bfw status", 240); run("red-antes-de-reiniciar", f"{C} https://www.kernel.org/")
    run("sync", "sync"); run.console.send("su_ reboot\n"); time.sleep(8); run.login()
    run("entorno-2", "export WAYLAND_DISPLAY=$(cd $XDG_RUNTIME_DIR; ls | grep -E '^wayland-[0-9]+$' | head -1); uname -r; cat /var/log/bfw.log; pgrep -a bfw; pgrep -af 'buzz-firewall --agent'; su_ nft list table inet buzzos | grep -c queue | grep -x 4")
    run("sale-y-se-ve", f"{C} https://www.kernel.org/ && sleep .5; su_ bfw conexiones | head; su_ bfw conexiones | grep '✓ sale.*/usr/bin/curl .*kernel.org:443'")
    run("sin-permiso", "printf 'todo\\n' > /tmp/t; su_ -u nobody python3 -c \"import socket; s=socket.socket(1); s.connect('/run/bfw.sock'); s.send(b'todo\\n'); print(s.recv(99)); \" | grep \"b'N\"")
    run("control-activo", G, must=False); run("control-apagado", "badmin firewall off; " + G + "; badmin firewall on; sleep .5", must=False)
    run("bloquear-programa", f"badmin firewall app bloquear /usr/bin/curl && sleep .6; t=$(date +%s%N); {C} https://www.kernel.org/; r=$?; echo ms=$(( ($(date +%s%N)-t)/1000000 )); [ $r != 0 ] && [ $(( ($(date +%s%N)-t)/1000000 )) -lt 3000 ] && python3 -c \"import urllib.request as u; print(u.urlopen('https://www.kernel.org/', timeout=10).status)\" | grep 200")
    run("olvidar", f"badmin firewall app olvidar /usr/bin/curl && sleep .6 && {C} https://www.kernel.org/")
    run("cortar-lo-abierto", "(curl -sS --limit-rate 20k -m 40 -o /dev/null https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-6.1.tar.xz; echo fin=$? > /tmp/fin) & sleep 4; ls /tmp/fin 2>/dev/null; badmin firewall app bloquear /usr/bin/curl; sleep 3; cat /tmp/fin; badmin firewall app olvidar /usr/bin/curl; sleep .6; ! grep fin=0 /tmp/fin")
    run("bloquear-dominio", f"badmin firewall bloquear kernel.org && sleep .6; ! {C} https://www.kernel.org/ && {C} https://www.debian.org/ && badmin firewall desbloquear kernel.org && sleep .6 && {C} https://www.kernel.org/", 60)
    run("limpiar-dominio", "badmin firewall desbloquear kernel.org; sleep .6")
    run("bloquear-red", f"badmin firewall bloquear 10.0.2.2/32 && sleep .6; ! curl -fsS -m 5 -o /dev/null http://10.0.2.2:{rp}/ && badmin firewall desbloquear 10.0.2.2/32 && sleep .6 && {C} http://10.0.2.2:{rp}/; r=$?; ! badmin firewall bloquear 'x;y' && [ $r = 0 ]")
    run("servidor", "cd /tmp; mkdir -p web; (cd web; setsid python3 -m http.server 9999 >/dev/null 2>&1 &); sleep 1.5; cd; PY=$(readlink -f $(command -v python3)); echo $PY"); check("entrante-bloqueada", not outside())
    run("recibir", "badmin firewall recibir si $PY; sleep .6"); check("entrante-permitida", outside()); run("no-recibir", "badmin firewall recibir no $PY; sleep .6; su_ bfw conexiones | grep entra"); check("entrante-otra-vez", not outside())
    run("rastreadores", f"getent ahostsv4 www.doubleclick.net | head -1; badmin firewall rastreadores on; for i in $(seq 45); do su_ ls /var/lib/bfw/rastreadores >/dev/null 2>&1 && break; sleep 1; done; sleep 1; su_ wc -l /var/lib/bfw/rastreadores; t=$(date +%s%N); ! getent ahosts www.doubleclick.net; echo ms=$(( ($(date +%s%N)-t)/1000000 )); {C} https://www.kernel.org/", 90)
    run("velocidad", f"time (for i in $(seq 40); do curl -s -o /dev/null http://10.0.2.2:{rp}/; done); ps -o rss,time,args -C bfw")
    for n, a in (("f1-inicio", "inicio"), ("f2-apps", "apps"), ("f3-conexiones", "conexiones"), ("f4-reglas", "reglas"), ("f5-rastreadores", "rastreadores")):
        run("pagina-" + a, f"pkill -x buzz-firewall -f 2>/dev/null; pkill -f 'buzz-firewall --page'; sleep .3; (setsid buzz-firewall --page {a} >/dev/null 2>&1 &); sleep 4", 20, must=False); shot(n)
    run("cerrar", "pkill -f 'buzz-firewall --page'; pgrep -af 'buzz-firewall --agent' || (setsid buzz-firewall --agent >/dev/null 2>&1 &)", must=False)
    run("preguntar", "badmin firewall nuevos preguntar; sleep .6; rm -f /tmp/r; (curl -fsS -m 60 -o /dev/null https://www.debian.org/; echo r=$? > /tmp/r) & sleep 5; ! cat /tmp/r; pgrep -af 'buzz-firewall --ask'"); shot("f6-pregunta")
    click(480, 452); time.sleep(3); shot("f7-contestado"); run("permitir-siempre", "cat /tmp/r; grep r=0 /tmp/r && grep 'app=permitir /usr/bin/curl' /etc/bfw/bfw.conf && ! pgrep -f 'buzz-firewall --as[k]'")
    run("preguntar-2", "badmin firewall app olvidar /usr/bin/curl; sleep .6; rm -f /tmp/r; (curl -fsS -m 60 -o /dev/null https://www.debian.org/; echo r=$? > /tmp/r) & sleep 4; ! cat /tmp/r"); key("alt-f4"); time.sleep(2); run("cerrar-es-no", "cat /tmp/r; ! grep r=0 /tmp/r && ! grep /usr/bin/curl /etc/bfw/bfw.conf; badmin firewall nuevos permitir")
    run("pausa", "badmin firewall pausa 1 && su_ bfw status && ! su_ nft list table inet buzzos >/dev/null 2>&1"); check("abierto-en-pausa", outside()); run("vuelve-solo", "sleep 62; su_ nft list table inet buzzos | grep -c queue", 80); check("cerrado-tras-pausa", not outside())
    run("servicio-caido", f"su_ pkill -x bfw; sleep 1; ! pgrep -x bfw; {C} https://www.debian.org/"); check("caido-no-entra", not outside())
    run("reinicio-servicio", f"su_ bsvc restart bfw; sleep 1; {C} https://www.debian.org/; su_ bfw conexiones | grep debian.org; cat /var/log/bfw.log")
    p.kill(); os.remove(usb); shutil.rmtree(repo); print("CORTAFUEGOS_OK" if not run.bad else f"CORTAFUEGOS_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def dns():
    """Actualización real a la versión con unbound: DNS propio, DNSSEC, reserva si falla, DNS a mano, cortafuegos y reinicio"""
    import atexit, shutil
    bpm = "/root/lfs/buzzos/target/x86_64-unknown-linux-musl/release/bpm"; repo = f"{W}/repo"; shutil.rmtree(repo, ignore_errors=True); os.makedirs(repo + "/core")
    d = os.environ["BUZZ_NEXT"]
    for f in os.listdir(d):
        if f.endswith(".bpk"): os.symlink(os.path.realpath(f"{d}/{f}"), f"{repo}/core/{f}")
    subprocess.run([bpm, "repo-index", repo + "/core", "--name", "core", "--sign", "/root/lfs/keys/buzzos.key"], check=True, stdout=subprocess.DEVNULL)
    with socket.socket() as t: t.bind(("127.0.0.1", 0)); rp = t.getsockname()[1]
    r = subprocess.Popen([sys.executable, "-m", "http.server", str(rp), "--bind", "127.0.0.1", "-d", repo], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); atexit.register(r.kill)
    p, run, shot, click, key = desk("dns.log")
    C = "curl -fsS -m 15 -o /dev/null"; UP = "for i in $(seq 60); do ip -4 route | grep -q default && break; sleep 1; done"; RC = "grep -v '^#' /etc/resolv.conf"
    run("repo", f"{UP}; export PS1='$ '; su_() {{ echo tester | sudo -S -p '' \"$@\"; }}; IF=$(ls /sys/class/net | grep -v lo | head -1); sed 's#^url = .*#url = \"http://10.0.2.2:{rp}/core\"#' /etc/bpm.conf > /tmp/c; su_ cp /tmp/c /etc/bpm.conf; su_ bpm update; {RC}")
    run("actualizar", "su_ bpm upgrade -y 2>&1 | tail -12; su_ bpm install -y bind-tools 2>&1 | tail -1", 300)
    def ok(tag):
        run("primero-unbound" + tag, f"sleep 3; {RC}; {RC} | grep -m1 nameserver | grep -x 'nameserver 127.0.0.1' && {RC} | grep -x 'nameserver 10.0.2.3' && pgrep -a unbound && bsvc status unbound")
        run("primera" + tag, "su_ bsvc restart unbound 2>&1 | grep -i warning; for d in www.debian.org www.wikipedia.org github.com www.mozilla.org archlinux.org; do t=$(date +%s%N); dig +time=4 +tries=1 $d | grep -q NOERROR || echo LENTO-$d; echo $d $(( ($(date +%s%N)-t)/1000000 )) ms; done > /tmp/d; cat /tmp/d; ! grep LENTO- /tmp/d; r=$?; ! grep -a 'too many file' /var/log/daemon.log && [ $r = 0 ]")
        run("resuelve" + tag, f"dig www.debian.org | grep -E 'SERVER|status|time'; dig www.debian.org | grep -q 'SERVER: 127.0.0.1' && {C} https://www.debian.org/ && {C} https://www.kernel.org/")
        run("dnssec" + tag, "dig +dnssec nlnetlabs.nl | grep flags: ; dig +dnssec nlnetlabs.nl | grep -E 'flags:.* ad[ ;]' && dig dnssec-failed.org | grep SERVFAIL")
    if os.environ.get("BUZZ_FRIO"):   # cuánto tarda la primera consulta, con la caché vacía, según la configuración
        for t, o in (("actual", ""), ("sin-ip6", "do-ip6: no"), ("prefiere-ip4", "prefer-ip4: yes"), ("sin-cortafuegos", "")):
            run("frio-" + t, ("badmin firewall off; " if t == "sin-cortafuegos" else "") + f"printf 'server:\\n  outgoing-range: 400\\n  verbosity: 1\\n  {o}\\n' > /tmp/f; su_ cp /tmp/f /etc/unbound/conf.d/f.conf; for r in 1 2 3; do su_ bsvc restart unbound >/dev/null 2>&1; sleep 1; for d in www.debian.org www.wikipedia.org github.com www.google.com; do echo $d $(dig +time=20 +tries=1 $d | grep -E 'status|Query time' | sed 's/.*status: //; s/, id.*//'); done; done; ip -6 route | grep default", 200, must=False)
        p.kill(); print("DNS_OK"); return
    ok("")
    run("solo-local", "su_ ss -lntup | grep unbound; ! su_ ss -lntu | grep -E ':53 ' | grep -v '127.0.0.1:53'")
    run("red-de-casa", "cat /run/unbound-local.conf | head -4; su_ unbound-control list_forwards | grep -E '^lan. IN forward.* 10.0.2.3'; ls -l /var/lib/unbound")
    run("cache", "dig kernel.org >/dev/null; dig kernel.org | grep 'Query time: [0-5] ms'; ps -o rss,args -C unbound")
    run("bfw-nombres", f"{C} https://www.kernel.org/; sleep .6; su_ bfw conexiones | head -4; su_ bfw conexiones | grep 'curl .*www.kernel.org:443'; su_ nft list table inet buzzos | grep -E '53 '")
    run("rastreadores", "badmin firewall rastreadores on; for i in $(seq 45); do su_ ls /var/lib/bfw/rastreadores >/dev/null 2>&1 && break; sleep 1; done; sleep 2; time dig www.doubleclick.net | grep NXDOMAIN && ! getent hosts www.doubleclick.net && getent hosts www.debian.org; r=$?; badmin firewall rastreadores off; [ $r = 0 ]", 100)
    run("bloquear-dominio", f"badmin firewall bloquear kernel.org && sleep .6; ! {C} https://www.kernel.org/ && {C} https://www.debian.org/ && badmin firewall desbloquear kernel.org && sleep .6 && {C} https://www.kernel.org/", 60)
    run("si-se-cae", f"su_ kill -9 $(pgrep -x unbound); sleep .5; time {C} https://www.python.org/ && getent hosts www.wikipedia.org; r=$?; su_ bsvc start unbound; [ $r = 0 ] && bsvc status unbound")
    run("dns-a-mano", f"badmin net-ip $IF dhcp 10.0.2.3; sleep 6; {RC}; ! grep 127.0.0.1 /etc/resolv.conf && {C} https://www.debian.org/")
    run("dns-automatico", f"badmin net-ip $IF dhcp -; sleep 8; {RC}; {RC} | grep -m1 nameserver | grep 127.0.0.1")
    run("ip-fija-sin-dns", f"badmin net-ip $IF static 10.0.2.77/24 10.0.2.2 -; sleep 8; cat /etc/resolv.conf; {C} https://www.debian.org/; r=$?; badmin net-ip $IF dhcp -; sleep 8; [ $r = 0 ]")
    run("desactivar", f"su_ bsvc stop unbound; su_ bsvc disable unbound; su_ dhcpcd -n; sleep 5; {RC}; ! grep 127.0.0.1 /etc/resolv.conf && {C} https://www.debian.org/; r=$?; su_ bsvc enable unbound -p 20; su_ bsvc start unbound; su_ dhcpcd -n; sleep 4; [ $r = 0 ]")
    run("clave-vacia", "su_ bsvc stop unbound; su_ truncate -s0 /var/lib/unbound/root.key; su_ bsvc start unbound; sleep 1; dig +dnssec nlnetlabs.nl | grep -E 'flags:.* ad[ ;]'")
    run("check", "su_ bpm check | tail -2; su_ bpm check | grep -q presentes")
    (run("ajustes", "(setsid buzz-settings --page network >/dev/null 2>&1 &); sleep 5", must=False), shot("n1-ajustes"))
    run("sync", "sync"); run.console.send("su_ reboot\n"); time.sleep(8); run.login()
    run("espera", UP + "; tail -3 /var/log/daemon.log; grep -ah unbound /var/log/*.log | tail -8"); ok("-2")
    print(f"DNS_FAIL {run.bad}" if run.bad else "DNS_OK"); p.kill(); sys.exit(1 if run.bad else 0)

def vulkan():
    """Actualización real a Mesa con Vulkan: lo ve vulkaninfo, dibuja vkcube, y las apps de BuzzOS y ArtCraft siguen en OpenGL"""
    import atexit, shutil
    bpm = "/root/lfs/buzzos/target/x86_64-unknown-linux-musl/release/bpm"; repo = f"{W}/repo"; shutil.rmtree(repo, ignore_errors=True); os.makedirs(repo + "/core")
    d = os.environ["BUZZ_NEXT"]
    for f in os.listdir(d):
        if f.endswith(".bpk"): os.symlink(os.path.realpath(f"{d}/{f}"), f"{repo}/core/{f}")
    subprocess.run([bpm, "repo-index", repo + "/core", "--name", "core", "--sign", "/root/lfs/keys/buzzos.key"], check=True, stdout=subprocess.DEVNULL)
    with socket.socket() as t: t.bind(("127.0.0.1", 0)); rp = t.getsockname()[1]
    r = subprocess.Popen([sys.executable, "-m", "http.server", str(rp), "--bind", "127.0.0.1", "-d", repo], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); atexit.register(r.kill)
    p, run, shot, click, key = desk("vulkan.log")
    run("repo", f"for i in $(seq 60); do ip -4 route | grep -q default && break; sleep 1; done; export PS1='$ '; su_() {{ echo tester | sudo -S -p '' \"$@\"; }}; sed 's#^url = .*#url = \"http://10.0.2.2:{rp}/core\"#' /etc/bpm.conf > /tmp/c; su_ cp /tmp/c /etc/bpm.conf; su_ bpm update")
    run("actualizar", "su_ bpm upgrade -y 2>&1 | tail -14; su_ bpm install -y vulkan-tools photocraft wordcraft 2>&1 | tail -1; bpm list | grep -E 'vulkan-loader|^mesa'", 300)
    run("sync", "sync"); run.console.send("su_ reboot\n"); time.sleep(8); run.login()
    run("entorno", "export WAYLAND_DISPLAY=$(cd $XDG_RUNTIME_DIR; ls | grep -E '^wayland-[0-9]+$' | head -1); ls /usr/share/vulkan/icd.d; [ $(ls /usr/share/vulkan/icd.d | wc -l) = 5 ] && tr '\\0' '\\n' < /proc/$(pgrep -x buzz-shell | head -1)/cmdline")
    run("info", "vulkaninfo --summary 2>&1 | tail -22; vulkaninfo --summary 2>/dev/null | grep -i llvmpipe && vulkaninfo 2>/dev/null | grep -m1 VK_KHR_wayland_surface")
    run("cubo", "(vkcube --wsi wayland >/tmp/v.log 2>&1 &); sleep 5; cat /tmp/v.log; pgrep -x vkcube"); shot("v1-cubo")
    run("cerrar", "pkill -x vkcube; sleep 1")
    # lanzadas como desde el menú Inicio: con el entorno del escritorio
    E = "env $(tr '\\0' '\\n' < /proc/$(pgrep -x buzz-shell | head -1)/environ | grep -E '^(XDG|HOME|PATH)' | tr '\\n' ' ')"
    for a in ("buzz-files", "buzz-settings", "wordcraft", "photocraft"):
        w = "WGPU_BACKEND=gl " if a.endswith("craft") else ""
        run("gl-" + a, f"({w}{a} >/tmp/a.log 2>&1 &); sleep 7; P=$(pgrep -x {a} | head -1); [ -n \"$P\" ] && grep -oE 'lib(vulkan|EGL_mesa|EGL|gallium)[^ ]*' /proc/$P/maps | sort -u; [ -n \"$P\" ] && ! grep -qE 'libvulkan_|vulkan_lvp' /proc/$P/maps"); shot("v2-" + a); run("x", f"pkill -x {a}; sleep 1", must=False)
    run("sesion", "grep -a -c WGPU_BACKEND /usr/bin/buzz-shell"); run("check", "su_ bpm check | grep presentes")
    print(f"VULKAN_FAIL {run.bad}" if run.bad else "VULKAN_OK"); p.kill(); sys.exit(1 if run.bad else 0)

def calc():
    """Calculadora: los cuatro modos con teclado y ratón, historial y pegar. BUZZ_BIN=carpeta: usa ese binario en vez del instalado"""
    import atexit
    b = os.environ.get("BUZZ_BIN"); p, run, shot, click, key = desk("calc.log")
    if b:
        with socket.socket() as t: t.bind(("127.0.0.1", 0)); rp = t.getsockname()[1]
        r = subprocess.Popen([sys.executable, "-m", "http.server", str(rp), "--bind", "127.0.0.1", "-d", b], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); atexit.register(r.kill)
        run("binario", f"for i in $(seq 60); do ip -4 route | grep -q default && break; sleep 1; done; mkdir -p ~/b; curl -fsS -o ~/b/buzz-calc http://10.0.2.2:{rp}/buzz-calc && chmod +x ~/b/buzz-calc; export PATH=~/b:$PATH")
    run("abrir", "(buzz-calc >/tmp/c.log 2>&1 &); sleep 5; pgrep -x buzz-calc")
    def see(name, want=None):
        key("ctrl-c"); time.sleep(.6); shot(name)
        if want is not None: run("vale-" + name, f"[ \"$(wl-paste 2>/dev/null | tr -d '\\n')\" = '{want}' ]" , must=False)
    key("1", "2", "dot", "5", "kp_multiply", "4", "ret"); see("c1-estandar")
    key("esc", "8", "kp_divide", "0", "ret"); see("c2-cero"); key("9"); see("c3-sigue")
    key("ctrl-h"); see("c4-historial"); key("ctrl-h", "ctrl-2", "2", "kp_add", "3", "kp_multiply", "4", "ret"); see("c5-cientifica")
    key("ctrl-3", "2", "5", "5"); see("c6-programador"); key("ctrl-4", "5", "comma", "5"); see("c7-conversor")
    click(600, 167); time.sleep(1); shot("c8-desplegable"); key("esc", "ctrl-2"); time.sleep(.5)
    key("super_l-up") if False else None; run("registro", "cat /tmp/c.log; ! grep -aiE 'panick|error' /tmp/c.log; pgrep -x buzz-calc")
    key("alt-f4"); time.sleep(1); run("cerrada", "! pgrep -x buzz-calc; cat ~/.config/buzz-calc; (buzz-calc >/tmp/c.log 2>&1 &); sleep 3"); shot("c9-recuerda")
    print(f"CALC_FAIL {run.bad}" if run.bad else "CALC_OK"); p.kill(); sys.exit(1 if run.bad else 0)

def tv():
    """Modo TV de BuzzOS (el de la Raspberry Pi), probado en x86: buzz-shell, buzz-session y las apps de TV de /root/lfs-pi5"""
    import shutil
    d = f"{W}/bins"; os.makedirs(d, exist_ok=True)
    R = "/root/lfs-pi5/buzzos-gui/target-buzzos/x86_64-unknown-linux-gnu/release"; A = "/root/lfs-pi5/buzzos-gui/desktop/applications"
    for n, f in (("buzz-shell", "/root/lfs-pi5/buzzos-shell/target/release/buzz-shell"), ("buzz-tv", f"{R}/buzz-tv"), ("buzz-tv-radio", f"{R}/buzz-tv-radio"), ("buzz-tv-tiempo", f"{R}/buzz-tv-tiempo"), ("buzz-tv-player", f"{R}/buzz-tv-player"), ("buzz-session", "/root/lfs-pi5/buzzos-gui/desktop/buzz-session"),
                 ("buzz-tv-radio.desktop", f"{A}/buzz-tv-radio.desktop"), ("buzz-tv-tiempo.desktop", f"{A}/buzz-tv-tiempo.desktop"), ("buzz-tv.desktop", f"{A}/buzz-tv.desktop")):
        shutil.copy(f, f"{d}/{n}")
    p, run, shot, click, key = desk("tv.log")
    def hold(): monitor_fast(f"{W}/mon.sock", "sendkey ret 1100"); time.sleep(1.6)   # OK mantenido
    # vídeos, fotos y un álbum de prueba
    run("medios", "mkdir -p ~/Vídeos/Serie ~/Imágenes ~/Música/Prueba; ffmpeg -loglevel error -y -f lavfi -i testsrc=size=1280x720:rate=25 -f lavfi -i sine=f=440 -t 40 -pix_fmt yuv420p ~/Vídeos/Serie/Capitulo-1.mp4 && cp ~/Vídeos/Serie/Capitulo-1.mp4 ~/Vídeos/Serie/Capitulo-2.mp4 && "
        "for c in red green blue orange; do ffmpeg -loglevel error -y -f lavfi -i color=c=$c:size=1600x900 -frames:v 1 ~/Imágenes/$c.jpg; done && "
        "for n in 1 2 3; do ffmpeg -loglevel error -y -f lavfi -i sine=f=$((300+n*100)) -t 30 -metadata title=\"Canción $n\" -metadata artist=Prueba -metadata album=\"Disco de prueba\" -metadata track=$n ~/Música/Prueba/0$n.mp3; done; ls -R ~/Vídeos ~/Música | head", 180)
    run("tv-on", "echo tester | sudo -S -p '' sh -c 'echo modo-tv > /etc/buzzos-tv'")
    swap_bins(run, d, ["buzz-shell", "buzz-tv", "buzz-tv-radio", "buzz-tv-tiempo", "buzz-tv-player", "buzz-session"])
    run("desktop", f"for f in buzz-tv-radio buzz-tv-tiempo buzz-tv; do curl -fsS -o /tmp/$f.desktop http://10.0.2.2:{run.rp}/$f.desktop && su_ install -m644 /tmp/$f.desktop /usr/share/applications/; done; pkill -x buzz-tv; sleep 1; (buzz-tv > /tmp/tv.log 2>&1 &); sleep 8; pgrep -x buzz-tv")
    run("tarjeta", "grep -aE 'las apps dibujan|sin información de tarjeta|compone' $XDG_RUNTIME_DIR/buzz-shell.log; grep -qa 'las apps dibujan con Some' $XDG_RUNTIME_DIR/buzz-shell.log")
    time.sleep(2); shot("tv01-inicio")
    key("down"); shot("tv02-misapps"); key("up")
    key("ret"); time.sleep(2); shot("tv03-tdt"); key("esc")
    key("right", "ret"); time.sleep(2); shot("tv04-videos"); key("ret"); time.sleep(1); shot("tv04b-serie"); key("ret"); time.sleep(6); shot("tv05-reproduce")
    run("video", "pgrep -x buzz-tv && ! grep -aiE 'panick' /tmp/tv.log")
    key("right"); time.sleep(1); shot("tv05b-osd"); hold(); shot("tv05o-opciones"); key("down", "ret"); time.sleep(.5); shot("tv05p-idioma"); key("esc"); time.sleep(.5); shot("tv05q-cerrado")
    # Inicio: el vídeo sigue en una esquina, también sobre otras apps; desde «Ahora» se amplía
    key("ac_home"); time.sleep(2); shot("tv05r-esquina"); time.sleep(2); shot("tv05s-esquina2"); run("pip", "pgrep -x buzz-tv-player && cat $XDG_RUNTIME_DIR/buzz-tv-now-buzz-tv-player")
    key("up", "up", "ret"); time.sleep(2); shot("tv05t-ampliado"); key("ac_home"); time.sleep(1); key("up", "up"); hold(); time.sleep(1); shot("tv05u-cerrado"); run("cerrado", "! pgrep -x buzz-tv-player")
    key("f7"); time.sleep(2); shot("tv05v-videos"); key("ret"); time.sleep(1); key("esc"); time.sleep(1); shot("tv05c-sigue"); key("ac_home"); key("up", "up", "up", "left", "left", "left", "left", "right")
    key("right", "ret"); time.sleep(5); shot("tv06-musica"); key("ret"); time.sleep(2); shot("tv07-album"); key("ret"); time.sleep(4); shot("tv08-sonando"); key("esc", "esc"); time.sleep(1); shot("tv08b-inicio-sonando"); hold(); shot("tv08c-pausada"); hold(); shot("tv08d-sigue"); key("spc")
    key("right", "ret"); time.sleep(4); shot("tv09-fotos"); key("ret"); time.sleep(3); shot("tv10-foto"); key("right"); time.sleep(2); shot("tv10b-otra"); key("esc", "esc")
    key("right", "ret"); time.sleep(5); shot("tv11-tienda"); key("esc")
    key("right", "ret"); time.sleep(2); key("right", "right"); shot("tv12-ajustes"); key("down", "down", "ret"); time.sleep(3); shot("tv13-bluetooth"); key("esc", "esc")
    key("down", "ret"); time.sleep(6); shot("tv14-tiempo-teclado")
    key("m", "a", "d", "r", "i", "d", "ret"); time.sleep(6); shot("tv15-ciudades"); key("ret"); time.sleep(6); shot("tv16-tiempo")
    run("tiempo", "pgrep -x buzz-tv-tiempo && cat ~/.config/buzz-tv/tiempo.json | head -5")
    hold(); shot("tv16b-quitada"); run("ciudad-quitada", "! grep -qi madrid ~/.config/buzz-tv/tiempo.json")
    key("esc"); time.sleep(2)
    key("ac_home"); time.sleep(2); key("down", "right", "ret"); time.sleep(10); shot("tv17-radio"); key("ret"); time.sleep(6); shot("tv18-radio-sonando"); hold(); shot("tv18b-favorita"); run("favorita", "ls ~/.config/buzz-tv; grep -rl stationuuid ~/.config/buzz-tv")
    run("radio", "pgrep -x buzz-tv-radio")
    # en segundo plano, y sin abrir una segunda copia al volver
    key("esc"); time.sleep(2); shot("tv18c-portada-con-radio"); run("radio-de-fondo", "pgrep -x buzz-tv-radio && cat $XDG_RUNTIME_DIR/buzz-tv-now-buzz-tv-radio"); key("up", "up", "up", "ret"); time.sleep(2); shot("tv18d-radio-otra-vez"); run("una-sola", "[ $(pgrep -xc buzz-tv-radio) = 1 ]")
    key("ac_home"); time.sleep(2); shot("tv19-vuelve"); run("en-casa", "true")
    # el puntero solo se ve con un ratón conectado: antes, al moverlo y al desenchufarlo
    mon = f"{W}/mon.sock"; shot("tv20-sin-raton"); monitor(mon, "device_add usb-mouse,id=raton")
    seen = "grep -q 'QEMU USB Mouse' /proc/bus/input/devices"; run("raton-puesto", f"for i in $(seq 30); do {seen} && break; sleep .5; done; sleep 1; {seen}")
    for _ in range(3): monitor(mon, "mouse_move 60 40")
    shot("tv21-con-raton"); monitor(mon, "device_del raton"); run("raton-quitado", f"for i in $(seq 30); do {seen} || break; sleep .5; done; sleep 1; ! {seen}"); shot("tv22-raton-quitado")
    run("puntero", "grep -a 'ratón' $XDG_RUNTIME_DIR/buzz-shell.log; [ $(grep -ac 'ratón en uso' $XDG_RUNTIME_DIR/buzz-shell.log) = $(grep -ac 'ratón desconectado' $XDG_RUNTIME_DIR/buzz-shell.log) ]")
    run("registro", "tail -5 $XDG_RUNTIME_DIR/buzz-shell.log; tail -20 /tmp/tv.log; ! grep -aiE 'panick|no se puede ver' $XDG_RUNTIME_DIR/buzz-shell.log /tmp/tv.log; pgrep -x buzz-tv")
    print(f"TV_FAIL {run.bad}" if run.bad else "TV_OK"); p.kill(); sys.exit(1 if run.bad else 0)

def internettv():
    """Twitch del modo TV, contra el servicio de verdad: portada, buscar, reproducir, esquina, ampliar y guardar canal"""
    import shutil
    d = f"{W}/bins"; os.makedirs(d, exist_ok=True); R = "/root/lfs-pi5/buzzos-gui/target-buzzos/x86_64-unknown-linux-gnu/release"
    apps = ["buzz-tv", "buzz-tv-player", "buzz-tv-youtube", "buzz-tv-twitch"]
    for n in apps: shutil.copy(f"{R}/{n}", f"{d}/{n}")
    shutil.copy("/root/lfs-pi5/buzzos-shell/target/release/buzz-shell", d); shutil.copy("/root/lfs-pi5/buzzos-gui/desktop/buzz-session", d)
    for n in ("youtube", "twitch"): shutil.copy(f"/root/lfs-pi5/buzzos-gui/desktop/applications/buzz-tv-{n}.desktop", d)
    p, run, shot, click, key = desk("internettv.log")
    run("tv-on", "echo tester | sudo -S -p '' sh -c 'echo modo-tv > /etc/buzzos-tv'")
    swap_bins(run, d, apps + ["buzz-shell", "buzz-session"])
    run("lanzadores", f"for n in youtube twitch; do curl -fsS -o /tmp/$n http://10.0.2.2:{run.rp}/buzz-tv-$n.desktop && su_ install -m644 /tmp/$n /usr/share/applications/buzz-tv-$n.desktop; done")
    see = "cat $XDG_RUNTIME_DIR/buzz-tv-now-buzz-tv-player; pgrep -x buzz-tv-player"
    run("twitch", "(buzz-tv-twitch > /tmp/tw.log 2>&1 &); sleep 8; pgrep -x buzz-tv-twitch"); shot("in01-twitch")
    key("ret"); time.sleep(1); shot("in02-teclado"); key("esc"); key("down", "ret"); time.sleep(10); shot("in03-directo"); run("tw-ve", see); time.sleep(3); shot("in04-sigue")
    key("ac_home"); time.sleep(3); shot("in05-esquina-portada"); run("tw-sigue", see); key("up", "up", "ret"); time.sleep(3); shot("in06-ampliado")
    key("esc"); time.sleep(2); shot("in09-vuelve"); monitor_fast(f"{W}/mon.sock", "sendkey ret 1100"); time.sleep(2); shot("in10-guardado"); run("guardado", "cat ~/.config/buzz-tv/twitch.json | head -c 300; ! pgrep -x buzz-tv-player")
    run("registro", "tail -n 5 /tmp/tw.log; ! grep -aiE 'panick|no se puede ver' $XDG_RUNTIME_DIR/buzz-shell.log /tmp/tw.log")
    print(f"INTERNET_FAIL {run.bad}" if run.bad else "INTERNET_OK"); p.kill(); sys.exit(1 if run.bad else 0)


def ajustestv():
    """Ajustes del modo TV: encender y apagar SSH de verdad (servicio, cortafuegos y entrada con contraseña)"""
    import shutil
    d = f"{W}/bins"; os.makedirs(d, exist_ok=True); P = "/root/lfs-pi5"
    for f in (f"{P}/buzzos-gui/target-buzzos/x86_64-unknown-linux-gnu/release/buzz-tv", f"{P}/buzzos-shell/target/release/buzz-shell", f"{P}/buzzos-gui/desktop/buzz-session", f"{P}/buzzos/target/x86_64-unknown-linux-musl/release/badmin"): shutil.copy(f, d)
    p, run, shot, click, key = desk("ajustestv.log")
    run("tv-on", "echo tester | sudo -S -p '' sh -c 'echo modo-tv > /etc/buzzos-tv'")
    swap_bins(run, d, ["buzz-shell", "buzz-tv", "buzz-session", "badmin"])
    run("permisos", "su_ chown root:wheel /usr/bin/badmin; su_ chmod 4750 /usr/bin/badmin; su_ bsvc stop sshd; su_ bsvc disable sshd; su_ bfw deny ssh; ls /usr/sbin/sshd; ! pgrep -x sshd")
    key("f9"); time.sleep(1); key("down", "down", "down", "down"); shot("aj1-apagado"); key("ret"); time.sleep(1); shot("aj2-aviso"); time.sleep(8); shot("aj3-encendido")
    run("encendido", "pgrep -x sshd; su_ grep -x permitir=ssh /etc/bfw/bfw.conf && ls /etc/rc.d/rc3.d | grep sshd")
    run("entrar", "printf '#!/bin/sh\\necho tester\\n' > /tmp/ask; chmod +x /tmp/ask; SSH_ASKPASS=/tmp/ask SSH_ASKPASS_REQUIRE=force setsid -w ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null tester@$(ip -4 -o addr show scope global | awk '{print $4}' | cut -d/ -f1 | head -1) 'echo dentro-$(id -un)' | grep dentro-tester")
    run("sin-root", "! SSH_ASKPASS=/tmp/ask SSH_ASKPASS_REQUIRE=force setsid -w ssh -o NumberOfPasswordPrompts=1 -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null root@127.0.0.1 true")
    key("ret"); time.sleep(6); shot("aj4-apagado"); run("apagado", "! pgrep -x sshd && ! su_ grep -x permitir=ssh /etc/bfw/bfw.conf && ! ls /etc/rc.d/rc3.d | grep sshd")
    run("cec-orden", "badmin cec activo quizas; badmin cec activo off; badmin ssh x; true")
    print(f"AJUSTES_FAIL {run.bad}" if run.bad else "AJUSTES_OK"); p.kill(); sys.exit(1 if run.bad else 0)


def actualizatv():
    """Iconos del inicio y la tienda, instalar una app y actualizar desde Ajustes, con un repositorio de prueba dentro de la VM"""
    import shutil
    d = f"{W}/bins"; os.makedirs(d, exist_ok=True); P = "/root/lfs-pi5"; X = f"{P}/buzzos/target/x86_64-unknown-linux-musl/release"
    for f in (f"{P}/buzzos-gui/target-buzzos/x86_64-unknown-linux-gnu/release/buzz-tv", f"{P}/buzzos-shell/target/release/buzz-shell", f"{P}/buzzos-gui/desktop/buzz-session", f"{X}/bpm", f"{X}/badmin"): shutil.copy(f, d)
    subprocess.run(["tar", "-cf", f"{d}/tv.tar", "-C", f"{P}/buzzos-gui/assets", "tv-icons", "-C", f"{P}/buzzos-gui/desktop", "applications"], check=True)
    p, run, shot, click, key = desk("actualizatv.log")
    run("tv-on", "echo tester | sudo -S -p '' sh -c 'echo modo-tv > /etc/buzzos-tv'")
    swap_bins(run, d, ["buzz-shell", "buzz-tv", "buzz-session", "bpm", "badmin"])
    run("permisos", "su_ chown root:wheel /usr/bin/badmin; su_ chmod 4750 /usr/bin/badmin; ls -l /usr/bin/badmin")
    run("repo", f"cd /tmp && curl -fsS http://10.0.2.2:{run.rp}/tv.tar | tar x && su_ install -Dm644 -t /usr/share/buzzos/icons tv-icons/*.svg && su_ mkdir -p /srv/r && "
        "mk() { rm -rf /tmp/p; mkdir -p /tmp/p/usr/share/applications /tmp/p/usr/share/demo; [ -z \"$3\" ] || cp applications/buzz-$1.desktop /tmp/p/usr/share/applications/; echo $2 > /tmp/p/usr/share/demo/$1; bpm pack /tmp/p --name $1 --version $2 --description \"${4:-Prueba}\" -o /tmp; }; "
        "mk tv-tiempo 1-1 s 'El tiempo para el modo TV' && mk demo 1-1 && su_ bpm install -y /tmp/tv-tiempo-1-1-x86_64.bpk /tmp/demo-1-1-x86_64.bpk && "
        "mk tv-tiempo 2-1 s 'El tiempo para el modo TV' && mk demo 2-1 && mk tv-radio 1-1 s 'Radio por internet para el modo TV' && mk tv-twitch 1-1 s 'Directos de Twitch para el modo TV' && mk tv-nueva 1-1 '' 'Una app que aún no tiene icono' && "
        "su_ cp /tmp/tv-*-2-1-*.bpk /tmp/demo-2-1-*.bpk /tmp/tv-radio*.bpk /tmp/tv-twitch*.bpk /tmp/tv-nueva*.bpk /srv/r/ && su_ bpm repo-index /srv/r --name rpi5 && "
        "printf '[[repo]]\\nname = \"rpi5\"\\nurl = \"file:///srv/r\"\\n' > /tmp/c && su_ cp /tmp/c /etc/bpm.conf && su_ bpm update; ls /var/lib/bpm/sync /srv/r")
    run("abrir", "pkill -x buzz-tv; sleep 1; (buzz-tv > /tmp/tv.log 2>&1 &); sleep 5; pgrep -x buzz-tv"); shot("ac1-inicio")
    key("f8"); time.sleep(5); shot("ac2-tienda"); key("ret"); time.sleep(1); 
    key("esc", "right", "ret"); time.sleep(1); shot("ac3-pregunta"); key("ret"); time.sleep(6); shot("ac4-instalada")
    run("instalada", "bpm list | grep -c '^tv-'; ls /usr/share/applications | grep tv-")
    key("f9"); time.sleep(1); key(*["down"] * int(os.environ.get("BUZZ_FILA", "5"))); time.sleep(1); shot("ac5-ajustes"); key("ret"); time.sleep(6); shot("ac6-actualizar"); key("ret"); time.sleep(2); shot("ac7-instalando"); time.sleep(6); shot("ac8-hecho")
    run("versiones", "cat /usr/share/demo/demo /usr/share/demo/tv-tiempo; [ $(cat /usr/share/demo/demo) = 2-1 ] && [ $(cat /usr/share/demo/tv-tiempo) = 2-1 ]")
    key("esc"); time.sleep(1); shot("ac9-reiniciar"); key("f6"); key("ac_home"); time.sleep(1); shot("ac10-inicio")
    # sin servidor: tiene que decirlo, no «Todo está al día»
    run("sin-servidor", "printf '[[repo]]\\nname = \"rpi5\"\\nurl = \"http://127.0.0.1:9/rpi5\"\\n' > /tmp/c && su_ cp /tmp/c /etc/bpm.conf; ! badmin pkg update; pkill -x buzz-tv; sleep 1; (buzz-tv >> /tmp/tv.log 2>&1 &); sleep 5; pgrep -x buzz-tv")
    key("f9"); time.sleep(1); key(*["down"] * int(os.environ.get("BUZZ_FILA", "5"))); key("ret"); time.sleep(3); shot("ac11-sin-red"); key("f8"); time.sleep(3); shot("ac12-tienda-sin-red")
    run("vivo", "pgrep -x buzz-tv && ! grep -ai panick /tmp/tv.log")
    print(f"ACTUALIZA_FAIL {run.bad}" if run.bad else "ACTUALIZA_OK"); p.kill(); sys.exit(1 if run.bad else 0)

def canalestv():
    """Pantalla de búsqueda de canales del modo TV, con una búsqueda simulada (BUZZ_DEMO_SCAN)"""
    import shutil
    d = f"{W}/bins"; os.makedirs(d, exist_ok=True)
    shutil.copy("/root/lfs-pi5/buzzos-gui/target-buzzos/x86_64-unknown-linux-gnu/release/buzz-tv", f"{d}/buzz-tv")
    shutil.copy("/root/lfs-pi5/buzzos-shell/target/release/buzz-shell", f"{d}/buzz-shell"); shutil.copy("/root/lfs-pi5/buzzos-gui/desktop/buzz-session", f"{d}/buzz-session")
    p, run, shot, click, key = desk("canales.log")
    run("tv-on", "echo tester | sudo -S -p '' sh -c 'echo modo-tv > /etc/buzzos-tv'")
    swap_bins(run, d, ["buzz-shell", "buzz-tv", "buzz-session"])
    run("abrir", "pkill -x buzz-tv; sleep 1; (BUZZ_DEMO_SCAN=1 buzz-tv > /tmp/tv.log 2>&1 &); sleep 4; pgrep -x buzz-tv")
    key("up", "right", "right", "right", "right", "right", "right", "right", "right"); shot("ca0-inicio"); key("ret"); time.sleep(1); shot("ca1-ajustes")
    n = int(os.environ.get("BUZZ_FILA", "3")); key(*["down"] * n); shot("ca2-fila"); key("ret"); time.sleep(9); shot("ca3-buscando")
    key("esc"); time.sleep(1); shot("ca4-segundo-plano"); key("ret"); time.sleep(20); shot("ca5-final")
    run("guardados", "grep -c '^\\[' ~/.config/buzz-tv/canales.conf; ! grep -ai panick /tmp/tv.log")
    key("ret"); time.sleep(1); shot("ca6-tdt"); key("esc", "ret"); time.sleep(3); key("ret"); time.sleep(2); shot("ca7-detenida")
    run("vivo", "pgrep -x buzz-tv && ! grep -ai panick /tmp/tv.log")
    print(f"CANALES_FAIL {run.bad}" if run.bad else "CANALES_OK"); p.kill(); sys.exit(1 if run.bad else 0)

def asistentetv():
    """Primer arranque de BuzzOS TV en modo demo (no toca el disco): mando simulado y todo el asistente solo con flechas, OK y Atrás"""
    import shutil
    d = f"{W}/bins"; os.makedirs(d, exist_ok=True)
    shutil.copy("/root/lfs-pi5/buzzos-gui/target-buzzos/x86_64-unknown-linux-gnu/release/buzz-tv-setup", f"{d}/buzz-tv-setup")
    shutil.copy("/root/lfs-pi5/buzzos-shell/target/release/buzz-shell", f"{d}/buzz-shell"); shutil.copy("/root/lfs-pi5/buzzos-gui/desktop/buzz-session", f"{d}/buzz-session")
    p, run, shot, click, key = desk("asistente.log")
    run("tv-on", "echo tester | sudo -S -p '' sh -c 'echo modo-tv > /etc/buzzos-tv'")
    shutil.copy("/root/lfs-pi5/buzzos-gui/target-buzzos/x86_64-unknown-linux-gnu/release/buzz-tv", f"{d}/buzz-tv")
    swap_bins(run, d, ["buzz-shell", "buzz-session", "buzz-tv-setup", "buzz-tv"])
    vivo = "pgrep -x buzz-tv-setup && ! grep -ai panick /tmp/bi.log"
    run("abrir", "pkill -x buzz-tv; sleep 1; (BUZZ_DEMO=1 buzz-tv-setup > /tmp/bi.log 2>&1 &); sleep 4; " + vivo); shot("as1-buscando")
    time.sleep(4.5); shot("as2-emparejando"); time.sleep(3); shot("as3-conectado"); time.sleep(3.5); shot("as4-idioma")
    key("ret"); time.sleep(.6); shot("as5-zona"); key("down", "down", "ret"); time.sleep(.6); shot("as6-regiones"); key("esc"); key("up", "up", "ret"); time.sleep(.6)
    # «ana» con el teclado en pantalla: q→a (abajo), n (abajo y cinco a la derecha), a; Aceptar
    key("down", "ret"); key("down", *["right"] * 5, "ret"); key("up", *["left"] * 5, "ret"); shot("as7-usuario"); key("down", "down", *["right"] * 3, "ret"); time.sleep(.6); shot("as8-clave")
    key("ret", "ret"); key("down", "down", "down", *["right"] * 3, "ret"); time.sleep(.6); shot("as9-corta")
    key("up", "ret", "ret", "down", "right", "right", "right", "ret"); time.sleep(.6); shot("as10-tienda"); key("ret"); time.sleep(.6); shot("as11-resumen")
    key("up", "up", "up", "up", "ret"); time.sleep(.5); shot("as12-cambiar"); key("ret"); time.sleep(.5); shot("as13-vuelve"); run("vivo", vivo)
    key("ret"); time.sleep(3); shot("as14-preparando"); time.sleep(5); shot("as15-listo"); run("fin", vivo)
    print(f"ASISTENTE_FAIL {run.bad}" if run.bad else "ASISTENTE_OK"); p.kill(); sys.exit(1 if run.bad else 0)

def swap_bins(run, d, names):
    """Cambia binarios del sistema por los recién compilados de la carpeta `d` y reinicia"""
    import atexit
    with socket.socket() as t: t.bind(("127.0.0.1", 0)); rp = t.getsockname()[1]
    r = subprocess.Popen([sys.executable, "-m", "http.server", str(rp), "--bind", "127.0.0.1", "-d", d], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); atexit.register(r.kill); run.rp = rp
    run("binarios", "for i in $(seq 60); do ip -4 route | grep -q default && break; sleep 1; done; su_() { echo tester | sudo -S -p '' \"$@\"; }; " + " && ".join(f"curl -fsS --retry 15 --retry-delay 1 --retry-connrefused -o /tmp/b http://10.0.2.2:{rp}/{n} && su_ install -m755 /tmp/b /usr/bin/{n}" for n in names), 120)
    if "binarios" in run.bad: sys.exit("no se han podido copiar los programas nuevos: la prueba no valdría")
    run("sync", "sync"); run.console.send("su_ reboot\n"); time.sleep(8); run.login()
    run("entorno-2", "export PS1='$ '; su_() { echo tester | sudo -S -p '' \"$@\"; }; export WAYLAND_DISPLAY=$(cd $XDG_RUNTIME_DIR; ls | grep -E '^wayland-[0-9]+$' | head -1)")

def clip():
    """Win+V: historial del portapapeles. BUZZ_SHELL_BIN=carpeta con el buzz-shell nuevo"""
    p, run, shot, click, key = desk("clip.log")
    if os.environ.get("BUZZ_SHELL_BIN"): swap_bins(run, os.environ["BUZZ_SHELL_BIN"], ["buzz-shell"])
    key("meta_l-v"); time.sleep(1); shot("p0-vacio"); key("esc")
    run("editor", "touch ~/nota.txt; (buzz-edit ~/nota.txt >/tmp/e.log 2>&1 &); sleep 5")
    key("u", "n", "o", "ctrl-a", "ctrl-c"); time.sleep(.5); key("d", "o", "s", "ctrl-a", "ctrl-c"); time.sleep(.5); key("t", "r", "e", "s", "ret", "x", "ctrl-a", "ctrl-c"); time.sleep(.5)
    key("meta_l-print"); time.sleep(3)
    key("meta_l-v"); time.sleep(1.2); shot("p1-historial")
    key("down", "down", "down", "ret"); time.sleep(1); shot("p2-pegado"); key("ctrl-s"); time.sleep(1); run("pegado", "cat ~/nota.txt; [ \"$(cat ~/nota.txt | tr -d '\\n')\" = uno ]")
    key("meta_l-v"); time.sleep(.8); shot("p3-orden"); key("down", "delete"); time.sleep(.5); shot("p4-borrado"); key("esc"); time.sleep(.3)
    key("end", "z", "ctrl-s"); time.sleep(1); run("teclado-de-vuelta", "cat ~/nota.txt; grep -q z ~/nota.txt; r=$?; pgrep -x buzz-shell && ! ls ~/.local/share/buzz-shell/portapapeles 2>/dev/null && [ $r = 0 ]")
    print(f"CLIP_FAIL {run.bad}" if run.bad else "CLIP_OK"); p.kill(); sys.exit(1 if run.bad else 0)

def campos():
    """Campos de texto de las apps: cursor que parpadea, doble clic, arrastrar, teclado, portapapeles. BUZZ_SHELL_BIN=carpeta con binarios nuevos"""
    p, run, shot, click, key = desk("campos.log")
    if os.environ.get("BUZZ_SHELL_BIN"): swap_bins(run, os.environ["BUZZ_SHELL_BIN"], ["buzz-files", "buzz-settings", "buzz-task"] if os.path.exists(os.environ["BUZZ_SHELL_BIN"] + "/buzz-task") else ["buzz-files", "buzz-settings"])
    def clip(name, want):
        # se pega en el editor, que está detrás, y se mira lo guardado
        key("ctrl-c"); time.sleep(.4); key("alt-tab"); time.sleep(.5); key("ctrl-a", "ctrl-v", "ctrl-s"); time.sleep(.6); key("alt-tab"); time.sleep(.5); run(name, f"x=$(cat ~/pega.txt); echo \"[$x]\"; [ \"$x\" = '{want}' ]")
    run("abrir", "mkdir -p ~/c; touch ~/pega.txt; (buzz-edit ~/pega.txt >/tmp/e.log 2>&1 &); sleep 5; echo 1 > ~/c/informe.txt; echo 2 > ~/c/otro.txt; (buzz-files ~/c >/tmp/f.log 2>&1 &); sleep 5; pgrep -x buzz-files"); key("meta_l-up"); time.sleep(1)
    X, Y = 1032, 56   # principio del texto del buscador, con la ventana maximizada
    key(*"uno", "spc", *"dostres", "spc", *"cuatro"); shot("c0-escrito")
    ims = []
    for i in range(8):
        shot(f"c1-parpadeo{i}"); time.sleep(.21)
        ims.append(subprocess.run(["convert", f"{W}/c1-parpadeo{i}.ppm", "-crop", "240x24+1026+44", "+repage", "rgb:-"], capture_output=True).stdout)
    n = len(set(ims)); print("imágenes distintas del cursor:", n); run.bad += [] if n == 2 else ["parpadeo"]
    click(X + 45, Y, n=2); shot("c2-doble"); clip("doble-clic", "dostres")
    click(X + 45, Y, n=3); clip("triple-clic", "uno dostres cuatro")
    click.drag(X + 140, Y, X - 40, Y, "c3-arrastrar"); clip("arrastrar", "uno dostres cuatro")
    key("home", "shift-right", "shift-right", "shift-right"); clip("mayus-flechas", "uno")
    key("x", "ctrl-a"); clip("sustituir", "x dostres cuatro")
    key("end", "ctrl-backspace", "ctrl-left", "delete", "ctrl-a"); clip("borrar-palabra", "x ostres ")
    key("ctrl-z", "ctrl-z", "ctrl-a"); clip("deshacer", "x dostres cuatro")
    key("ctrl-a", "ctrl-x", *"otro", "left", "left", "ctrl-v", "ctrl-a"); clip("cortar-y-pegar", "otx dostres cuatroro")
    click(X + 20, Y, "right"); time.sleep(.5); shot("c4-menu"); key("esc"); key("esc"); time.sleep(.5); shot("c5-vacio")
    # con un archivo elegido, las teclas vuelven a ser de la lista
    key("down", "f2"); time.sleep(.6); shot("c6-renombrar"); key(*"nuevo", "ret"); time.sleep(.8); run("renombrar-sin-extension", "ls ~/c; [ -f ~/c/nuevo.txt ]")
    key("down", "ctrl-c", "ctrl-v"); time.sleep(1.5); run("pegar-archivo", "ls ~/c; [ $(ls ~/c | wc -l) = 3 ]")
    key("ctrl-l"); time.sleep(.5); shot("c7-ruta"); clip("ruta-seleccionada", "/home/tester/c"); key(*"/tmp".replace("/", "") ); key("esc")
    run("sin-fallos", "cat /tmp/f.log; ! grep -ai panick /tmp/f.log; pgrep -x buzz-files"); key("alt-f4")
    run("ajustes", "(buzz-settings >/tmp/s.log 2>&1 &); sleep 5; pgrep -x buzz-settings"); key("meta_l-up"); time.sleep(1); shot("c8-ajustes")
    print(f"CAMPOS_FAIL {run.bad}" if run.bad else "CAMPOS_OK"); p.kill(); sys.exit(1 if run.bad else 0)

def agenda():
    """Notas, reloj y calendario: escribir, guardar, alarma y aviso de verdad con las apps cerradas. BUZZ_SHELL_BIN=binarios nuevos"""
    p, run, shot, click, key = desk("agenda.log"); swap_bins(run, os.environ["BUZZ_SHELL_BIN"], ["buzz-notes", "buzz-clock", "buzz-calendar", "buzz-cloud", "buzz-session"])
    def typ(t):
        for ch in t: monitor_fast(f"{W}/mon.sock", "sendkey " + {" ": "spc", ".": "dot", ":": "shift-dot", "/": "shift-7", "\n": "ret", ",": "comma"}.get(ch, ch)); time.sleep(.04)
        time.sleep(.3)
    run("notas", "(buzz-notes >/tmp/n.log 2>&1 &); sleep 4; pgrep -x buzz-notes")
    typ("lista de la compra\npan y leche\n\nesta es una linea larga para comprobar que el texto salta solo al llegar al borde de la ventana y sigue debajo sin cortar palabras"); key("shift-up"); time.sleep(.4); shot("n1-nota")
    key("end"); key("ctrl-n"); typ("segunda"); time.sleep(1.5); shot("n2-dos"); key("alt-f4"); time.sleep(1)
    run("guardadas", "grep -o 'lista de la compra' ~/.local/share/buzzster/datos/notas.json && grep -o segunda ~/.local/share/buzzster/datos/notas.json && stat -c %a ~/.local/share/buzzster/datos/notas.json | grep -x 600")
    run("calendario", "(buzz-calendar >/tmp/c.log 2>&1 &); sleep 4; pgrep -x buzz-calendar"); key("ret"); time.sleep(.6); typ("dentista"); key("tab"); key("tab"); typ("23:50"); key("tab"); key("tab"); typ("calle mayor 5"); shot("c1-evento"); key("ret"); time.sleep(1); shot("c2-mes"); key("alt-f4"); time.sleep(1)
    run("evento", "grep -o dentista ~/.local/share/buzzster/datos/calendario.json")
    run("reloj", "(buzz-clock >/tmp/r.log 2>&1 &); sleep 4; pgrep -x buzz-clock"); shot("r1-alarmas"); key("alt-f4"); time.sleep(1)
    # alarma y aviso dentro de un momento, con todo cerrado
    run("poner", "D=$(date -d '+20 sec' +%H:%M:%S); mkdir -p ~/.config; printf '[{\"id\":\"a1\",\"hora\":\"%s\",\"nombre\":\"Despierta\",\"activa\":true,\"desde\":%s}]' $D $(date +%s) > ~/.config/buzz-clock.json; sed -i 's/23:50:00/'$(date -d '+10 min 12 sec' +%H:%M:%S)/ ~/.local/share/buzzster/datos/calendario.json; grep -c dentista ~/.local/share/buzzster/datos/calendario.json")
    time.sleep(17); shot("v1-aviso"); run("suena", "for i in $(seq 20); do pgrep -f 'buzz-clock --alarm' && break; sleep 1; done; pgrep -f 'buzz-clock --alarm'; sleep 2; ls -la $XDG_RUNTIME_DIR/buzz-alarma.wav"); shot("v2-alarma")
    key("esc"); time.sleep(1); run("una-vez", "! pgrep -f 'buzz-clock --alarm'; grep -q '\"activa\": false' ~/.config/buzz-clock.json; sleep 5; ! pgrep -f 'buzz-clock --alarm'"); run("sin-fallos", "! grep -ai panick /tmp/[ncr].log")
    print(f"AGENDA_FAIL {run.bad}" if run.bad else "AGENDA_OK"); p.kill(); sys.exit(1 if run.bad else 0)

def dispositivos():
    """USB, impresoras, carpetas de Windows y Bluetooth tras actualizar a los paquetes nuevos (kernel buzzos6). BUZZ_NEXT=repo/next, BUZZ_SHELL_BIN=binarios nuevos (con prueba/)"""
    import atexit, shutil
    bpm = "/root/lfs/buzzos/target/x86_64-unknown-linux-musl/release/bpm"; repo = f"{W}/repo"; shutil.rmtree(repo, ignore_errors=True); os.makedirs(repo + "/core")
    for d in ["/mnt/lfs/var/lib/bpm/repo/core", os.environ["BUZZ_NEXT"]]:
        for f in os.listdir(d):
            if not f.endswith(".bpk"): continue
            n = f.rsplit("-", 3)[0]
            for o in os.listdir(repo + "/core"):
                if o.rsplit("-", 3)[0] == n: os.remove(f"{repo}/core/{o}")
            os.symlink(os.path.realpath(f"{d}/{f}"), f"{repo}/core/{f}")
    subprocess.run([bpm, "repo-index", repo + "/core", "--name", "core", "--sign", "/root/lfs/keys/buzzos.key"], check=True, stdout=subprocess.DEVNULL)
    with socket.socket() as t: t.bind(("127.0.0.1", 0)); rp = t.getsockname()[1]
    r = subprocess.Popen([sys.executable, "-m", "http.server", str(rp), "--bind", "127.0.0.1", "-d", repo], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); atexit.register(r.kill)
    usb = f"{W}/usb.img"; open(usb, "wb").truncate(64 << 20)
    p, run, shot, click, key = desk("dispositivos.log", ["-device", "qemu-xhci,id=x", "-drive", f"if=none,id=u,file={usb},format=raw", "-device", "usb-storage,bus=x.0,drive=u"])
    def typ(t):
        for ch in t: monitor_fast(f"{W}/mon.sock", "sendkey " + {" ": "spc", ".": "dot", "\n": "ret", "\\": "ralt-grave_accent", ":": "shift-dot", "/": "shift-7"}.get(ch, ch)); time.sleep(.04)
        time.sleep(.3)
    run("repo", f"for i in $(seq 60); do ip -4 route | grep -q default && break; sleep 1; done; export PS1='$ '; su_() {{ echo tester | sudo -S -p '' \"$@\"; }}; sed 's#^url = .*#url = \"http://10.0.2.2:{rp}/core\"#' /etc/bpm.conf > /tmp/c; su_ cp /tmp/c /etc/bpm.conf; su_ bpm update")
    run("actualizar", "su_ bpm upgrade -y 2>&1 | tail -6; su_ bpm install -y cups cups-filters ipp-usb bluez bluez-alsa 2>&1 | tail -3; bpm list | grep -E '^(linux|cups|bluez|ghostscript) '", 600)
    B = os.environ["BUZZ_SHELL_BIN"]; swap_bins(run, B, ["buzz-shell", "buzz-files", "buzz-printers", "buzz-usb", "buzz-settings", "badmin"])
    run("ajustes", "su_ chown root:wheel /usr/bin/badmin; su_ chmod 4750 /usr/bin/badmin; ls -la /usr/bin/badmin")
    with socket.socket() as t: t.bind(("127.0.0.1", 0)); fp = t.getsockname()[1]
    f = subprocess.Popen([sys.executable, "-m", "http.server", str(fp), "--bind", "127.0.0.1", "-d", f"{B}/prueba"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); atexit.register(f.kill); time.sleep(1.5)
    run("kernel", f"uname -r | grep buzzos6; cd /tmp; for x in prueba-impresion.pdf doc.pdf btvirt; do curl -fsS -O http://10.0.2.2:{fp}/$x || false; done; su_ install -Dm644 prueba-impresion.pdf /usr/share/buzzos/prueba-impresion.pdf && chmod +x btvirt; r=$?; cd; [ $r = 0 ]")
    # --- USB
    run("imagen", "dd if=/dev/urandom of=/tmp/img.img bs=1M count=4 2>/dev/null; printf '\\x80\\x00\\x00\\x00\\x83' | dd of=/tmp/img.img bs=1 seek=446 conv=notrunc 2>/dev/null; printf '\\x55\\xaa' | dd of=/tmp/img.img bs=1 seek=510 conv=notrunc 2>/dev/null; lsblk -o NAME,TRAN,SIZE; dmesg | grep -iE 'usb|xhci|scsi| sd' | tail -15")
    run("no-sistema", "! badmin write-image /dev/vda 4194304 < /tmp/img.img")
    run("graba", "badmin write-image /dev/sda 4194304 < /tmp/img.img | tail -2; su_ cmp -n 4194304 /tmp/img.img /dev/sda")
    run("abre-usb", "(buzz-usb /tmp/img.img >/tmp/u.log 2>&1 &); sleep 4; pgrep -x buzz-usb"); shot("u1-usb"); key("alt-f4"); time.sleep(1)
    # --- impresoras
    run("cups", "su_ bsvc start cups; sleep 1; lpstat -r; mkdir -p /tmp/spool; (ippeveprinter -p 8631 -d /tmp/spool -k -f application/pdf,image/pwg-raster,image/urf -n localhost 'Impresora de prueba' >/tmp/ipp.log 2>&1 &); for i in $(seq 20); do ipptool -q ipp://localhost:8631/ipp/print get-printer-attributes.test && break; sleep 1; done; cat /tmp/ipp.log | tail -5; ipptool -tv ipp://localhost:8631/ipp/print get-printer-attributes.test | tail -2")
    run("agrega", "badmin printer add Prueba ipp://localhost:8631/ipp/print everywhere 'Impresora de prueba'; badmin printer default Prueba; lpstat -v -d")
    run("abre-imp", "(buzz-printers >/tmp/i.log 2>&1 &); sleep 8; pgrep -x buzz-printers"); shot("i1-impresoras")
    run("imprime", "lp -d Prueba /usr/share/buzzos/prueba-impresion.pdf; for i in $(seq 40); do [ -z \"$(lpstat -o)\" ] && break; sleep 1; done; lpstat -o; ls -la /tmp/spool; ls /tmp/spool | grep -q .", 90)
    key("alt-f4"); time.sleep(1); run("dialogo", "(buzz-printers --print /tmp/doc.pdf >/tmp/i2.log 2>&1 &); sleep 5; pgrep -x buzz-printers"); shot("i2-imprimir"); key("ret"); time.sleep(3); shot("i3-enviado")
    run("enviado", "for i in $(seq 40); do [ -z \"$(lpstat -o)\" ] && break; sleep 1; done; ls /tmp/spool | wc -l; [ $(ls /tmp/spool | wc -l) -ge 2 ]", 90); key("alt-f4"); time.sleep(1)
    # --- carpetas de Windows: aquí no hay servidor; los errores tienen que ser claros
    run("smb-error", "printf 'x' | badmin smb-mount 10.0.2.2 compartida ana '' '' 2>&1 | grep -i 'no responde'")
    run("abre-files", "(buzz-files >/tmp/f.log 2>&1 &); sleep 4; pgrep -x buzz-files"); key("ctrl-l"); typ("//10.0.2.2/compartida\n"); time.sleep(1.5); shot("s1-dialogo"); typ("ana"); key("ret"); time.sleep(6); shot("s2-error"); key("esc"); key("alt-f4"); time.sleep(1)
    # --- Bluetooth: dos adaptadores simulados; el segundo hace de auriculares
    run("bt", "su_ modprobe hci_vhci; (su_ /tmp/btvirt -l2 >/tmp/bt.log 2>&1 &); sleep 2; su_ bsvc start bluetooth; sleep 2; bluetoothctl list")
    run("bt-otro", "A=$(bluetoothctl list | awk '{print $2}' | sort | tail -1); printf 'select %s\\nsystem-alias Cascos de prueba\\npower on\\npairable on\\ndiscoverable on\\n' $A | bluetoothctl >/dev/null; sleep 1; bluetoothctl list")
    run("abre-bt", "(buzz-settings --page bluetooth >/tmp/s.log 2>&1 &); sleep 12; pgrep -x buzz-settings"); shot("b1-bluetooth")
    run("registro", "grep -ai 'panick' /tmp/*.log; ls ~/.local/state/buzzos/fallos 2>/dev/null; true")
    print(f"DISPOSITIVOS_FAIL {run.bad}" if run.bad else "DISPOSITIVOS_OK"); p.kill(); sys.exit(1 if run.bad else 0)

def grabar():
    """Grabar la pantalla, visor de PDF y buscar dentro de los archivos. BUZZ_SHELL_BIN=binarios nuevos (con doc.pdf y cifrado.pdf)"""
    import atexit
    B = os.environ["BUZZ_SHELL_BIN"]; p, run, shot, click, key = desk("grabar.log"); swap_bins(run, B, ["buzz-shell", "buzz-snip", "buzz-pdf", "buzz-files"])
    with socket.socket() as t: t.bind(("127.0.0.1", 0)); rp = t.getsockname()[1]
    r = subprocess.Popen([sys.executable, "-m", "http.server", str(rp), "--bind", "127.0.0.1", "-d", f"{B}/prueba"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); atexit.register(r.kill)
    def typ(t):
        for ch in t: monitor_fast(f"{W}/mon.sock", "sendkey " + {" ": "spc", ".": "dot", "\n": "ret"}.get(ch, ch)); time.sleep(.04)
        time.sleep(.3)
    run("archivos", f"cd; mkdir -p Documentos/trabajo/viejo; for f in doc cifrado; do curl -fsS -o Documentos/trabajo/$f.pdf http://10.0.2.2:{rp}/$f.pdf || false; done; echo 'la clausula escondida esta aqui' > Documentos/trabajo/viejo/apuntes.txt; echo nada > Documentos/otro.txt")
    V = "~/Vídeos/Grabaciones\\ de\\ pantalla"; probe = "ffprobe -v error -select_streams v -show_entries stream=codec_name,width,height,nb_frames:format=duration -of csv=p=0"
    key("meta_l-alt-r"); time.sleep(1.5); run("algo", "(buzz-files ~/Documentos >/tmp/f.log 2>&1 &); sleep 3; pgrep -x buzz-files"); shot("g1-grabando"); time.sleep(2); key("meta_l-alt-r"); time.sleep(4); shot("g2-guardada")
    run("video", f"ls -la {V}; {probe} {V}/*.mp4 | tee /tmp/v; grep -q 'h264,1280,800' /tmp/v && [ $(sed -n 2p /tmp/v | cut -d. -f1) -ge 5 ] && ! pgrep -x ffmpeg")
    run("fotograma", f"ffmpeg -v error -y -sseof -1 -i {V}/*.mp4 -frames:v 1 /tmp/g.png && base64 -w0 /tmp/g.png | head -c 100 >/dev/null; mkdir -p /tmp/sube; curl -fsS -o /dev/null http://10.0.2.2:{rp}/doc.pdf; stat -c %s /tmp/g.png")
    # buscar: primero por nombre y con Intro dentro de los archivos
    typ("clausula escondida"); shot("b1-nombre"); key("ret"); time.sleep(3); shot("b2-dentro"); run("sin-caidas", "pgrep -x buzz-files && ! grep -ai panick /tmp/f.log"); key("alt-f4"); time.sleep(1)
    run("pdf", "(buzz-pdf ~/Documentos/trabajo/doc.pdf >/tmp/p.log 2>&1 &); sleep 4; pgrep -x buzz-pdf"); shot("p1-pdf"); key("ctrl-f"); typ("escondida"); time.sleep(2); shot("p2-buscar"); key("esc"); key("ctrl-minus" if False else "ctrl-0"); key("end"); time.sleep(1.5); shot("p3-final"); key("alt-f4"); time.sleep(1)
    run("cifrado", "(buzz-pdf ~/Documentos/trabajo/cifrado.pdf >/tmp/p2.log 2>&1 &); sleep 4; pgrep -x buzz-pdf"); typ("mala\n"); time.sleep(1); shot("p4-mala"); typ("clave\n"); time.sleep(2); shot("p5-abierto"); run("sin-caidas-pdf", "! grep -ai panick /tmp/p.log /tmp/p2.log"); key("alt-f4"); time.sleep(1)
    # zona elegida con el ratón y parar desde la barra de tareas
    key("meta_l-shift-r"); time.sleep(1.5); shot("g3-elegir"); click.drag(300, 200, 701, 501); time.sleep(3); shot("g4-zona"); key("meta_l-alt-r"); time.sleep(4); run("zona", f"for f in {V}/*.mp4; do {probe} \"$f\"; done | tee /tmp/z; ls {V} | wc -l")
    run("registro", "grep -ai 'grabaci\\|panick' $XDG_RUNTIME_DIR/buzz-shell.log; true")
    print(f"GRABAR_FAIL {run.bad}" if run.bad else "GRABAR_OK"); p.kill(); sys.exit(1 if run.bad else 0)

def passw():
    """Buzz Pass e informes de fallos. Antes: logs/backend.sh up. BUZZ_SHELL_BIN=binarios nuevos"""
    import atexit
    with socket.socket() as t: t.bind(("127.0.0.1", 0)); sp = t.getsockname()[1]
    db = "vm" + os.urandom(6).hex(); srv = subprocess.Popen(["/root/lfs/logs/buzzster-prueba", "-listen", f"127.0.0.1:{sp}"], env={**os.environ, "BUZZSTER_TEST_NAME": db}); atexit.register(srv.kill)
    p, run, shot, click, key = desk("pass.log"); run.console.send(f"echo tester | sudo -S sh -c 'echo server=http://10.0.2.2:{sp} > /etc/buzzster.conf'\n"); time.sleep(1)
    swap_bins(run, os.environ["BUZZ_SHELL_BIN"], ["buzz-shell", "buzz-pass", "buzz-notes", "buzz-report", "buzz-calc", "buzz-cloud", "buzz-session"])
    def typ(t):
        for ch in t: monitor_fast(f"{W}/mon.sock", "sendkey " + {" ": "spc", ".": "dot", "\n": "ret"}.get(ch, ch)); time.sleep(.04)
        time.sleep(.3)
    run("abre", "printf 'name,url,username,password\\nCorreo,https://correo.prueba.test/x,ana,clavedelcorreo\\n' > ~/Descargas/claves.csv; (buzz-pass >/tmp/p.log 2>&1 &); sleep 4; pgrep -x buzz-pass"); shot("p0-crear")
    typ("corta\n"); typ("corta\n"); time.sleep(.5); shot("p1-corta"); key("ctrl-a"); typ("maestra larga"); key("shift-tab"); typ("maestra larga\n"); time.sleep(.3); typ("\n"); time.sleep(5); shot("p2-vacia")
    key("ctrl-n"); time.sleep(.5); typ("banco"); key("tab"); typ("ana"); key("tab"); typ("secretobanco"); key("tab"); key("tab"); typ("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ".lower()); shot("p3-editar"); typ("\n"); time.sleep(1.5); shot("p4-ficha")
    run("cifrado", "F=~/.local/share/buzzster/datos/boveda.json; stat -c %a $F | grep -x 600 && ! grep -iE 'banco|secreto|ana' $F"); run("opaco", "! cat /proc/$(pgrep -x buzz-pass)/environ 2>/dev/null | grep -q .")
    run("abierta", "cat /tmp/p.log"); shot("p5")
    # copiar desde la ficha (botón de la fila Contraseña), Win+V no lo enseña y a los 30 s ya no está
    N = "~/.local/share/buzzster/datos/notas.json"; run("notas", "(buzz-notes >/tmp/n.log 2>&1 &); sleep 4; pgrep -x buzz-notes"); key("alt-tab"); time.sleep(1); click(1016, 250); time.sleep(.5); shot("p6-copiado"); key("alt-tab"); time.sleep(1); key("ctrl-v"); time.sleep(2); run("copiado", f"grep -o secretobanco {N} | wc -l | grep -x 1"); key("meta_l-v"); time.sleep(1); shot("p7-winv"); key("esc"); time.sleep(31); key("ctrl-v"); time.sleep(2); run("borrado", f"grep -o secretobanco {N} | wc -l | grep -x 1"); shot("p7b-notas")
    key("alt-f4"); time.sleep(1.5); key("ctrl-l"); time.sleep(1); shot("p8-cerrado"); typ("no es esta\n"); time.sleep(4); shot("p9-mala")
    run("cierra", "pkill -x buzz-pass; sleep 1"); run("fallo", "(BUZZ_DEMO_PANIC=1 buzz-calc >/dev/null 2>&1 &); for i in $(seq 20); do pgrep -x buzz-report && break; sleep 1; done; pgrep -x buzz-report; cat ~/.local/state/buzzos/fallos/*.txt | head -5; ! grep -rq $HOME ~/.local/state/buzzos/fallos"); time.sleep(3); shot("f0-informe")
    def rep(): return subprocess.run(["bash", "/root/lfs/logs/backend.sh", "psql", db, "-tAc", "select app,left(body,60) from reports"], capture_output=True, text=True).stdout
    if rep().strip(): run.bad.append("enviado sin permiso")
    click(*[int(v) for v in os.environ.get("BUZZ_ENVIAR", "419,533").split(",")]); time.sleep(3); shot("f1-enviado"); r = rep(); print("informes:", r); run.bad += [] if r.startswith("buzz-calc") else ["informe"]; run("limpio", "! ls ~/.local/state/buzzos/fallos/*.txt 2>/dev/null")
    print(f"PASS_FAIL {run.bad}" if run.bad else "PASS_OK"); p.kill(); sys.exit(1 if run.bad else 0)

def tienda():
    """Estadísticas: código de tienda en el instalador (demo), aviso diario desde el equipo y panel del servidor. Antes: logs/backend.sh up. BUZZ_SHELL_BIN=binarios nuevos"""
    import atexit, re, urllib.request, base64
    with socket.socket() as t: t.bind(("127.0.0.1", 0)); sp = t.getsockname()[1]
    srv = subprocess.Popen(["/root/lfs/logs/buzzster-prueba", "-listen", f"127.0.0.1:{sp}"], env={**os.environ, "BUZZSTER_TEST_NAME": "vm" + os.urandom(6).hex(), "BUZZSTER_ADMIN": "clave del panel"}); atexit.register(srv.kill); time.sleep(4)
    class No(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, *a): return None
    op = urllib.request.build_opener(No)
    def panel(path="/panel", data=None):
        r = urllib.request.Request(f"http://127.0.0.1:{sp}{path}", data, {"Authorization": "Basic " + base64.b64encode(b"a:clave del panel").decode(), "Sec-Fetch-Site": "same-origin"})
        try: return op.open(r).read().decode()
        except urllib.error.HTTPError as e: return "" if e.code == 303 else sys.exit(f"panel: {e.code}")
    panel(data="do=add&name=Informática Pepe&contact=Pepe&euros=10".encode()); code = re.search(r"<code>(.{9})</code>", panel())[1]
    p, run, shot, click, key = desk("tienda.log"); run.console.send(f"echo tester | sudo -S sh -c 'echo server=http://10.0.2.2:{sp} > /etc/buzzster.conf'\n"); time.sleep(1)
    swap_bins(run, os.environ["BUZZ_SHELL_BIN"], ["buzz-installer", "buzz-settings", "buzz-cloud", "buzz-session"])
    def typ(t):
        for ch in t: monitor_fast(f"{W}/mon.sock", "sendkey " + {"-": "slash"}.get(ch, ch.lower())); time.sleep(.05)
        time.sleep(.4)
    run("bienvenida", "(BUZZ_DEMO=1 buzz-installer >/tmp/i.log 2>&1 &); sleep 4; pgrep -x buzz-installer"); shot("t00-bienvenida"); run("cierra", "pkill -x buzz-installer; sleep 1")
    run("instalador", "(BUZZ_DEMO=1 BUZZ_DEMO_PAGE=t buzz-installer >/tmp/i.log 2>&1 &); sleep 5; pgrep -x buzz-installer"); shot("t0-resumen"); typ("aaaa"); shot("t1-a-medias"); key("ret"); time.sleep(1); shot("t1b-intro"); key("ctrl-a"); typ("aaaaaaaa"); time.sleep(1.5); shot("t2-no-existe"); key("ctrl-a"); typ(code.replace("-", "")); time.sleep(2); shot("t3-tienda"); run("cerrar", "pkill -x buzz-installer; ! grep -i panick /tmp/i.log")
    run("equipo", f"printf 'id=%064d\\ntienda={code}\\nnombre=Informática Pepe\\nvirtual=0\\nenviar=1\\n' 7 | su_ tee /etc/buzzster-instalacion >/dev/null; printf 'id=%064d\\ntienda={code}\\nnombre=Informática Pepe\\nvirtual=0\\nenviar=1\\n' 7 > /tmp/x; echo tester | sudo -S cp /tmp/x /etc/buzzster-instalacion; cat /etc/buzzster-instalacion; pkill -x buzz-cloud; (buzz-cloud >/dev/null 2>&1 &); for i in $(seq 40); do grep -q estadisticas_dia ~/.config/buzzster.conf && break; sleep 1; done; grep estadisticas_dia ~/.config/buzzster.conf", 70)
    h = panel(); open(f"{W}/panel.html", "w").write(h); c = panel("/panel/instalaciones.csv"); print(c); run.bad += [] if "Informática Pepe" in c and "en espera" in c and c.count("\n") == 2 else ["panel"]
    run("ajustes", "(buzz-settings --page accounts >/tmp/s.log 2>&1 &); sleep 4"); shot("t4-ajustes")
    print(f"TIENDA_FAIL {run.bad}" if run.bad else "TIENDA_OK"); p.kill(); sys.exit(1 if run.bad else 0)

def cuenta():
    """Cuenta de Buzzster contra el servidor en Go (en el anfitrión): registro en Configuración, carpeta de la nube, móvil, cerrar sesión. BUZZ_SHELL_BIN=binarios nuevos"""
    import atexit, shutil
    B = os.environ["BUZZ_SHELL_BIN"]; name = "vm" + os.urandom(6).hex(); d = f"/var/tmp/buzzster-prueba/s3/{name}"  # antes: logs/backend.sh up
    serve = lambda: subprocess.Popen(["/root/lfs/logs/buzzster-prueba", "-listen", f"127.0.0.1:{sp}"], env={**os.environ, "BUZZSTER_TEST_NAME": name})
    with socket.socket() as t: t.bind(("127.0.0.1", 0)); sp = t.getsockname()[1]
    srv = serve(); atexit.register(srv.kill)
    p, run, shot, click, key = desk("cuenta.log")
    names = ["buzz-settings", "buzz-files", "buzz-drop", "buzz-cloud", "buzz-session"] + (["buzz-shell"] if os.path.exists(B + "/buzz-shell") else [])
    run.console.send(f"echo tester | sudo -S sh -c 'echo server=http://10.0.2.2:{sp} > /etc/buzzster.conf'\n"); time.sleep(1)
    swap_bins(run, B, names)
    def typ(t):
        for ch in t: monitor_fast(f"{W}/mon.sock", "sendkey " + {" ": "spc", ".": "dot", "@": "alt_r-2", "-": "slash"}.get(ch, ch)); time.sleep(.07)
        time.sleep(.3)
    run("servicio", "pgrep -x buzz-cloud && buzz-cloud status && buzz-cloud status | grep -q 'sin cuenta'")
    run("ajustes", "(buzz-settings --page accounts >/tmp/s.log 2>&1 &); sleep 5; pgrep -x buzz-settings"); key("meta_l-up"); time.sleep(1.5); shot("a0-cuentas")
    click(1172, 291); time.sleep(1); shot("a1-crear")
    typ("ana"); key("tab"); typ("ana@ejemplo.org"); key("tab"); typ("caballo correcto"); key("tab"); typ("caballo mal"); key("ret"); time.sleep(1); shot("a2-no-coinciden")
    key("ctrl-a"); typ("caballo correcto"); key("ret"); time.sleep(6); shot("a3-codigo")
    if os.environ.get("BUZZ_HASTA") == "1": print("CUENTA_PARADA"); p.kill(); sys.exit(0)
    run("aun-no-guardada", "! ls ~/.local/share/buzzster/sesion 2>/dev/null")
    print(f"CUENTA_A {run.bad}"); run.stage = (srv, d, sp)
    W_, H_ = 1280, 800
    for y in (460, 480, 500, 520): pass
    pos = json_pos("cuenta")
    click(*pos["guardado"]); click(*pos["continuar"]); time.sleep(3); shot("a4-dentro")
    run("sesion", "stat -c '%a %U' ~/.local/share/buzzster/sesion | grep -x '600 tester'")
    if run.bad: print(f"CUENTA_FAIL {run.bad}"); p.kill(); sys.exit(1)
    run("nube", "for i in $(seq 25); do [ -d ~/TwoDrive ] && break; sleep 1; done; echo hola > ~/TwoDrive/uno.txt; head -c 20000000 /dev/urandom > ~/TwoDrive/dos.bin; for i in $(seq 45); do buzz-cloud status | grep -q 'al dia' && [ $(grep -o hash ~/.local/share/buzzster/nube.json 2>/dev/null | wc -l) -ge 4 ] && break; sleep 1; done; buzz-cloud status; grep -o '\"path\":\"[^\"]*' ~/.local/share/buzzster/nube.json | sort -u | grep -c . | grep -x 2", 120)
    n = sum("xl.meta" in f for _, _, f in os.walk(d)); print("trozos en el servidor:", n); run.bad += [] if n == 4 else ["trozos"]
    blob = b"".join(open(os.path.join(a, x), "rb").read() for a, _, f in os.walk(d) for x in f); run.bad += ["sin-cifrar"] if b"hola\n" in blob else []
    time.sleep(1); shot("a5-ajustes"); key("alt-f4"); time.sleep(.5)
    run("explorador", "(buzz-files >/tmp/f.log 2>&1 &); sleep 4"); key("meta_l-up"); time.sleep(1); shot("a6-explorador"); key("alt-f4")
    run("drop", "(buzz-drop ~/TwoDrive/uno.txt >/tmp/d.log 2>&1 &); sleep 5; pgrep -x buzz-drop"); shot("a7-drop")
    click(*pos["movil"]); time.sleep(2); shot("a8-qr"); run("puerto", "su_ bfw status 2>/dev/null | grep -c 8787; ss -ltn 2>/dev/null | grep 8787 || grep -i :2253 /proc/net/tcp"); key("alt-f4"); time.sleep(1.5); run("puerto-cerrado", "! grep -i :2253 /proc/net/tcp; ! su_ cat /etc/bfw.conf | grep 8787")
    run("offline", "true"); srv.kill(); time.sleep(1); run("sin-servidor", "echo tres > ~/TwoDrive/tres.txt; sleep 16; buzz-cloud status; buzz-cloud status | grep -q 'sin conexion'", 60)
    srv2 = serve(); atexit.register(srv2.kill)
    run("vuelve", "for i in $(seq 40); do buzz-cloud status | grep -q 'al dia' && grep -q tres.txt ~/.local/share/buzzster/nube.json && break; sleep 1; done; buzz-cloud status; grep -q tres.txt ~/.local/share/buzzster/nube.json", 80)
    run("sin-fallos", "! grep -ai panick /tmp/s.log /tmp/f.log /tmp/d.log; grep -h . /tmp/d.log | tail -3; pgrep -x buzz-cloud")
    print(f"CUENTA_FAIL {run.bad}" if run.bad else "CUENTA_OK"); p.kill(); sys.exit(1 if run.bad else 0)

def json_pos(k):
    """Dónde pulsar en cada captura (1280×800)"""
    return {"cuenta": {"guardado": (336, 537), "continuar": (372, 579), "movil": (870, 490)}}[k]

def seguridad():
    """Actualización real con punto de restauración, kernel nuevo, cortafuegos visto desde fuera, hora por internet, copias a un USB y vuelta atrás con kernel incluido"""
    import atexit, shutil, urllib.request
    bpm = "/root/lfs/buzzos/target/x86_64-unknown-linux-musl/release/bpm"; repo = f"{W}/repo"; shutil.rmtree(repo, ignore_errors=True); os.makedirs(repo + "/core")
    d = os.environ.get("BUZZ_NEXT", "/mnt/lfs/var/lib/bpm/repo/core")
    for f in os.listdir(d):
        if f.endswith(".bpk"): os.symlink(f"{d}/{f}", f"{repo}/core/{f}")
    subprocess.run([bpm, "repo-index", repo + "/core", "--name", "core", "--sign", "/root/lfs/keys/buzzos.key"], check=True, stdout=subprocess.DEVNULL)
    def port():
        with socket.socket() as t: t.bind(("127.0.0.1", 0)); return t.getsockname()[1]
    rp, fp = port(), port()
    r = subprocess.Popen([sys.executable, "-m", "http.server", str(rp), "--bind", "127.0.0.1", "-d", repo], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); atexit.register(r.kill)
    usb = f"{W}/usb.img"; subprocess.run(["truncate", "-s", "300M", usb]); subprocess.run(["mkfs.vfat", "-F", "32", "-n", "COPIAS", usb], check=True, stdout=subprocess.DEVNULL)
    global qemu; plain = qemu
    def qemu(extra, a, b): return plain(extra + ["-netdev", f"user,id=n9,net=10.0.9.0/24,hostfwd=tcp:127.0.0.1:{fp}-:9999", "-device", "e1000,netdev=n9", "-device", "qemu-xhci", "-drive", f"if=none,id=u1,file={usb},format=raw", "-device", "usb-storage,drive=u1,removable=on"], a, b)
    p, run, shot, click, key = desk("seguridad.log"); qemu = plain
    def outside():
        try: return urllib.request.urlopen(f"http://127.0.0.1:{fp}/", timeout=4).status == 200
        except Exception: return False
    def check(name, ok): print(f"--- {name} -> {0 if ok else 1}\n"); run.bad.extend([] if ok else [name])
    web = "cd /tmp; mkdir -p web; (cd web; setsid python3 -m http.server 9999 >/dev/null 2>&1 &); sleep 1.5; cd"
    reboot = lambda: (run("sync", "sync"), run.console.send("su_ reboot\n"), time.sleep(8), run.login())
    run("repo", f"for i in $(seq 60); do ip -4 route | grep -q default && break; sleep 1; done; export PS1='$ '; su_() {{ echo tester | sudo -S -p '' \"$@\"; }}; sed 's#https://bpk.buzzster.xyz#http://10.0.2.2:{rp}#' /etc/bpm.conf > /tmp/c; su_ cp /tmp/c /etc/bpm.conf; su_ bpm update 2>&1 | grep actualizado; uname -r > ~/k0; cat ~/k0", 100)
    run("antes-abierto", web); check("desde-fuera-sin-cortafuegos", outside())
    # con el bpm ya publicado se actualizan primero las herramientas; con el nuevo, el resto: ese ya tiene punto de restauración
    run("herramientas", "su_ bpm install -y bpm buzzboot 2>&1 | tail -4; bpm --help | grep -i rollback", 90)
    run("actualizar", "su_ bpm upgrade -y 2>&1 | tail -22; su_ bpm history; cat /var/lib/bpm/undo.titulo | grep actualización", 240); reboot()
    run("kernel", "uname -r; [ $(uname -r) != $(cat ~/k0) ] && su_ bpm check | tail -1 | grep presentes")
    run("servicios", "su_ bfw status; su_ bsvc status btime; su_ nft list table inet buzzos | head -30; su_ bfw status | grep -q ': activo'")
    run("salida", "curl -fsS -m 10 -o /dev/null https://www.kernel.org/ && ping -c1 -W3 10.0.2.2 | grep '1 received'; ip -4 -br addr")
    run("servidor", web + "; curl -sI -m 3 http://127.0.0.1:9999/ | head -1 | grep 200"); check("bloqueado-desde-fuera", not outside())
    run("permitir", "su_ bfw allow 9999/tcp"); check("permitido-desde-fuera", outside())
    run("quitar", "su_ bfw deny 9999/tcp"); check("bloqueado-otra-vez", not outside())
    run("por-ajustes", "badmin firewall allow 8080 && badmin firewall deny rdp && ! badmin firewall allow '80;x' && cat /etc/bfw/bfw.conf && grep -q permitir=8080 /etc/bfw/bfw.conf")
    run("apagar", "badmin firewall off"); check("abierto-apagado", outside()); run("encender", "badmin firewall on"); check("cerrado-encendido", not outside())
    run("hora-sola", "for i in $(seq 40); do btime status && break; sleep 1; done; cat /var/log/btime.log; btime status")
    o = run("hora", "su_ bsvc stop btime; su_ date -s '2026-01-05 10:00'; su_ btime now; date +T=%s; su_ hwclock --show --utc", 60)
    t = int(re.findall(r"T=(\d+)", o)[-1]); check("hora-exacta", abs(t - time.time()) < 5); run("hora-ajustes", "badmin autotime off && ! su_ bsvc status btime; badmin autotime on && su_ bsvc status btime")
    run("redes", "su_ ip link add wg0 type wireguard && su_ ip link add d0 type dummy && su_ ip link add v0 type vrf table 10 && su_ ip -6 rule | head -3 && su_ ip link add b0 type bridge && su_ modprobe -a kvm tun mpls_router && ls -l /dev/net/tun && su_ ip link del wg0")
    run("entorno-2", "export WAYLAND_DISPLAY=$(cd $XDG_RUNTIME_DIR; ls | grep -E '^wayland-[0-9]+$' | head -1); echo $WAYLAND_DISPLAY | grep wayland")
    key("meta_l"); time.sleep(1.5); key(*"copias", "ret"); time.sleep(4); shot("s1-copias")
    run("copia", "mkdir -p ~/Documentos/sub; echo uno > ~/Documentos/a.txt; echo 'x: ¿?' > '~/Documentos/raro: ¿qué?.txt' 2>/dev/null; echo r > ~/Documentos/'raro: qué?.txt'; head -c 3000000 /dev/urandom > ~/Documentos/sub/g.bin; printf 'carpeta=%s/Documentos\\ndisco=%s\\nnombre=COPIAS\\ncada=dia\\nconservar=90\\n' ~ $(for l in /dev/disk/by-uuid/*; do case $(readlink $l) in */sd?) basename $l;; esac; done) > ~/.config/buzz-backup.conf; cat ~/.config/buzz-backup.conf; buzz-backup --run && cat ~/.local/state/buzz-backup", 60)
    run("otra", "echo dos > ~/Documentos/a.txt; rm ~/Documentos/sub/g.bin; sleep 1; buzz-backup --run; badmin mount $(readlink -f /dev/disk/by-label/COPIAS); B=$(echo /run/media/*/COPIAS*/Copia*/*); find \"$B\" -type f; grep dos \"$B/Actual/Documentos/a.txt\" && grep uno \"$B\"/Anteriores/*/Documentos/a.txt && ls \"$B\"/Anteriores/*/Documentos/sub/g.bin", 60)
    run("programada", "echo 1000 > ~/.local/state/buzz-backup; echo tres > ~/Documentos/a.txt; BUZZ_BACKUP_WAIT=1 timeout 12 buzz-backup --daemon; cat ~/.local/state/buzz-backup; pgrep -af 'buzz-backup --daemon' | head -2; [ $(head -1 ~/.local/state/buzz-backup) -gt 2000 ]")
    run.console.send("pkill -x buzz-backup; buzz-backup >/dev/null 2>&1 &\n"); time.sleep(5); shot("s2-copias-listas")
    for a, n in (("network", "s3-red"), ("time", "s4-hora"), ("updates", "s5-update")): run("pagina-" + a, f"pkill -x buzz-settings; sleep .5; (setsid buzz-settings --page {a} >/dev/null 2>&1 &); sleep 4; pgrep -x buzz-settings", 15); shot(n)
    run("volver", "pkill -x buzz-settings; badmin pkg rollback 2>&1 | tail -15; ls /boot | grep vmlinuz", 120); reboot()
    run("como-antes", "uname -r; [ $(uname -r) = $(cat ~/k0) ] && ! command -v bfw && ! command -v nft && su_ bpm check | tail -1 | grep presentes && ls /usr/lib/modules; curl -fsS -m 10 -o /dev/null https://www.kernel.org/")
    run("servidor-2", web); check("abierto-tras-volver", outside())
    p.kill(); os.remove(usb); shutil.rmtree(repo); print("SEGURIDAD_OK" if not run.bad else f"SEGURIDAD_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def steam():
    """Paquete steam: se instala del repositorio, abre buzz-steam --qr y Aurelia pide a Steam el código QR (sin cuenta)"""
    import atexit
    repo = os.environ.get("BUZZ_REPODIR", "/root/lfs/famosos/repo")
    with socket.socket() as t: t.bind(("127.0.0.1", 0)); port = t.getsockname()[1]
    r = subprocess.Popen([sys.executable, "-m", "http.server", str(port), "--bind", "127.0.0.1", "-d", repo], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); atexit.register(r.kill)
    p, run, shot, click, key = desk("steam.log")
    run("repo", f"for i in $(seq 60); do ip -4 route | grep -q default && break; sleep 1; done; export PS1='$ '; su_() {{ echo tester | sudo -S -p '' \"$@\"; }}; sed 's#https://bpk.buzzster.xyz#http://10.0.2.2:{port}#' /etc/bpm.conf > /tmp/c; su_ cp /tmp/c /etc/bpm.conf; su_ bpm update 2>&1 | grep 'firmado por'")
    run("instalar", "su_ bpm install -y steam 2>&1 | tail -2; command -v buzz-steam aurelia; aurelia --version 2>&1 | head -1; grep -c Name= /usr/share/applications/buzz-steam.desktop", 240)
    run("doctor", "aurelia doctor 2>&1 | tail -12", 120, must=False)
    run("abrir", "(buzz-steam --qr </dev/null >/tmp/s.log 2>&1 &); sleep 25; pgrep -x buzz-steam && pgrep -f 'aurelia --json login --qr'"); shot("qr")
    run("tienda", "aurelia --json search portal --count 3 | head -c 400; echo", must=False)
    run("cerrar-qr", "pkill -x buzz-steam; sleep 2; pgrep -fa 'aurelia' | head -3", 30, must=False)
    # contraseña con el proceso de sesión de Aurelia en marcha (el fallo de «--json requires a password»): cuenta inventada, Steam debe rechazarla
    run("daemon", "aurelia --json login --health; pgrep -fa 'aurelia daemon' | head -2", 60, must=False)
    run("abrir-clave", "(buzz-steam </dev/null >/tmp/s.log 2>&1 &); sleep 12"); shot("login")
    key(*"buzzosprueba7x", "tab", *"noesmiclave", "ret"); time.sleep(25); shot("login-rechazado")
    run("rechazo", "grep -a requires /tmp/s.log; ! pgrep -f 'aurelia --json login -u' && echo terminado", 30, must=False)
    run("cerrar", "pkill -x buzz-steam; sleep 1; ! pgrep -x buzz-steam; tail -5 /tmp/s.log", 30, must=False)
    run("quitar", "su_ bpm remove steam 2>&1 | tail -1; ! test -e /usr/bin/aurelia && ! test -e /usr/bin/buzz-steam", 60)
    p.kill(); print("STEAM_OK" if not run.bad else f"STEAM_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def orden():
    """Depuración: en el escritorio instalado ejecuta las órdenes de BUZZ_DBG (separadas por ;;) y hace una captura tras cada una"""
    p, run, shot, click, key = desk("orden.log")
    run("entorno", "export PS1='$ '; su_() { echo tester | sudo -S -p '' \"$@\"; }; export WAYLAND_DISPLAY=$(cd $XDG_RUNTIME_DIR; ls | grep -E '^wayland-[0-9]+$' | head -1)")
    for i, c in enumerate(os.environ["BUZZ_DBG"].split(";;")): run(f"o{i}", c, 120, must=False); shot(f"o{i}")
    p.kill()

def isocuenta():
    """ISO nueva de principio a fin: se instala con una cuenta de Buzzster ya iniciada (como desde el instalador) y el equipo
    instalado arranca con la cuenta, las apps nuevas, D-Bus, impresión, Bluetooth y el DNS propio. Antes: logs/backend.sh up"""
    import atexit, json
    name = "vm" + os.urandom(6).hex()
    with socket.socket() as t: t.bind(("127.0.0.1", 0)); sp = t.getsockname()[1]
    srv = subprocess.Popen(["/root/lfs/logs/buzzster-prueba", "-listen", f"127.0.0.1:{sp}"], env={**os.environ, "BUZZSTER_TEST_NAME": name}); atexit.register(srv.kill)
    time.sleep(2); os.makedirs(f"{W}/ses", exist_ok=True); f = f"{W}/ses/sesion"
    subprocess.run(["/root/lfs/buzzster/target/release/examples/sesion-prueba", f"http://127.0.0.1:{sp}", f"{name}@prueba.invalid", "clave-de-prueba-123", "prueba", f], check=True)
    d = json.load(open(f)); d["server"] = f"http://10.0.2.2:{sp}"; json.dump(d, open(f, "w"))
    os.environ["BUZZ_SESION"] = f; install()
    p, run, shot, click, key = desk("isocuenta.log")
    run("entorno", "export PS1='$ '; su_() { echo tester | sudo -S -p '' \"$@\"; }; export WAYLAND_DISPLAY=$(cd $XDG_RUNTIME_DIR; ls | grep -E '^wayland-[0-9]+$' | head -1); for i in $(seq 60); do ip -4 route | grep -q default && break; sleep 1; done")
    run("sesion", "ls -l ~/.local/share/buzzster/sesion; stat -c '%a %U' ~/.local/share/buzzster/sesion | grep -x '600 tester' && grep -q prueba.invalid ~/.local/share/buzzster/sesion")
    run("instalador", "! ls /usr/bin/buzz-installer 2>/dev/null; ! su_ test -e /run/buzzster-sesion; su_ cat /etc/buzzster-instalacion 2>/dev/null | grep -v '^id='; true")
    run("apps", "for b in buzz-calc buzz-calendar buzz-clock buzz-notes buzz-drop buzz-pass buzz-report buzz-pdf buzz-printers buzz-usb buzz-cloud wordcraft gridcraft deckcraft; do [ -x /usr/bin/$b ] || echo falta $b; done | tee /tmp/f; ! [ -s /tmp/f ]")
    run("servicios", "uname -r | grep buzzos6 && pgrep -x dbus-daemon -u messagebus && pgrep -x unbound && grep -q 127.0.0.1 /etc/resolv.conf && getent hosts bpk.buzzster.xyz; bpm list | grep -E '^(cups|bluez|vulkan-loader|unbound) ' ")
    run("cuenta-app", "(buzz-settings --page accounts >/tmp/s.log 2>&1 &); sleep 10; pgrep -x buzz-settings"); shot("c1-cuentas")
    run("nube", "pgrep -a buzz-cloud; ls -d ~/TwoDrive 2>/dev/null; true")
    run("check", "su_ bpm check | tail -1 | grep presentes")
    print(f"ISOCUENTA_FAIL {run.bad}" if run.bad else "ISOCUENTA_OK"); p.kill(); sys.exit(1 if run.bad else 0)

def ventanas():
    """Una ventana cerrada maximizada se abre maximizada; una normal, con su tamaño y su sitio. También tras reiniciar, y sin afectar a otras apps"""
    p, run, shot, click, key = desk("ventanas.log")
    F = "~/.config/buzz-shell/ventanas"
    def start(a, t=4): run.console.send(f"setsid {a} >/dev/null 2>&1 &\n"); time.sleep(t)
    def full(n):
        """¿La ventana de arriba ocupa todo el ancho? Las esquinas de la barra de título, iguales y sin fondo de escritorio"""
        shot(n); d = open(f"{W}/{n}.ppm", "rb").read(); px = d[-1280 * 800 * 3:]; at = lambda x, y: px[(y * 1280 + x) * 3:][:3]
        ys = [at(x, 300) for x in (2, 1277)]; return all(max(c) - min(c) < 14 for c in ys)
    def check(name, ok): print(f"--- {name} -> {0 if ok else 1}\n"); run.bad.extend([] if ok else [name])
    run("limpio", f"rm -f {F}")
    for a in ("buzz-files", "foot"):
        start(a); check(a + "-normal", not full(f"w-{a}-1")); key("meta_l-up"); time.sleep(1.5); check(a + "-maximizada", full(f"w-{a}-2"))
        key("alt-f4"); time.sleep(2.5); run(a + "-guardada", f"cat {F}; grep -E '^max .* {a}$' {F} && ! pgrep -x {a}")
        start(a); check(a + "-reabierta-maximizada", full(f"w-{a}-3"))
        key("meta_l-down"); time.sleep(1.5); check(a + "-restaurada", not full(f"w-{a}-4")); key("alt-f4"); time.sleep(2.5); run(a + "-normal-otra-vez", f"cat {F}; grep -E '^normal .* {a}$' {F}")
        start(a); check(a + "-reabierta-normal", not full(f"w-{a}-5")); run(a + "-mismo-sitio", f"cp {F} /tmp/v1; sleep 2.5; diff /tmp/v1 {F}"); key("alt-f4"); time.sleep(2)
    # mover con el teclado no se puede: se escribe a mano una posición (el shell la lee al iniciar sesión) y se reinicia con otra maximizada
    start("buzz-settings"); key("meta_l-up"); time.sleep(3); run("antes-de-reiniciar", f"grep '^max .*buzz-settings' {F}; sync"); run.console.send("su_() { echo tester | sudo -S -p '' \"$@\"; }; su_ reboot\n"); time.sleep(8); run.login(); time.sleep(5); run("entorno-2", "export WAYLAND_DISPLAY=$(cd $XDG_RUNTIME_DIR; ls | grep -E '^wayland-[0-9]+$' | head -1); echo $WAYLAND_DISPLAY | grep wayland")
    start("buzz-settings", 5); check("maximizada-tras-reiniciar", full("w-reinicio")); key("alt-f4"); time.sleep(2); start("buzz-terminal"); check("otra-app-no", not full("w-otra"))
    p.kill(); print("VENTANAS_OK" if not run.bad else f"VENTANAS_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def packages():
    """Paquetes populares en el sistema instalado: HTTPS, git, sudo, bpm install mpv"""
    p, sk = qemu(["-drive", f"file={DISK},if=virtio,format=qcow2"], f"{W}/serial.sock", f"{W}/mon.sock")
    c = Console(sk, "packages.log")
    c.expect(r"prueba login:", 300)
    c.send("tester\n"); c.expect(r"[Pp]assword:", 30); c.send("tester\n"); c.expect(r"\$ $", 60)
    c.send("export PS1='$ '; touch ~/.no-desktop\n"); c.expect(r"\$ $", 10)
    checks = [
        ("versiones", "curl --version | head -1; wget --version | head -1; git --version; ssh -V; sudo -V | head -1; nano --version | head -1; htop --version; iw --version; ! command -v jq tmux"),
        ("esperar-dns", "for i in $(seq 60); do getent hosts www.kernel.org >/dev/null && break; sleep 1; done; getent hosts www.kernel.org"),
        ("https-curl", "curl -fsS -o /dev/null -w '%{http_code}\\n' https://www.kernel.org/"),
        ("https-wget", "wget -q -O /dev/null https://www.linuxfromscratch.org/"),
        ("git-clone", "for u in https://git.savannah.gnu.org/git/hello.git https://github.com/octocat/Hello-World.git; do rm -rf /tmp/g; timeout 45 git clone -q --depth 1 $u /tmp/g && echo clonado $u && break; done; test -d /tmp/g/.git && ls /tmp/g | head -3"),
        ("sudo", "echo tester | sudo -S -p '' id -u"),
        ("firmware", "ls /lib/firmware | tr '\\n' ' '; ls /lib/firmware/iwlwifi-* | wc -l"),
        ("sshd", "ls /etc/rc.d/init.d/ | grep -E 'sshd|wpa'; grep -E '^PermitRootLogin' /etc/ssh/sshd_config"),
        ("repo-solo-en-linea", local_repo()),
        ("bpm-update", "echo tester | sudo -S -p '' bpm update 2>&1 | tee /tmp/u; grep -q 'firmado por' /tmp/u"),
        ("mpv-instalar", "echo tester | sudo -S -p '' bpm install -y mpv 2>&1 | tail -4"),
        ("mpv-ejecutar", "mpv --version | head -1 && ffmpeg -hide_banner -version | head -1"),
    ]
    res = {}
    for name, cmd in checks:
        rc = shell(c, cmd, 600 if name == "mpv-instalar" else 120)
        print(f"--- {name} -> {rc}\n" + c.buf[:0] + open(f"{W}/packages.log").read().rsplit(cmd[:20], 1)[-1][-900:])
        res[name] = rc
    c.send("rm -f ~/.no-desktop; sync\n"); time.sleep(2)
    monitor(f"{W}/mon.sock", "system_powerdown"); time.sleep(3); p.kill()
    bad = [k for k, v in res.items() if v != 0]
    print("PACKAGES_OK" if not bad else f"PACKAGES_FAIL {bad}")
    if bad: sys.exit(1)

def ctxmenu():
    """Menús contextuales en el sistema instalado (escritorio de tester, ratón absoluto usb-tablet)"""
    qmp = f"{W}/qmp.sock"
    if os.path.exists(qmp): os.remove(qmp)
    p, sk = qemu(["-drive", f"file={DISK},if=virtio,format=qcow2", "-usb", "-device", "usb-tablet", "-vga", "none", "-device", "virtio-vga",
                  "-qmp", f"unix:{qmp},server,nowait"], f"{W}/serial.sock", f"{W}/mon.sock")
    mon = f"{W}/mon.sock"
    def shot(n): monitor(mon, f"screendump {W}/{n}.ppm"); subprocess.run(["convert", f"{W}/{n}.ppm", f"{W}/{n}.png"])
    c = Console(sk, "ctxmenu.log")
    c.expect(r"prueba login:", 300); time.sleep(30)
    w, h = (int(x) for x in os.environ.get("BUZZ_RES", "1280x800").split("x"))
    import json
    q = socket.socket(socket.AF_UNIX); q.connect(qmp); q.settimeout(3); qf = q.makefile("rw")
    def qmp_cmd(cmd, **args):
        qf.write(json.dumps({"execute": cmd, "arguments": args} if args else {"execute": cmd}) + "\n"); qf.flush()
        while True:
            r = json.loads(qf.readline())
            if "return" in r or "error" in r: return r
    qf.readline(); qmp_cmd("qmp_capabilities")
    def click(x, y, btn):   # usb-tablet: coordenadas absolutas 0..32767
        ev = lambda down: {"type": "btn", "data": {"down": down, "button": btn}}
        qmp_cmd("input-send-event", events=[{"type": "abs", "data": {"axis": "x", "value": x * 32767 // w}},
                                            {"type": "abs", "data": {"axis": "y", "value": y * 32767 // h}}]); time.sleep(0.4)
        qmp_cmd("input-send-event", events=[ev(True)]); time.sleep(0.15); qmp_cmd("input-send-event", events=[ev(False)]); time.sleep(1.2)
    shot("ctx0-escritorio")
    for name, x, y in [("ctx1-escritorio", w // 3, h // 3), ("ctx2-barra", w // 5, h - 20)]:
        click(x, y, "right"); shot(name); click(w - 60, 30, "left")
    p.kill(); print("CTXMENU_DONE")

def superkey():
    """Tecla Windows (Super) sola abre Inicio; Alt sola no"""
    p, sk = qemu(["-drive", f"file={DISK},if=virtio,format=qcow2", "-usb", "-device", "usb-tablet", "-vga", "none", "-device", "virtio-vga"],
                 f"{W}/serial.sock", f"{W}/mon.sock")
    mon = f"{W}/mon.sock"
    def shot(n): monitor(mon, f"screendump {W}/{n}.ppm"); subprocess.run(["convert", f"{W}/{n}.ppm", f"{W}/{n}.png"])
    c = Console(sk, "superkey.log")
    c.expect(r"prueba login:", 300); time.sleep(30)
    for name, key in [("key1-super", "meta_l"), ("key2-super-otra-vez", "meta_l"), ("key3-alt", "alt"), ("key4-altgr", "alt_r")]:
        monitor(mon, f"sendkey {key}"); time.sleep(1.5); shot(name)
    p.kill(); print("SUPERKEY_DONE")

def features():
    """Recortes (Impr Pant + arrastrar), Win+I y las páginas nuevas de Configuración en el sistema instalado"""
    qmp = f"{W}/qmp.sock"
    if os.path.exists(qmp): os.remove(qmp)
    p, sk = qemu(["-drive", f"file={DISK},if=virtio,format=qcow2", "-usb", "-device", "usb-tablet", "-vga", "none", "-device", "virtio-vga",
                  "-device", "intel-hda", "-device", "hda-duplex,audiodev=snd0", "-audiodev", "none,id=snd0",
                  "-qmp", f"unix:{qmp},server,nowait"], f"{W}/serial.sock", f"{W}/mon.sock")
    mon = f"{W}/mon.sock"
    def shot(n): monitor(mon, f"screendump {W}/{n}.ppm"); subprocess.run(["convert", f"{W}/{n}.ppm", f"{W}/{n}.png"])
    c = Console(sk, "features.log")
    c.expect(r"prueba login:", 300); time.sleep(30)
    w, h = (int(x) for x in os.environ.get("BUZZ_RES", "1280x800").split("x"))
    import json
    q = socket.socket(socket.AF_UNIX); q.connect(qmp); q.settimeout(3); qf = q.makefile("rw")
    def qmp_cmd(cmd, **args):
        qf.write(json.dumps({"execute": cmd, "arguments": args} if args else {"execute": cmd}) + "\n"); qf.flush()
        while True:
            r = json.loads(qf.readline())
            if "return" in r or "error" in r: return r
    qf.readline(); qmp_cmd("qmp_capabilities")
    def move(x, y): qmp_cmd("input-send-event", events=[{"type": "abs", "data": {"axis": "x", "value": x * 32767 // w}},
                                                          {"type": "abs", "data": {"axis": "y", "value": y * 32767 // h}}]); time.sleep(0.3)
    def btn(down): qmp_cmd("input-send-event", events=[{"type": "btn", "data": {"down": down, "button": "left"}}]); time.sleep(0.3)
    # 1. Impr Pant: barra de recorte; arrastrar un rectángulo → se guarda y sale el aviso
    monitor(mon, "sendkey print"); time.sleep(1.5); shot("f1-recorte")
    move(300, 250); btn(True); move(450, 350); move(600, 450); btn(False); time.sleep(1.5); shot("f2-aviso")
    # 2. Win+I abre Configuración
    monitor(mon, "sendkey meta_l-i"); time.sleep(5); shot("f3-win-i")
    # 3. consola serie como tester: comprobar la captura y abrir cada página nueva
    c.send("tester\n"); c.expect(r"[Pp]assword:", 30); c.send("tester\n"); c.expect(r"\$ $", 60)
    def run(cmd, t=20):
        c.buf = ""; c.send(cmd + "; echo FIN-$?\n"); c.expect(r"FIN-\d+", t); print(c.buf[-1500:])
    run("ls -la ~/Imágenes/Capturas*/ ; export XDG_RUNTIME_DIR=/run/user/$(id -u); ls $XDG_RUNTIME_DIR; export WAYLAND_DISPLAY=$(cd $XDG_RUNTIME_DIR; ls | grep -E '^wayland-[0-9]+$' | head -1)")
    run("ls ~; grep -c XDG_ ~/.config/user-dirs.dirs; ls /root 2>/dev/null")
    run("lsmod 2>/dev/null | grep -c snd; amixer -c 0 scontrols | head -5; cat /proc/asound/cards; ls -l /usr/bin/badmin; cat /etc/bpm.conf | grep -v '^#'")
    for pg in ["network", "display", "sound", "power", "storage", "apps", "updates"]:
        run(f"pkill -x buzz-settings; sleep 1; (buzz-settings --page {pg} >/tmp/set-{pg}.log 2>&1 &); sleep 6")
        shot(f"f4-{pg}")
    run("pkill -x buzz-settings; tail -3 /tmp/set-*.log")
    p.kill(); print("FEATURES_DONE")

def actions():
    """Acciones reales de Configuración como administrador sin root: badmin (red, energía, paquetes) y órdenes al shell"""
    p, sk = qemu(["-drive", f"file={DISK},if=virtio,format=qcow2", "-usb", "-device", "usb-tablet", "-vga", "none", "-device", "virtio-vga",
                  "-device", "intel-hda", "-device", "hda-duplex,audiodev=snd0", "-audiodev", "none,id=snd0"], f"{W}/serial.sock", f"{W}/mon.sock")
    mon = f"{W}/mon.sock"
    def shot(n): monitor(mon, f"screendump {W}/{n}.ppm"); subprocess.run(["convert", f"{W}/{n}.ppm", f"{W}/{n}.png"])
    c = Console(sk, "actions.log")
    c.expect(r"prueba login:", 300); time.sleep(30)
    c.send("tester\n"); c.expect(r"[Pp]assword:", 30); c.send("tester\n"); c.expect(r"\$ $", 60)
    def run(name, cmd, t=60):
        c.buf = ""; c.send(cmd + "; echo FIN-$?\n"); m = c.expect(r"(?s)(.*)FIN-(\d+)", t)
        out = re.sub(r"\x1b\[[0-9;?]*[a-zA-Z]", "", m.group(1)).replace("\r", "")
        print(f"--- {name} -> {m.group(2)}\n{out[-700:]}")
        # las pruebas «-mala» deben fallar, salvo las que preguntan al shell (contesta siempre con 0)
        if (m.group(2) != "0") != (name in ("ip-mala", "ip6-mala")): bad.append(name)
    bad = []
    run("preparar", "export XDG_RUNTIME_DIR=/run/user/$(id -u); IF=$(ls /sys/class/net | grep -v lo | head -1); "
        "sh_() { python3 -c 'import socket,os,sys; s=socket.socket(socket.AF_UNIX); s.connect(os.environ[\"XDG_RUNTIME_DIR\"]+\"/buzz-shell.sock\"); s.sendall((sys.argv[1]+\"\\n\").encode()); print(s.recv(4096).decode())' \"$1\"; }; id -un")
    run("ip-manual", "badmin net-ip $IF static 10.0.2.77/24 10.0.2.2 10.0.2.3; sleep 8; ip -4 -o addr show $IF; ip route | head -2; cat /etc/resolv.conf; curl -sI -m 15 https://example.com | head -1")
    run("ip6", "badmin net-ip $IF dhcp - fd00:77::20/64; sleep 8; ip -6 -o addr show $IF | grep fd00:77::20/64 && ip -4 -o addr show $IF | grep 10.0.2.")
    run("ip6-mala", "badmin net-ip $IF dhcp - fd00:zz::1/64")
    run("ip-dhcp", "badmin net-ip $IF dhcp -; sleep 12; ip -4 -o addr show $IF; grep -c buzzos: /etc/dhcpcd.conf; curl -sI -m 15 https://example.com | head -1")
    run("ip-mala", "badmin net-ip $IF static 999.1.1.1/24 - -")
    run("energia", "badmin power-profile balanced; cat /etc/sysconfig/power-profile")
    run("repo-solo-en-linea", local_repo())
    run("pkg-instalar", "badmin pkg install tree 2>&1 | tail -2; tree --version | head -1", 120)
    run("pkg-quitar", "badmin pkg remove tree 2>&1 | tail -2; command -v tree || echo quitado", 120)
    run("pkg-update", "badmin pkg update 2>&1 | tail -3", 120)
    run("volumen", "amixer -q -M set Master 30% unmute; amixer -M sget Master | tail -1; speaker-test -D plughw:0 -c 2 -t sine -l 1 2>&1 | tail -2")
    run("salidas", "sh_ outputs")
    run("resolucion", "sh_ 'mode 1024x768@60'; sleep 2; sh_ outputs | cut -c1-60"); shot("a1-1024")
    run("resolucion-mala", "sh_ 'mode 123x45@60'")
    run("luz-nocturna", "sh_ 'night on'"); shot("a2-noche")
    p.kill(); print("ACTIONS_OK" if not bad else f"ACTIONS_FAIL {bad}")
    if bad: sys.exit(1)

def online():
    """Sistema instalado SIN cambios contra el repositorio público real (solo lecturas): update, install y upgrade.
    No está en test-all.sh: se lanza a mano cuando se quiere comprobar producción"""
    p, sk = qemu(["-drive", f"file={DISK},if=virtio,format=qcow2"], f"{W}/serial.sock", f"{W}/mon.sock")
    c = Console(sk, "online.log")
    c.expect(r"prueba login:", 300); c.send("tester\n"); c.expect(r"[Pp]assword:", 30); c.send("tester\n"); c.expect(r"\$ $", 60)
    c.send("export PS1='$ '; touch ~/.no-desktop\n"); c.expect(r"\$ $", 10)
    bad = []
    for name, cmd in [("conf", "grep '^url' /etc/bpm.conf; test ! -e /var/lib/bpm/repo"),
                      ("red", "for i in $(seq 60); do getent hosts bpk.buzzster.xyz >/dev/null && break; sleep 1; done; getent hosts bpk.buzzster.xyz >/dev/null"),
                      ("sudo", "echo tester | sudo -S -p '' true 2>/dev/null"),
                      ("update", "sudo bpm update 2>&1 | tee /tmp/u; grep -q 'firmado por' /tmp/u"),
                      ("install", "sudo bpm install -y mpv 2>&1 | tail -3"),
                      ("ejecutar", "mpv --version | head -1"),
                      ("upgrade", "sudo bpm upgrade -y 2>&1 | tail -3")]:
        rc = shell(c, cmd, 400)
        print(f"--- {name} -> {rc}"); bad += [name] if rc else []
    p.kill(); print("ONLINE_OK" if not bad else f"ONLINE_FAIL {bad}")

def brave():
    """Brave en el sistema instalado: aislamiento activo, web real, menú, clic fuera, PDF/HTML y diálogo de guardar"""
    import json
    qmp = f"{W}/qmp.sock"
    if os.path.exists(qmp): os.remove(qmp)
    p, sk = qemu(["-drive", f"file={DISK},if=virtio,format=qcow2", "-usb", "-device", "usb-tablet", "-vga", "none", "-device", "virtio-vga",
                  "-device", "intel-hda", "-device", "hda-duplex,audiodev=snd0", "-audiodev", "none,id=snd0",
                  "-qmp", f"unix:{qmp},server,nowait"], f"{W}/serial.sock", f"{W}/mon.sock")
    mon = f"{W}/mon.sock"
    def shot(n): monitor(mon, f"screendump {W}/{n}.ppm"); subprocess.run(["convert", f"{W}/{n}.ppm", f"{W}/{n}.png"])
    c = Console(sk, "brave.log"); c.expect(r"prueba login:", 300)
    c.send("tester\n"); c.expect(r"[Pp]assword:", 30); c.send("tester\n"); c.expect(r"\$ $", 60)
    q = socket.socket(socket.AF_UNIX); q.connect(qmp); q.settimeout(3); qf = q.makefile("rw")
    def qmp_cmd(cmd, **args):
        qf.write(json.dumps({"execute": cmd, "arguments": args} if args else {"execute": cmd}) + "\n"); qf.flush()
        while True:
            r = json.loads(qf.readline())
            if "return" in r or "error" in r: return r
    qf.readline(); qmp_cmd("qmp_capabilities")
    def click(x, y, b="left"):
        qmp_cmd("input-send-event", events=[{"type": "abs", "data": {"axis": "x", "value": x * 32767 // 1280}},
                                            {"type": "abs", "data": {"axis": "y", "value": y * 32767 // 800}}]); time.sleep(0.3)
        for d in (True, False): qmp_cmd("input-send-event", events=[{"type": "btn", "data": {"down": d, "button": b}}]); time.sleep(0.15)
    bad = []
    def run(name, cmd, t=60, must=True):
        c.buf = ""; c.send(cmd + "; echo FIN-$?\n"); m = c.expect(r"(?s)(.*)FIN-(\d+)", t)
        out = re.sub(r"\x1b\[[0-9;?]*[a-zA-Z]", "", m.group(1)).replace("\r", "")
        print(f"--- {name} -> {m.group(2)}\n{out[-1300:]}")
        if must and m.group(2) != "0": bad.append(name)
    run("entorno", "export XDG_RUNTIME_DIR=/run/user/$(id -u); for i in $(seq 40); do ls $XDG_RUNTIME_DIR/wayland-? >/dev/null 2>&1 && break; sleep 1; done; "
        "export WAYLAND_DISPLAY=$(cd $XDG_RUNTIME_DIR; ls | grep -E '^wayland-[0-9]+$' | head -1); echo $WAYLAND_DISPLAY; for i in $(seq 30); do getent hosts www.kernel.org && break; sleep 1; done; getent hosts www.kernel.org >/dev/null")
    run("version", "brave-browser --version; ls -l /opt/brave.com/brave/chrome-sandbox; ldd /opt/brave.com/brave/brave | grep -c 'not found' | grep -x 0")
    run("abrir", "(brave-browser https://www.kernel.org/ >/tmp/b.log 2>&1 &); sleep 25; pgrep -x brave | wc -l"); shot("b1-web")
    run("aislamiento", "ps -eo user,args | grep -E '[c]hrome-sandbox|[t]ype=renderer' | cut -c1-90 | head -4; ! ps -eo args | grep -q -- '[-]-no-sandbox'; "
        "for r in $(pgrep -f '[t]ype=renderer' | head -2); do grep -H Seccomp: /proc/$r/status; readlink /proc/$r/ns/pid; done; readlink /proc/self/ns/pid")
    click(640, 400, "right"); time.sleep(2); shot("b2-menu"); click(20, 780); time.sleep(1.5); shot("b3-clic-fuera")
    run("html", "mkdir -p ~/Documentos; echo '<meta charset=utf-8><h1 style=\"font-family:Arial\">Hola BuzzOS ñ €</h1><input type=file id=f>' > ~/Documentos/h.html; (xdg-open ~/Documentos/h.html >/dev/null 2>&1 &); sleep 6"); shot("b4-html")
    monitor(mon, "sendkey ctrl-s"); time.sleep(5); shot("b5-guardar"); monitor(mon, "sendkey esc"); time.sleep(1)
    monitor(mon, "sendkey ctrl-p"); time.sleep(5); shot("b6-imprimir")
    run("registro", "grep -vi 'dbus\\|dconf' /tmp/b.log | cut -c1-200 | tail -15", must=False)
    run("sigue-abierto", "pgrep -x brave | wc -l | grep -v '^0'")
    p.kill(); print("BRAVE_OK" if not bad else f"BRAVE_FAIL {bad}")
    if bad: sys.exit(1)

def sound():
    """Sonido de Brave con varias tarjetas: abre la salida elegida en Configuración (no la tarjeta 0) y suena de verdad"""
    for f in ("snd0.wav", "snd1.wav"):
        if os.path.exists(f"{W}/{f}"): os.remove(f"{W}/{f}")
    p, sk = qemu(["-drive", f"file={DISK},if=virtio,format=qcow2", "-vga", "none", "-device", "virtio-vga",
                  "-audiodev", f"wav,id=snd0,path={W}/snd0.wav", "-audiodev", f"wav,id=snd1,path={W}/snd1.wav",
                  "-device", "intel-hda,id=h0", "-device", "hda-duplex,bus=h0.0,audiodev=snd0",
                  "-device", "intel-hda,id=h1", "-device", "hda-duplex,bus=h1.0,audiodev=snd1"], f"{W}/serial.sock", f"{W}/mon.sock")
    c = Console(sk, "sound.log"); c.expect(r"prueba login:", 300)
    c.send("tester\n"); c.expect(r"[Pp]assword:", 30); c.send("tester\n"); c.expect(r"\$ $", 60)
    bad = []
    def run(name, cmd, t=60, must=True):
        c.buf = ""; c.send(cmd + "; echo FIN-$?\n"); m = c.expect(r"(?s)(.*)FIN-(\d+)", t)
        print(f"--- {name} -> {m.group(2)}\n" + re.sub(r"\x1b\[[0-9;?]*[a-zA-Z]", "", m.group(1)).replace("\r", "")[-2500:])
        if must and m.group(2) != "0": bad.append(name)
    run("entorno", "export XDG_RUNTIME_DIR=/run/user/$(id -u); for i in $(seq 40); do ls $XDG_RUNTIME_DIR/wayland-? >/dev/null 2>&1 && break; sleep 1; done; "
        "export WAYLAND_DISPLAY=$(cd $XDG_RUNTIME_DIR; ls | grep -E '^wayland-[0-9]+$' | head -1); cat /proc/asound/cards; id -nG; "
        "amixer -q -c 1 sset Master 80% unmute; "
        "printf '<h1>son</h1><script>const a=new AudioContext(),o=a.createOscillator();o.connect(a.destination);o.start()</script>' > ~/son.html; "
        "abre() { (brave-browser --autoplay-policy=no-user-gesture-required --enable-logging=stderr --v=0 file://$HOME/son.html >/tmp/b.log 2>&1 &); }; "
        "espera() { for i in $(seq 25); do grep -qs RUNNING /proc/asound/card$1/pcm*p/sub0/status && return 0; sleep 1; done; return 1; }; "
        "cierra() { pkill -x brave; for i in $(seq 10); do pgrep -x brave >/dev/null || break; sleep 1; done; }; true")
    if os.environ.get("BUZZ_SHELL"):   # probar un buzz-shell recién compilado sin rehacer la ISO
        import functools, http.server, threading
        h = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(http.server.SimpleHTTPRequestHandler, directory=os.path.dirname(os.environ["BUZZ_SHELL"])))
        threading.Thread(target=h.serve_forever, daemon=True).start()
        run("shell-nuevo", f"rm -f ~/.asoundrc; curl -fsS --retry 25 --retry-delay 1 --retry-all-errors -o /tmp/bs http://10.0.2.2:{h.server_port}/buzz-shell && chmod +x /tmp/bs; (timeout 8 /tmp/bs --winit >/tmp/bs.log 2>&1 &); sleep 5; tail -3 /tmp/bs.log")
    run("automatica", "cat ~/.asoundrc; grep -q '^defaults.pcm.!card \"' ~/.asoundrc && speaker-test -c 2 -t sine -l 1 | tail -1")
    run("elegida", """i=$(cat /proc/asound/card1/id); printf 'defaults.pcm.!card "%s"\\ndefaults.pcm.device 0\\ndefaults.ctl.!card "%s"\\n' $i $i > ~/.asoundrc; cat ~/.asoundrc; abre; espera 1; r=$?; grep -H state /proc/asound/card*/pcm*p/sub0/status; amixer sget Master | tail -1; test $r = 0""")
    run("cierra", "cierra", must=False)
    # tarjeta predeterminada sin salida (como una cámara en la 0) y elegida bien con Brave ya abierto
    run("sin-salida", "printf 'defaults.pcm.card 9\\ndefaults.ctl.card 9\\n' > ~/.asoundrc; abre; sleep 12; grep -H state /proc/asound/card*/pcm*p/sub0/status; grep -iE 'alsa|audio|pulse' /tmp/b.log | cut -c1-260 | head -12; "
        "printf 'defaults.pcm.card 1\\ndefaults.ctl.card 1\\n' > ~/.asoundrc; espera 1; echo con-brave-abierto=$?", must=False)
    p.kill(); p.wait()
    print("wav:", {f: os.path.getsize(f"{W}/{f}") for f in ("snd0.wav", "snd1.wav")})
    print("SOUND_OK" if not bad else f"SOUND_FAIL {bad}")
    if bad: sys.exit(1)

def inject():
    """Desarrollo: copia BUZZ_INJECT=local:/destino[,local:/destino…] al disco de pruebas sin rehacer la ISO"""
    pairs = [x.split(":") for x in os.environ["BUZZ_INJECT"].split(",")]
    raw = f"{W}/inject.raw"; cmds = []; off = 0
    with open(raw, "wb") as f:
        for src, dst in pairs:
            b = open(src, "rb").read(); f.seek(off); f.write(b)
            mode = "755" if os.access(src, os.X_OK) else "644"
            cmds.append(f"dd if=/dev/vdb of={dst}.new bs=1M skip={off // 1048576} iflag=count_bytes count={len(b)} status=none; chmod {mode} {dst}.new; {'chown root:wheel ' + dst + '.new; chmod 4750 ' + dst + '.new; ' if dst.endswith('/badmin') else 'chmod 4755 ' + dst + '.new; ' if dst.endswith('/buzz-unlock') else ''}mv {dst}.new {dst}")
            off += (len(b) + 1048575) // 1048576 * 1048576
        f.truncate(off)
    p, sk = qemu(["-drive", f"file={DISK},if=virtio,format=qcow2", "-drive", f"file={raw},if=virtio,format=raw"], f"{W}/serial.sock", f"{W}/mon.sock")
    c = Console(sk, "inject.log"); c.expect(r"prueba login:", 300)
    c.send("tester\n"); c.expect(r"[Pp]assword:", 30); c.send("tester\n"); c.expect(r"\$ $", 60)
    rc = shell(c, "echo tester | sudo -S -p '' true", 60)
    for x in cmds: rc |= shell(c, f"sudo sh -ec '{x}'", 60)
    shell(c, "sync; sudo poweroff", 60)
    try: p.wait(60)
    except subprocess.TimeoutExpired: p.kill()
    os.remove(raw); print("INJECT_OK" if rc == 0 else "INJECT_FAIL")

def desk(log, extra=[]):
    """Arranca el disco instalado con escritorio: (proceso, run, shot, click, key). run() guarda los fallos en run.bad"""
    import json
    qmp = f"{W}/qmp.sock"
    if os.path.exists(qmp): os.remove(qmp)
    p, sk = qemu(["-drive", f"file={DISK},if=virtio,format=qcow2", "-usb", "-device", "usb-tablet", "-vga", "none", "-device", "virtio-vga",
                  "-device", "intel-hda", "-device", "hda-duplex,audiodev=snd0", "-audiodev", "none,id=snd0",
                  "-qmp", f"unix:{qmp},server,nowait"] + extra, f"{W}/serial.sock", f"{W}/mon.sock")
    mon = f"{W}/mon.sock"
    def shot(n): monitor(mon, f"screendump {W}/{n}.ppm"); subprocess.run(["convert", f"{W}/{n}.ppm", f"{W}/{n}.png"])
    c = Console(sk, log); c.expect(r"prueba login:", 300)
    c.send("tester\n"); c.expect(r"[Pp]assword:", 30); c.send("tester\n"); c.expect(r"\$ $", 60)
    q = socket.socket(socket.AF_UNIX); q.connect(qmp); q.settimeout(3); qf = q.makefile("rw")
    def cmd(name, **args):
        qf.write(json.dumps({"execute": name, "arguments": args} if args else {"execute": name}) + "\n"); qf.flush()
        while True:
            r = json.loads(qf.readline())
            if "return" in r or "error" in r: return r
    qf.readline(); cmd("qmp_capabilities")
    def click(x, y, b="left", n=1):
        cmd("input-send-event", events=[{"type": "abs", "data": {"axis": "x", "value": x * 32767 // 1280}}, {"type": "abs", "data": {"axis": "y", "value": y * 32767 // 800}}]); time.sleep(0.3)
        for _ in range(n):
            for d in (True, False): cmd("input-send-event", events=[{"type": "btn", "data": {"down": d, "button": b}}]); time.sleep(0.06)
        time.sleep(0.6)
    def pos(x, y): cmd("input-send-event", events=[{"type": "abs", "data": {"axis": "x", "value": x * 32767 // 1280}}, {"type": "abs", "data": {"axis": "y", "value": y * 32767 // 800}}]); time.sleep(0.04)
    def drag(x0, y0, x1, y1, mid=None):
        """Arrastra con el botón izquierdo; `mid` es una captura antes de soltar"""
        pos(x0, y0); time.sleep(0.2); cmd("input-send-event", events=[{"type": "btn", "data": {"down": True, "button": "left"}}]); time.sleep(0.25)  # si no, QEMU junta la pulsación con el primer movimiento
        for i in range(1, 13): pos(x0 + (x1 - x0) * i // 12, y0 + (y1 - y0) * i // 12)
        if mid: time.sleep(0.3); shot(mid)
        cmd("input-send-event", events=[{"type": "btn", "data": {"down": False, "button": "left"}}]); time.sleep(0.6)
    click.hold = lambda k, d: (cmd("input-send-event", events=[{"type": "key", "data": {"down": d, "key": {"type": "qcode", "data": k}}}]), time.sleep(0.3))
    click.move, click.drag = (lambda x, y: (pos(x, y), time.sleep(0.4))), drag
    def key(*ks):
        for k in ks: monitor(mon, f"sendkey {k}"); time.sleep(0.15)
        time.sleep(0.5)
    def run(name, sh, t=60, must=True):
        c.buf = ""; c.send(sh + "; echo FIN-$?\n"); m = c.expect(r"(?s)(.*)FIN-(\d+)", t)
        print(f"--- {name} -> {m.group(2)}\n" + re.sub(r"\x1b\[[0-9;?]*[a-zA-Z]", "", m.group(1)).replace("\r", "")[-1300:])
        if must and m.group(2) != "0": run.bad.append(name)
        return m.group(1)
    run.bad = []
    def login():
        c.buf = ""; c.expect(r"prueba login:", 300); c.send("tester\n"); c.expect(r"[Pp]assword:", 30); c.send("tester\n"); c.expect(r"\$ $", 60); time.sleep(8)
        c.send("export XDG_RUNTIME_DIR=/run/user/$(id -u) PS1='$ '; su_() { echo tester | sudo -S -p '' \"$@\"; }\n"); c.expect(r"\$ $", 10)
    run.console, run.login = c, login
    run("entorno", "export XDG_RUNTIME_DIR=/run/user/$(id -u); for i in $(seq 40); do ls $XDG_RUNTIME_DIR/wayland-? >/dev/null 2>&1 && break; sleep 1; done; "
        "export WAYLAND_DISPLAY=$(cd $XDG_RUNTIME_DIR; ls | grep -E '^wayland-[0-9]+$' | head -1); sleep 3; echo $WAYLAND_DISPLAY")
    return p, run, shot, click, key

def release():
    """Ensayo de lo que se va a publicar: repositorio firmado como en publish.sh y «bpm upgrade» en un equipo con la versión publicada.
    El disco actualizado queda en W/disk.qcow2 para pasarle las demás pruebas"""
    import atexit, glob, shutil
    core = os.environ.get("BUZZ_CORE", "/mnt/lfs/var/lib/bpm/repo/core")
    bpm = "/root/lfs/buzzos/target/x86_64-unknown-linux-musl/release/bpm"; repo = f"{W}/repo"; shutil.rmtree(repo, ignore_errors=True); os.makedirs(repo + "/core")
    for f in glob.glob(f"{core}/*.bpk"): os.symlink(os.path.realpath(f), f"{repo}/core/{os.path.basename(f)}")
    subprocess.run([bpm, "repo-index", repo + "/core", "--name", "core", "--sign", "/root/lfs/keys/buzzos.key"], check=True, stdout=subprocess.DEVNULL)
    with socket.socket() as t: t.bind(("127.0.0.1", 0)); port = t.getsockname()[1]
    r = subprocess.Popen([sys.executable, "-m", "http.server", str(port), "--bind", "127.0.0.1", "-d", repo], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); atexit.register(r.kill)
    p, run, shot, click, key = desk("release.log")
    run("antes", "uname -r; echo mio > ~/Documentos/mio.txt; mkdir -p ~/.config/buzz-shell; printf 'foot\\nbuzz-files\\n' > ~/.config/buzz-shell/dock; cp /etc/passwd ~/passwd.antes; md5sum /etc/fstab /etc/hostname > ~/antes.md5; rm -f ~/.config/buzz-shell/.terminal; export PS1='$ '; su_() { echo tester | sudo -S -p '' \"$@\"; }; bpm list | wc -l")
    run("repo", f"for i in $(seq 60); do ip -4 route | grep -q default && break; sleep 1; done; cat /etc/bpm.conf; su_ cp /etc/bpm.conf /etc/bpm.conf.bueno; sed 's#https://bpk.buzzster.xyz#http://10.0.2.2:{port}#' /etc/bpm.conf > /tmp/c; grep 10.0.2.2 /tmp/c && su_ cp /tmp/c /etc/bpm.conf && su_ bpm update 2>&1 | tee /tmp/u; grep 'firmado por' /tmp/u")
    run("upgrade", "su_ bpm upgrade -y > /tmp/up 2>&1; R=$?; tail -25 /tmp/up; test $R = 0 && ! grep 'está al día' /tmp/up", 500)
    run("al-dia", "su_ bpm upgrade -y 2>&1 | grep 'al día'")
    run("kernels", "ls /boot/vmlinuz-*; su_ cat /boot/grub/kernels.cfg | head -20; test $(ls /boot/vmlinuz-* | wc -l) = 2")
    run("intacto", "grep mio ~/Documentos/mio.txt && md5sum -c ~/antes.md5 && ! grep -vxFf /etc/passwd ~/passwd.antes && su_ bpm check | tail -3 | grep 'están presentes'")
    run("sync", "sync"); shot("r1-antes-de-reiniciar"); run.console.send("su_ reboot\n"); time.sleep(10)
    run.login(); shot("r2-reiniciado")
    # el último kernel del repositorio: linux-7.3.8-4 → 7.3.8-buzzos4
    kv, kr = max(((m[1], int(m[2])) for m in (re.match(r"linux-(\d[\d.]*)-(\d+)-x86_64\.bpk$", f) for f in os.listdir(core)) if m), key=lambda x: ([int(n) for n in x[0].split(".")], x[1]))
    run("kernel-nuevo", f"uname -r; uname -r | grep -xF {kv}-buzzos{kr} && su_ modprobe -a uvcvideo exfat ntfs3 && test $(lsmod | grep -cE '^(uvcvideo|exfat|ntfs3) ') = 3")
    run("programas", "ls -l /usr/bin/{buzz-edit,buzz-terminal,notify-send,buzz-unlock,aft-mtp-mount} && pgrep -u tester -x dbus-daemon && cat ~/.config/buzz-shell/dock && grep -x buzz-terminal ~/.config/buzz-shell/dock && su_ bpm check | tail -2 | grep 'están presentes'")
    run("repo-bueno", "su_ cp /etc/bpm.conf.bueno /etc/bpm.conf; sync; history -c"); run.console.send("su_ poweroff\n")
    try: p.wait(60)
    except subprocess.TimeoutExpired: p.kill(); run.bad.append("apagar")
    print("RELEASE_OK" if not run.bad else f"RELEASE_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def limpiar():
    """Deja el disco actualizado con la barra de fábrica (el ensayo puso una propia) para usarlo de base de las demás pruebas"""
    p, run, shot, click, key = desk("limpiar.log")
    run("barra", "rm -rf ~/.config/buzz-shell ~/Documentos/mio.txt ~/antes.md5; sync"); run.console.send("echo tester | sudo -S poweroff\n"); p.wait(60); print("LIMPIO")

def inicio():
    """Como el usuario: instalar programas con la sesión abierta y abrirlos desde Inicio. GParted tiene que pedir la contraseña en una ventana"""
    import atexit
    repo = "/root/lfs/iso/test-par/release/repo"
    with socket.socket() as t: t.bind(("127.0.0.1", 0)); port = t.getsockname()[1]
    r = subprocess.Popen([sys.executable, "-m", "http.server", str(port), "--bind", "127.0.0.1", "-d", repo], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); atexit.register(r.kill)
    p, run, shot, click, key = desk("inicio.log")
    key("meta_l"); time.sleep(1.5); shot("i1-antes"); key("esc")
    run("instalar", f"for i in $(seq 60); do ip -4 route | grep -q default && break; sleep 1; done; export PS1='$ '; su_() {{ echo tester | sudo -S -p '' \"$@\"; }}; sed 's#https://bpk.buzzster.xyz#http://10.0.2.2:{port}#' /etc/bpm.conf > /tmp/c; su_ cp /tmp/c /etc/bpm.conf; su_ bpm update >/dev/null 2>&1; su_ bpm install -y gparted gridcraft filezilla wordcraft 2>&1 | tail -3; command -v gparted wordcraft", 240)
    time.sleep(4); key("meta_l"); time.sleep(1.5); shot("i2-nuevos")
    key(*"gparted"); time.sleep(1); shot("i3-buscar"); key("ret"); time.sleep(4); shot("i4-permiso")
    run("pregunta", "pgrep -x buzz-admin && ! pgrep -x foot && ! pgrep -x gpartedbin")
    key("esc"); time.sleep(1); run("no", "! pgrep -x buzz-admin && ! pgrep -x gpartedbin")
    key("meta_l"); time.sleep(1); key(*"gparted", "ret"); time.sleep(4)
    key(*"mala", "ret"); time.sleep(3); shot("i4b-mala"); run("mala", "pgrep -x buzz-admin && ! pgrep -x gpartedbin")
    key(*"tester"); shot("i4c-escrita"); key("ret"); time.sleep(9); shot("i5-gparted"); run("abierto", "pgrep -u root -x gpartedbin && ! pgrep -x buzz-admin")
    # un programa que no es del sistema se avisa; con el ratón se dice que no y que sí
    run("ajeno", "printf '#!/bin/sh\\nid -u > /tmp/quien\\n' > /tmp/raro; chmod +x /tmp/raro; (buzz-admin /tmp/raro 'dos palabras'; echo $? > /tmp/rc) >/dev/null 2>&1 & sleep 3"); shot("i7-ajeno")
    click(760, 552); time.sleep(1); shot("i7b-no"); run("ajeno-no", "test $(cat /tmp/rc) = 1 && ! test -e /tmp/quien")
    run("ajeno-si", "(buzz-admin /tmp/raro; echo $? > /tmp/rc) >/dev/null 2>&1 & sleep 3"); key(*"tester"); click(530, 552); time.sleep(4); run("ajeno-root", "test $(cat /tmp/rc) = 0 && test $(cat /tmp/quien) = 0")
    key("meta_l"); time.sleep(1); key(*"wordcraft", "ret"); time.sleep(9); shot("i6-wordcraft"); run("wordcraft", "pgrep -x wordcraft")
    p.kill(); print("INICIO_OK" if not run.bad else f"INICIO_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def papelera():
    """Papelera: Supr, deshacer, icono del escritorio, restaurar, vaciar preguntando, Mayús+Supr y un pendrive"""
    global qemu
    img = f"{W}/usb3.img"; subprocess.run(["truncate", "-s", "64M", img], check=True); subprocess.run(["mkfs.vfat", "-n", "PEN", img], check=True, stdout=subprocess.DEVNULL)
    q0 = qemu; qemu = lambda extra, a, b: q0(extra + ["-device", "qemu-xhci,id=xh", "-drive", f"if=none,id=pen,format=raw,file={img}", "-device", "usb-storage,bus=xh.0,drive=pen,removable=on"], a, b)
    p, run, shot, click, key = desk("papelera.log")
    T = "~/.local/share/Trash"
    shot("t1-vacia")
    run("crear", "mkdir -p ~/zona/carpeta; cd ~/zona; echo uno > aa.txt; echo dos > bb.txt; echo x > carpeta/dentro; (buzz-files ~/zona >/dev/null 2>&1 &); sleep 5")
    key("end", "delete"); time.sleep(1.5); shot("t2-supr"); run("supr", f"! test -e bb.txt && test -f {T}/files/bb.txt && grep -x Path=/home/tester/zona/bb.txt {T}/info/bb.txt.trashinfo")
    key("ctrl-z"); time.sleep(1.5); run("deshacer", f"test $(cat bb.txt) = dos && ! test -e {T}/info/bb.txt.trashinfo")
    key("ctrl-a", "delete"); time.sleep(3); shot("t3-todo"); run("todo", f"test -z \"$(ls)\" && test -f {T}/files/carpeta/dentro && ls {T}/files | wc -l | grep -x 3")
    key("alt-f4"); time.sleep(1); shot("t4-llena"); click(58, 50, n=2); time.sleep(5); shot("t5-abierta"); run("abierta", "pgrep -af 'buzz-files --trash'")
    key("home"); click(470, 225, "right"); time.sleep(0.5); shot("t6-menu"); key("esc")
    run("gio", "gio trash --list 2>&1 | head", must=False)
    key("home", "delete"); time.sleep(1); shot("t7-seguro"); key("esc"); time.sleep(1); run("no", f"ls {T}/files | wc -l | grep -x 3")
    key("alt-f4"); time.sleep(1); click(58, 50, "right"); time.sleep(0.5); shot("t8-menu-escritorio"); click(150, 112); time.sleep(5); shot("t9-vaciar")
    key("ret"); time.sleep(2); shot("t10-vaciada"); run("vaciada", f"test -z \"$(ls {T}/files {T}/info | grep -v :)\"")
    key("alt-f4"); run("pen", "cd; D=$(readlink -f /dev/disk/by-label/PEN); badmin mount $D; echo a > /run/media/tester/PEN/a.txt; echo b > /run/media/tester/PEN/b.txt; (buzz-files /run/media/tester/PEN >/dev/null 2>&1 &); sleep 5")
    key("home", "delete"); time.sleep(2); shot("t11-pen"); run("pen-supr", "cd /run/media/tester/PEN; ls -A . .Trash-*/files; test -f .Trash-$(id -u)/files/a.txt && ! test -e a.txt")
    key("home", "shift-delete"); time.sleep(1); shot("t12-definitivo"); key("ret"); time.sleep(2); run("definitivo", "! test -e b.txt && ! test -e .Trash-$(id -u)/files/b.txt")
    key("alt-f4"); time.sleep(1); run("expulsar", "cd; badmin umount $D && ! test -e /run/media/tester/PEN/a.txt")
    p.kill(); print("PAPELERA_OK" if not run.bad else f"PAPELERA_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def medios():
    """Fotos y Música: abrir desde el Explorador, pasar, zoom, girar, eliminar, fondo; y que la música suene de verdad (se graba la tarjeta)"""
    global qemu
    import atexit, shutil, wave, struct
    src = f"{W}/medios"; shutil.rmtree(src, ignore_errors=True); os.makedirs(src)
    ff = lambda *a: subprocess.run(["ffmpeg", "-v", "error", "-y", *a], check=True)
    ff("-f", "lavfi", "-i", "testsrc2=s=4000x2600:d=1", "-frames:v", "1", f"{src}/foto1.jpg"); ff("-f", "lavfi", "-i", "mandelbrot=s=900x1400", "-frames:v", "1", f"{src}/foto2.png")
    ff("-f", "lavfi", "-i", "testsrc=s=320x240:d=2:r=5", f"{src}/foto10.gif"); open(f"{src}/foto3.svg", "w").write('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 60"><circle cx="50" cy="30" r="25" fill="tomato"/></svg>'); open(f"{src}/rota.png", "w").write("nada")
    ff("-f", "lavfi", "-i", "color=c=orange:s=500x500,drawbox=x=100:y=100:w=300:h=300:color=purple:t=fill", "-frames:v", "1", f"{src}/cover.jpg")
    for i, (hz, e, art, alb) in enumerate([(440, "mp3", "Los Osciladores", "Ondas"), (880, "flac", "Los Osciladores", "Ondas"), (1320, "opus", "Ñandú", "Tercer disco"), (660, "m4a", "Ñandú", "Tercer disco"), (550, "ogg", "Sinus", "Ondas")]):
        ff("-f", "lavfi", "-i", f"sine={hz}:d=12,volume=4", "-ac", "2", "-ar", "48000", "-metadata", f"title=Canción {i + 1}", "-metadata", f"artist={art}", "-metadata", f"album={alb}", "-metadata", f"track={i + 1}", f"{src}/c{i + 1}.{e}")
    subprocess.run(["tar", "cf", f"{W}/medios.tar", "-C", src, "."], check=True)
    with socket.socket() as t: t.bind(("127.0.0.1", 0)); port = t.getsockname()[1]
    r = subprocess.Popen([sys.executable, "-m", "http.server", str(port), "--bind", "127.0.0.1", "-d", W], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); atexit.register(r.kill)
    rec = f"{W}/musica.wav"
    q0 = qemu; qemu = lambda extra, a, b: q0([f"wav,id=snd0,path={rec}" if x == "none,id=snd0" else x for x in extra], a, b)
    p, run, shot, click, key = desk("medios.log")
    run("bajar", f"for i in $(seq 60); do ip -4 route | grep -q default && break; sleep 1; done; mkdir -p ~/Música/Ondas ~/Imágenes; cd ~/Imágenes; curl -s http://10.0.2.2:{port}/medios.tar | tar x && mv c?.* cover.jpg ~/Música/Ondas/; amixer -q sset Master 90% unmute; ls . ~/Música/Ondas", 120)
    run("galeria", "(buzz-photos >/tmp/p.log 2>&1 &); sleep 6"); shot("m1-galeria"); key("alt-f4")
    run("abrir", "xdg-open ~/Imágenes/foto1.jpg >/tmp/p.log 2>&1 & sleep 6; pgrep -x buzz-photos"); shot("m2-foto")
    key("bracket_right", "bracket_right", "bracket_right"); click.drag(640, 400, 500, 330); shot("m3-zoom"); key("0", "r"); time.sleep(2); shot("m4-girada"); key("ctrl-s"); time.sleep(3); run("guardada", "ls ~/Imágenes | grep girada")
    key("right"); time.sleep(2); shot("m5-siguiente"); key("right"); time.sleep(2); shot("m6-svg"); key("right"); time.sleep(1); shot("m7-gif"); time.sleep(0.5); shot("m7b-gif"); key("right"); time.sleep(1); shot("m8-rota")
    key("left", "left", "i"); time.sleep(1); click(640, 400, "right"); time.sleep(0.5); shot("m9-menu"); key("esc", "delete"); time.sleep(1.5); run("papelera", "! test -e ~/Imágenes/foto3.svg && test -e ~/.local/share/Trash/files/foto3.svg"); shot("m10-eliminada")
    key("ctrl-z"); time.sleep(1.5); run("recuperada", "test -e ~/Imágenes/foto3.svg"); key("ctrl-c"); time.sleep(2); shot("m11-copiada"); key("f11"); time.sleep(1.5); shot("m12-completa"); key("esc", "alt-f4")
    run("sin-fallos", "! grep -ai panick /tmp/p.log")
    run("musica", "(buzz-music >/tmp/m.log 2>&1 &); sleep 6"); shot("m20-canciones")
    key("down", "ret"); time.sleep(5); shot("m21-sonando"); run("sonando", "grep -l RUNNING /proc/asound/card*/pcm*p/sub*/status")
    key("right", "right"); time.sleep(6); shot("m22-siguiente-sola")
    key("spc"); time.sleep(1); run("pausa", "! grep -qs RUNNING /proc/asound/card*/pcm*p/sub*/status"); run("teclas", "buzz-music --next; sleep 3; grep -qs RUNNING /proc/asound/card*/pcm*p/sub*/status"); shot("m23-tecla-siguiente")
    click(175, 104); time.sleep(3); shot("m24-albumes"); click(400, 250); time.sleep(1); shot("m25-album"); click(175, 142); time.sleep(1); shot("m26-artistas")
    run("otra-ventana", "cp ~/Música/Ondas/c5.ogg ~/suelta.ogg; xdg-open ~/suelta.ogg; sleep 3; pgrep -xc buzz-music | grep -x 1"); shot("m27-abierta"); run("roto", "echo nada > ~/mala.mp3; buzz-music ~/mala.mp3; sleep 2"); shot("m28-mala")
    key("alt-f4"); run("cerrada", "sleep 1; ! pgrep -x buzz-music; ! grep -aiE 'panick' /tmp/m.log")
    p.terminate(); p.wait(20)
    w = wave.open(rec); d = w.readframes(10**9); ch, rate = w.getnchannels(), w.getframerate()
    d = d[:len(d) // (2 * ch) * 2 * ch]; s = struct.unpack(f"<{len(d) // 2}h", d)[::ch]
    seen = {}
    for i in range(0, len(s) - rate // 2, rate // 2):
        b = s[i:i + rate // 2]
        if max(b) > 800: hz = 2 * sum(1 for a, c in zip(b, b[1:]) if a < 0 <= c); k = min((440, 880, 1320, 660, 550), key=lambda f: abs(f - hz)); seen[k if abs(k - hz) < 12 else "otra"] = seen.get(k if abs(k - hz) < 12 else "otra", 0) + 1
    print("grabado, medios segundos por nota:", seen)
    if len([k for k in seen if k != "otra"]) < 3 or seen.get("otra", 0) > sum(seen.values()) * 0.35: run.bad.append("sonido")
    print("MEDIOS_OK" if not run.bad else f"MEDIOS_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def videos():
    """Vídeos: abrir desde el Explorador, subtítulos, girados, saltos, pantalla completa, teclas; fotogramas por segundo y que suene"""
    global qemu
    import atexit, shutil, wave, struct
    src = f"{W}/videos"; shutil.rmtree(src, ignore_errors=True); os.makedirs(src)
    ff = lambda *a: subprocess.run(["ffmpeg", "-v", "error", "-y", *a], check=True)
    A = ["-f", "lavfi", "-i", "sine=880:d=150,volume=4"]
    open(f"{src}/a.srt", "w").write("".join(f"{i + 1}\n00:{i // 6:02}:{i % 6 * 10:02},000 --> 00:{i // 6:02}:{i % 6 * 10 + 9:02},000\nSubtítulo número {i + 1}: ñandú\n\n" for i in range(15)))
    ff("-f", "lavfi", "-i", "testsrc2=s=1920x1080:r=30:d=150", *A, "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "aac", "-ac", "2", f"{src}/01 pelicula.mp4"); shutil.copy(f"{src}/a.srt", f"{src}/01 pelicula.srt")
    ff("-f", "lavfi", "-i", "testsrc=s=640x360:r=25:d=20", "-f", "lavfi", "-i", "sine=440:d=20,volume=4", "-f", "lavfi", "-i", "sine=660:d=20,volume=4", "-i", f"{src}/a.srt", "-map", "0", "-map", "1", "-map", "2", "-map", "3", "-c:v", "libvpx-vp9", "-cpu-used", "8", "-deadline", "realtime", "-c:a", "libopus", "-metadata:s:a:0", "language=spa", "-metadata:s:a:1", "language=eng", "-metadata:s:s:0", "language=spa", "-c:s", "srt", f"{src}/02 pistas.mkv")
    ff("-f", "lavfi", "-i", "testsrc=s=640x360:r=25:d=10", "-pix_fmt", "yuv420p", f"{src}/t.mp4"); ff("-i", f"{src}/t.mp4", "-metadata:s:v", "rotate=90", "-c", "copy", f"{src}/03 movil.mov"); os.remove(f"{src}/t.mp4")
    ff("-f", "lavfi", "-i", "testsrc=s=640x480:r=25:d=10", "-c:v", "mpeg4", f"{src}/04 antiguo.avi"); open(f"{src}/05 roto.mp4", "w").write("nada"); os.remove(f"{src}/a.srt")
    subprocess.run(["tar", "cf", f"{W}/videos.tar", "-C", src, "."], check=True)
    with socket.socket() as t: t.bind(("127.0.0.1", 0)); port = t.getsockname()[1]
    h = subprocess.Popen([sys.executable, "-m", "http.server", str(port), "--bind", "127.0.0.1", "-d", W], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); atexit.register(h.kill)
    rec = f"{W}/video.wav"
    q0 = qemu; qemu = lambda extra, a, b: q0([f"wav,id=snd0,path={rec}" if x == "none,id=snd0" else x for x in extra], a, b)
    p, run, shot, click, key = desk("videos.log")
    run("bajar", f"for i in $(seq 60); do ip -4 route | grep -q default && break; sleep 1; done; mkdir -p ~/Vídeos; cd ~/Vídeos; curl -s http://10.0.2.2:{port}/videos.tar | tar x; amixer -q sset Master 90% unmute; ls; pgrep -x buzz-store | wc -l", 120)
    if os.environ.get("BUZZ_DEV"): run("motor", f"cd /tmp; for f in {' '.join(os.environ.get('BUZZ_PKGS', '').split())}; do curl -sO http://10.0.2.2:{port}/pk/$f; done; echo tester | sudo -S -p '' bpm install -y --no-deps *.bpk 2>&1 | tail -3; ls /usr/lib/libmpv.so.2", 200)
    run("lista", "(buzz-video >/tmp/v.log 2>&1 &); sleep 5"); shot("v1-lista"); key("esc"); run("cerrar", "pkill -x buzz-video; sleep 1; true")
    run("abrir", "(RUST_LOG=buzz_video=info xdg-open ~/Vídeos/'01 pelicula.mp4' >/tmp/v.log 2>&1 &); sleep 7; pgrep -x buzz-video"); shot("v2-pelicula")
    run("cpu", "a=$(awk '{print $14+$15}' /proc/$(pgrep -x buzz-video)/stat); sleep 5; b=$(awk '{print $14+$15}' /proc/$(pgrep -x buzz-video)/stat); echo CPU $(( (b-a)/5 ))%; nproc"); shot("v3-sin-controles")
    key("right", "right", "right", "right"); time.sleep(2); shot("v4-salto"); key("spc"); time.sleep(1); shot("v5-pausa"); run("pausado", "a=$(awk '{print $14+$15}' /proc/$(pgrep -x buzz-video)/stat); sleep 3; b=$(awk '{print $14+$15}' /proc/$(pgrep -x buzz-video)/stat); echo en pausa $(( (b-a)/3 ))%; [ $(( (b-a)/3 )) -lt 25 ]")
    run("tecla", "buzz-music --toggle; sleep 2; grep -qs RUNNING /proc/asound/card*/pcm*p/sub*/status"); key("f11"); time.sleep(5); shot("v6-completa"); key("esc"); time.sleep(1)
    key("s"); time.sleep(2); run("fotograma", "ls -la ~/Imágenes/*.png"); run("memoria", "awk '/VmRSS/{print $2/1024\" MB\"; exit $2>900000}' /proc/$(pgrep -x buzz-video)/status")
    key("n"); time.sleep(4); shot("v7-pistas"); click(640, 400, "right"); time.sleep(0.6); shot("v8-menu"); key("esc"); key("p"); time.sleep(3); shot("v9-sigue")
    key("n", "n"); time.sleep(3); shot("v10-movil"); key("n"); time.sleep(3); shot("v11-avi"); key("n"); time.sleep(3); shot("v12-roto"); key("esc"); time.sleep(1); shot("v13-lista")
    key("alt-f4"); run("cerrada", "sleep 2; ! pgrep -x buzz-video; cat /tmp/v.log | tail -5; ! grep -aiE 'panick|segfault' /tmp/v.log; ! dmesg 2>/dev/null | grep -i segf")
    # que se vea el vídeo: el centro de la ventana no puede ser negro
    for n in ("v2-pelicula", "v7-pistas", "v9-sigue", "v10-movil", "v11-avi"):
        m = float(subprocess.run(["convert", f"{W}/{n}.png", "-crop", "160x300+560+220", "-format", "%[fx:mean]", "info:"], capture_output=True, text=True).stdout)
        if m < 0.1: run.bad.append(f"{n} en negro")
    p.terminate(); p.wait(20)
    w = wave.open(rec); d = w.readframes(10**9); ch, rate = w.getnchannels(), w.getframerate(); d = d[:len(d) // (2 * ch) * 2 * ch]; s = struct.unpack(f"<{len(d) // 2}h", d)[::ch]
    hz = [2 * sum(1 for a, c in zip(b, b[1:]) if a < 0 <= c) for b in (s[i:i + rate // 2] for i in range(0, len(s) - rate // 2, rate // 2)) if max(b) > 800]
    n = {f: sum(abs(x - f) < 12 for x in hz) for f in (880, 440)}; print("sonido, medios segundos por nota:", n, "de", len(hz))
    if n[880] < 10 or n[440] < 3: run.bad.append("sonido")
    print("VIDEOS_OK" if not run.bad else f"VIDEOS_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def escritorio():
    """Iconos del escritorio (arrastrar, soltar en la Papelera, abrir, ordenar) y que los ajustes sobrevivan a un reinicio"""
    p, run, shot, click, key = desk("escritorio.log"); D = "~/Escritorio"; C = "~/.config/buzz-shell"
    say = lambda t: f"""perl -MIO::Socket::UNIX -e '$s=IO::Socket::UNIX->new("$ENV{{XDG_RUNTIME_DIR}}/buzz-shell.sock"); print $s "{t}\\n"; print scalar <$s>'"""
    run("crear", f"mkdir -p {D}/Proyectos; echo hola > {D}/notas.txt; cp $(find /usr/share/icons -name '*.png' -size +2k | head -1) {D}/'una foto con un nombre muy largo.png'; sleep 4; cat {C}/escritorio"); shot("e1-iconos")
    click.drag(58, 268, 700, 300); time.sleep(1); click.drag(58, 60, 1100, 60); time.sleep(1); shot("e2-movidos")
    run("guardado", f"cat {C}/escritorio; grep -x '6 2 notas.txt' {C}/escritorio && grep -x '10 0 /' {C}/escritorio")
    click.drag(700, 268, 700, 372); click(700, 372, "right"); time.sleep(0.6); shot("e3-menu"); key("esc")
    click.drag(58, 164, 1058, 60); time.sleep(3); run("a-la-papelera", f"! test -e {D}/Proyectos && test -d ~/.local/share/Trash/files/Proyectos"); shot("e4-papelera")
    click.drag(58, 372, 700, 372); time.sleep(1); run("no-se-pisan", f"cut -d' ' -f1,2 {C}/escritorio | sort | uniq -d | wc -l | grep -x 0")
    # ajustes: como los deja el panel rápido
    run("ajustes", "amixer -q -M sset Master 23% unmute; sleep 5; " + say("night on") + f"; ls -la {C}; test -s {C}/sonido && test -e {C}/luz-nocturna"); shot("e5-luz-nocturna")
    run("antes", f"cp {C}/escritorio /var/tmp/pos; amixer -M sget Master | tail -1; sync")
    run.console.send("su_() { echo tester | sudo -S -p '' \"$@\"; }; su_ reboot\n"); time.sleep(10); run.login(); time.sleep(6); shot("e6-reiniciado")
    run("volumen", "amixer -M sget Master | tail -1; amixer -M sget Master | grep -o '[0-9]*%' | head -1 | tr -d % | awk '{exit !($1>=21 && $1<=25)}'")
    run("luz", say("night get") + " | grep -x on"); run("posiciones", f"cmp {C}/escritorio /var/tmp/pos")
    run("silencio", "amixer -q sset Master mute; sleep 5; " + say("night off") + f"; ! test -e {C}/luz-nocturna; sync")
    click(400, 600, "right"); time.sleep(0.6); shot("e7-menu-escritorio"); click(493, 496); time.sleep(1.5); shot("e8-ordenados"); run("ordenados", f"cat {C}/escritorio; grep -x '0 0 /' {C}/escritorio && grep -x '0 1 notas.txt' {C}/escritorio")
    run.console.send("su_ reboot\n"); time.sleep(10); run.login(); time.sleep(6)
    run("sigue-mudo", "amixer sget Master | grep -q '\\[off\\]'"); run("luz-apagada", say("night get") + " | grep -x off"); shot("e9-final")
    p.kill(); print("ESCRITORIO_OK" if not run.bad else f"ESCRITORIO_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def pathvector():
    """pathvector, BIRD 2 y bgpq4: instalar con sus dependencias, arrancar, generar la configuración, filtros IRR reales y desinstalar sin restos"""
    import atexit, shutil
    bpm = "/root/lfs/buzzos/target/x86_64-unknown-linux-musl/release/bpm"; repo = f"{W}/repo"; shutil.rmtree(repo, ignore_errors=True); os.makedirs(repo + "/core"); d = "/mnt/lfs/var/lib/bpm/repo/core"
    for f in os.listdir(d):
        if f.endswith(".bpk"): os.symlink(f"{d}/{f}", f"{repo}/core/{f}")
    subprocess.run([bpm, "repo-index", repo + "/core", "--name", "core", "--sign", "/root/lfs/keys/buzzos.key"], check=True, stdout=subprocess.DEVNULL)
    with socket.socket() as t: t.bind(("127.0.0.1", 0)); port = t.getsockname()[1]
    r = subprocess.Popen([sys.executable, "-m", "http.server", str(port), "--bind", "127.0.0.1", "-d", repo], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); atexit.register(r.kill)
    p, run, shot, click, key = desk("pathvector.log")
    run("repo", f"for i in $(seq 60); do ip -4 route | grep -q default && break; sleep 1; done; export PS1='$ '; su_() {{ echo tester | sudo -S -p '' \"$@\"; }}; sed 's#https://bpk.buzzster.xyz#http://10.0.2.2:{port}#' /etc/bpm.conf > /tmp/c; su_ cp /tmp/c /etc/bpm.conf; su_ bpm update >/dev/null 2>&1; ! su_ bpm list | grep -E 'bird2|bgpq4|pathvector'", 100)
    run("instalar", "su_ bpm install -y pathvector 2>&1 | tail -12; su_ bpm list | sed 's/\x1b\[[0-9;]*m//g' | grep -cE '^(bird2|bgpq4|pathvector) ' | grep -x 3", 120)
    run("arranca-solo", "pgrep -u bird -x bird && ls /etc/rc.d/rc3.d | grep bird; su_ birdc show status | tail -1 | grep running"); run("rutas-antes", "ip route > /tmp/r1; ip -6 route >> /tmp/r1; cat /tmp/r1")
    run("servicio", "ps -o user,args -C bird; pgrep -u bird -x bird && su_ birdc show status")
    run("version", "pathvector version; su_ pathvector version | head -5")
    run("generar", "su_ cp /usr/share/doc/pathvector/pathvector.yml.example /etc/pathvector.yml; su_ pathvector generate 2>&1 | tail -15; su_ ls -la /etc/bird; su_ birdc show protocols; su_ birdc show protocols | grep -iE 'proveedor.*BGP'", 90)
    run("correcta", "su_ bird -p -c /etc/bird/bird.conf && su_ bsvc status bird; su_ /etc/rc.d/init.d/bird reload"); run("rutas-despues", "ip route | tee /tmp/r2; ip -6 route >> /tmp/r2; sed 's/expires [0-9]*sec//' /tmp/r1 > /tmp/a; sed 's/expires [0-9]*sec//' /tmp/r2 | diff /tmp/a - && curl -sI -m 15 https://pathvector.io | head -1")
    run("bgpq4", "timeout 40 bgpq4 -h whois.radb.net -4 -b -l FILTRO AS112 | head -6 | tee /tmp/f; grep -q '192\\.' /tmp/f", 60)
    run("reinicio-servicio", "su_ bsvc restart bird; sleep 2; pgrep -u bird -x bird")
    run("guardar", "sync"); run.console.send("su_ reboot\n"); time.sleep(10); run.login()
    run("tras-reiniciar", "pgrep -u bird -x bird && su_ birdc show protocols | grep -i proveedor")
    run("desinstalar", "su_ bpm remove --cascade pathvector 2>&1 | tail -6; ! pgrep -x bird && ! getent passwd bird && ! command -v bgpq4 && ! ls /usr/sbin/bird && su_ bpm check | tail -2 | grep 'están presentes'", 60); run("restos", "su_ ls -la /etc/bird; ls /etc/rc.d/rc3.d | grep bird", must=False)
    p.kill(); print("PATHVECTOR_OK" if not run.bad else f"PATHVECTOR_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def extras():
    """Programas opcionales en el equipo ya actualizado: instalar, abrir con su .desktop, ¿sale una ventana y sigue vivo?, quitar. BUZZ_EXTRAS=a,b,c"""
    import atexit
    names = os.environ["BUZZ_EXTRAS"].split(",")
    repo = os.environ.get("BUZZ_REPODIR", "/root/lfs/iso/test-par/release/repo")
    with socket.socket() as t: t.bind(("127.0.0.1", 0)); port = t.getsockname()[1]
    r = subprocess.Popen([sys.executable, "-m", "http.server", str(port), "--bind", "127.0.0.1", "-d", repo], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); atexit.register(r.kill)
    p, run, shot, click, key = desk("extras.log")
    run("repo", f"for i in $(seq 60); do ip -4 route | grep -q default && break; sleep 1; done; export PS1='$ '; su_() {{ echo tester | sudo -S -p '' \"$@\"; }}; sed 's#https://bpk.buzzster.xyz#http://10.0.2.2:{port}#' /etc/bpm.conf > /tmp/c; su_ cp /tmp/c /etc/bpm.conf; su_ bpm update 2>&1 | grep 'firmado por'; df -h / | tail -1")
    for n in names:
        # BUZZ_CRUDO=1: sin empaquetar (famosos/p/NOMBRE en un .tar), para probar arreglos deprisa
        if os.environ.get("BUZZ_CRUDO"): run(f"instalar-{n}", f"su_ bpm install -y $(curl -fsS http://10.0.2.2:{port}/crudo/{n}.dep | grep -v buzzos-base | tr '\\n' ' ') mesa 2>&1 | tail -3; curl -fsS http://10.0.2.2:{port}/crudo/{n}.tar -o /tmp/n.tar && su_ tar -xf /tmp/n.tar -C / --no-overwrite-dir; rm /tmp/n.tar; command -v {n}", 240)
        else: run(f"instalar-{n}", f"su_ bpm install -y {n} 2>&1 | tail -2; command -v {n}", 240)
        if f"instalar-{n}" in run.bad: continue
        run(f"abrir-{n}", f"D=$(ls /usr/share/applications | grep -i {n} | head -1); E=$(sed -n 's/^Exec=//p' /usr/share/applications/$D | head -1 | sed 's/ %.//'); echo \"$D: $E\"; grep -E '^(Icon|StartupWMClass)=' /usr/share/applications/$D; (sh -c \"exec $E\" </dev/null >/tmp/x.log 2>&1 &); sleep 14"); shot(f"x-{n}")
        if n == "gparted": key(*"tester", "ret"); time.sleep(8); shot("x-gparted-dentro"); run("gparted-root", "pgrep -u root -f gparted")
        run(f"vivo-{n}", f"grep -a programas $XDG_RUNTIME_DIR/buzz-shell.log | tail -1 | grep . && tail -4 /tmp/x.log | cut -c1-300; pgrep -f '(^|/){n}' | head -3 | grep . && ! grep -aE 'Crashed with signal|Exited with error status|symbol lookup error|undefined symbol|error while loading|platform plugin could be init|Segmentation|core dumped' /tmp/x.log")
        if f"vivo-{n}" in run.bad: run(f"registro-{n}", "grep -avE 'xcb|metadata|got keys|loaded library|ALSA|[Jj]ack|Cannot connect' /tmp/x.log | tail -50 | cut -c1-330; for f in $(find ~/.cache ~/.config -path '*errorlog*' -type f 2>/dev/null | head -2); do echo \"== $f\"; grep -avE 'ALSA|[Jj]ack|Cannot connect' $f | tail -40 | cut -c1-330; done; if [ -x /opt/xournalpp/usr/bin/xournalpp ]; then (export APPDIR=/opt/xournalpp GDK_BACKEND=wayland GTK_IM_MODULE=gtk-im-context-simple; set +e; . /opt/xournalpp/apprun-hooks/linuxdeploy-plugin-gettext.sh; . /opt/xournalpp/apprun-hooks/linuxdeploy-plugin-gtk.sh; G_MESSAGES_DEBUG= timeout 12 /opt/xournalpp/usr/bin/xournalpp 2>&1 | grep -avE 'ALSA|[Jj]ack|Cannot connect|libgobject|libglib' | head -30 | cut -c1-330); fi", must=False)
        run(f"quitar-{n}", f"su_ pkill -f '(^|/){n}'; sleep 1; su_ bpm remove {n} 2>&1 | tail -1; rm -f /tmp/x.log; sync", 60, must=False)
    p.kill(); print("EXTRAS_OK" if not run.bad else f"EXTRAS_FAIL {run.bad}")
    if run.bad: sys.exit(1)

CONSOLA = {  # programa: comprobación de verdad, no solo que arranque
 "bat": "echo hola | bat -p | grep hola", "btop": "btop --version", "eza": "eza -l / | grep usr", "fd": "fd -d 2 os-release /etc | grep .", "fzf": "printf 'uno\\ndos\\n' | fzf -f dos | grep dos", "ripgrep": "rg -c root /etc/passwd", "gh": "gh --version",
 "git-delta": "printf '%s\\n' '--- a' '+++ b' '@@ -1 +1 @@' '-x' '+y' | delta --no-gitconfig | grep y", "git-lfs": "git lfs version", "hugo": "hugo version", "just": "cd /tmp; printf 'a:\\n  @echo bien\\n' > justfile; just a | grep bien", "lazygit": "lazygit --version",
 "opentofu": "tofu version", "rclone": "mkdir -p /tmp/r1; echo 1 > /tmp/r1/f; rclone copy /tmp/r1 /tmp/r2; cat /tmp/r2/f", "ruff": "echo 'import os' > /tmp/a.py; ruff check /tmp/a.py | grep F401", "uv": "cd /tmp; uv venv --python /usr/bin/python3 v 2>&1 | tail -1; v/bin/python -c 'print(6*7)' | grep 42",
 "zellij": "zellij --version", "zoxide": "zoxide init bash | grep -m1 zoxide", "fish": "fish -c 'math 6 x 7' | grep 42", "k9s": "k9s version -s | grep -i version", "kubectl": "kubectl version --client", "caddy": "mkdir -p /tmp/w; echo hola > /tmp/w/i.txt; (caddy file-server --root /tmp/w --listen 127.0.0.1:8099 >/dev/null 2>&1 &); sleep 2; curl -fs 127.0.0.1:8099/i.txt | grep hola; R=$?; pkill -x caddy; test $R = 0",
 "restic": "export RESTIC_PASSWORD=x; restic init -q -r /tmp/rr && restic -q -r /tmp/rr backup /etc/hostname && restic -r /tmp/rr check 2>&1 | grep 'no errors'", "cloudflared": "cloudflared --version", "nexttrace": "nexttrace --version 2>&1 | grep -i 1.7", "starship": "starship prompt | head -3 | grep .", "micro": "micro -version",
 "tealdeer": "tldr --version", "duf": "duf / | grep -i local", "dust": "dust -d1 /etc/ssh 2>/dev/null | grep ssh", "hyperfine": "hyperfine -N -r 3 true | grep -i mean", "yazi": "yazi --version", "deno": "echo 'console.log(6*7 as number)' > /tmp/a.ts; deno run /tmp/a.ts | grep 42", "bun": "bun -e 'console.log(6*7)' | grep 42", "syncthing": "syncthing --version",
 "yt-dlp": "yt-dlp --version", "neovim": "nvim --headless -u NONE +'lua print(6*7)' +q 2>&1 | grep 42", "fastfetch": "fastfetch --pipe | grep -i buzz", "helix": "hx --health 2>&1 | head -8; ls /usr/lib/helix/runtime | grep grammars", "nodejs": "node -e 'console.log(6*7)' | grep 42 && npm --version",
 "go": "mkdir -p /tmp/g; cd /tmp/g; printf 'package main\\nimport \"fmt\"\\nfunc main(){fmt.Println(6*7)}\\n' > m.go; go run m.go | grep 42", "rust": "cd /tmp; printf 'fn main(){println!(\"{}\",6*7)}' > m.rs; rustc m.rs -o mrs && ./mrs | grep 42; cargo new -q hola && cd hola && cargo run -q | grep Hello && cargo clippy -q && cargo fmt && rust-analyzer --version",
 "openjdk": "cd /tmp; echo 'class A{public static void main(String[] a){System.out.println(6*7);}}' > A.java; javac A.java && java A | grep 42", "maven": "bash -lc 'mvn --version' | grep -i 'apache maven'", "gradle": "gradle --version | grep -i '^gradle'",
 "nmap": "nmap -p 1-100 127.0.0.1 | grep 'scanned in' && echo x | ncat --version 2>&1 | grep -i ncat", "zsh": "zsh -c 'print $((6*7))' | grep 42; grep zsh /etc/shells", "mtr": "mtr -rnc 1 127.0.0.1 | grep 127.0.0.1", "iperf3": "(iperf3 -s -1 >/dev/null &); sleep 1; iperf3 -c 127.0.0.1 -t 1 | grep receiver",
 "tcpdump": "(sleep 1; ping -c 3 127.0.0.1 >/dev/null) & su_ timeout 8 tcpdump -ni lo -c 2 icmp 2>/dev/null | grep 'echo request'", "whois": "whois --version", "bind-tools": "dig +short localhost; dig -v 2>&1 | grep DiG; host -V; dig kernel.org A | grep 'status: NOERROR'", "ethtool": "D=$(ls /sys/class/net | grep -v lo | head -1); su_ ethtool $D | grep -i link", "strace": "strace -c true 2>&1 | grep execve",
 "lsof": "lsof -p $$ | grep cwd", "wireguard-tools": "wg genkey | wg pubkey | grep '=$'; su_ ip link add wg9 type wireguard && su_ wg show wg9 | grep interface && su_ ip link del wg9", "gdb": "gdb -batch -ex 'print 6*7' -ex 'python print(1+1)' | grep 42",
 "nginx": "su_ bsvc start nginx; sleep 1; curl -fs 127.0.0.1 | grep -i 'welcome to nginx'; R=$?; su_ bsvc restart nginx; sleep 1; curl -fs 127.0.0.1 >/dev/null && su_ bsvc stop nginx; ! pgrep -x nginx && test $R = 0",
 "valkey": "su_ bsvc start valkey; sleep 2; valkey-cli set a 42; valkey-cli get a | grep 42; R=$?; su_ bsvc stop valkey; sleep 1; ! pgrep valkey-server && test $R = 0", "postgresql": "su_ bsvc start postgresql; sleep 2; su_ su -s /bin/sh postgres -c 'psql -h /run/postgresql -Atc \"select 6*7\"' | grep 42; R=$?; su_ bsvc restart postgresql | tail -1; su_ su -s /bin/sh postgres -c 'psql -Atc \"select 1\"'; su_ bsvc stop postgresql; ! pgrep -x postgres && test $R = 0",
}
CONSOLA.update({  # tercera tanda
 "smartmontools": "smartctl --version | head -1; su_ smartctl -i /dev/vda 2>&1 | grep -iE 'device|virtio|unavailable'", "nvme-cli": "nvme version", "exfatprogs": "truncate -s 64M /tmp/x.img; mkfs.exfat /tmp/x.img | grep -i done; fsck.exfat /tmp/x.img | grep -i clean",
 "btrfs-progs": "truncate -s 300M /tmp/b.img; mkfs.btrfs -q /tmp/b.img && btrfs inspect-internal dump-super /tmp/b.img | grep -m1 magic; su_ modprobe btrfs; su_ mkdir -p /mnt/b; su_ mount -o loop /tmp/b.img /mnt/b && su_ btrfs subvolume create /mnt/b/sv | grep -i create; su_ umount /mnt/b",
 "lvm2": "su_ lvm version | grep -i lvm", "cryptsetup": "truncate -s 64M /tmp/c.img; echo -n clave | su_ cryptsetup luksFormat -q --pbkdf-memory 65536 /tmp/c.img - && echo -n clave | su_ cryptsetup open /tmp/c.img cifrado --key-file - && su_ mkfs.ext4 -q /dev/mapper/cifrado && su_ cryptsetup status cifrado | grep -i 'is active'; su_ cryptsetup close cifrado",
 "lm-sensors": "sensors -v; sensors 2>&1 | head -3", "powertop": "su_ powertop --version", "lua": "lua -e 'print(6*7)' | grep 42", "php": "php -r 'echo 6*7, PHP_EOL;' | grep 42; php -m | grep -ci -E 'mysqli|pdo_sqlite|curl|mbstring|openssl' | grep 5",
 "ruby": "ruby -e 'puts 6*7' | grep 42; gem --version", "mariadb": "su_ bsvc start mariadb; sleep 3; su_ mariadb -Nse 'select 6*7' | grep 42; R=$?; [ $R = 0 ] || { su_ tail -15 /var/log/mariadb-install.log; su_ sh -c 'tail -20 /var/lib/mysql/*.err'; ls -la /run/mysqld /var/lib/mysql | head; }; su_ bsvc stop mariadb; sleep 1; ! pgrep -x mariadbd && test $R = 0",
 "podman": "podman info --format '{{.Host.OCIRuntime.Name}} {{.Host.NetworkBackend}} {{.Store.GraphDriverName}}'; podman run --rm docker.io/library/alpine:latest sh -c 'echo $((6*7))' | grep 42",
 "distrobox": "distrobox version", "scx": "(su_ scx_bpfland > /tmp/scx.log 2>&1 &); sleep 6; cat /sys/kernel/sched_ext/state /sys/kernel/sched_ext/root/ops 2>/dev/null; grep -qx enabled /sys/kernel/sched_ext/state; R=$?; su_ pkill -x scx_bpfland; sleep 2; tail -3 /tmp/scx.log; cat /sys/kernel/sched_ext/state; test $R = 0", "borg": "export BORG_PASSPHRASE=x; borg init -e repokey /tmp/bb && borg create /tmp/bb::a /etc/hostname && borg list /tmp/bb | grep ^a", "clamav": "clamscan --version | grep -i clamav; sigtool --version; freshclam --version",
 "imagemagick": "magick -size 10x10 xc:red /tmp/r.png && identify /tmp/r.png | grep '10x10'", "exiftool": "su_ bpm install -y imagemagick >/dev/null 2>&1; magick -size 4x4 xc:blue /tmp/b.jpg; exiftool -Artist=BuzzOS /tmp/b.jpg | grep -i updated; exiftool -Artist /tmp/b.jpg | grep BuzzOS", "ncdu": "ncdu -o- /etc 2>/dev/null | head -c 40 | grep -i ncdu",
 "testdisk": "testdisk /version 2>&1 | grep -i version; photorec /version 2>&1 | grep -i version", "zig": "cd /tmp; printf 'const std=@import(\"std\");pub fn main() void{std.debug.print(\"{d}\\\\n\",.{6*7});}' > a.zig; zig run a.zig 2>&1 | grep 42; printf 'int main(){return 0;}' > c.c; zig cc c.c -o c && ./c && echo zigcc",
 "dotnet": "bash -lc 'cd /tmp && dotnet new console -o hola >/dev/null && cd hola && dotnet run' 2>&1 | tail -2 | grep -i hello",
 "clang": "su_ bpm install -y llvm 2>&1 | tail -1; printf 'int main(){return 42;}' > /tmp/a.c; clang /tmp/a.c -o /tmp/a; /tmp/a; test $? = 42 && echo clang-ok; ld.lld --version; clang -target bpf -c -x c /dev/null -o /tmp/b.o && echo bpf-ok",
 "bpftool": "su_ bpftool version", "dwarves": "pahole --version", "libdw": "eu-readelf -h /bin/ls | grep -i class",
})
def consola():
    """Programas de terminal y servidores: instalar desde el repositorio, usarlos de verdad, quitarlos. BUZZ_EXTRAS=a,b,c"""
    import atexit
    repo = os.environ["BUZZ_REPODIR"]
    with socket.socket() as t: t.bind(("127.0.0.1", 0)); port = t.getsockname()[1]
    r = subprocess.Popen([sys.executable, "-m", "http.server", str(port), "--bind", "127.0.0.1", "-d", repo], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); atexit.register(r.kill)
    p, run, shot, click, key = desk("consola.log")
    run("repo", f"for i in $(seq 60); do ip -4 route | grep -q default && break; sleep 1; done; export PS1='$ '; su_() {{ echo tester | sudo -S -p '' \"$@\"; }}; sed 's#https://bpk.buzzster.xyz#http://10.0.2.2:{port}#' /etc/bpm.conf > /tmp/c; su_ cp /tmp/c /etc/bpm.conf; su_ bpm update 2>&1 | grep 'firmado por'")
    if os.environ.get("BUZZ_KUP"):   # antes, el kernel nuevo del repositorio (podman sin root, LUKS, btrfs y sched_ext lo necesitan)
        run("kernel", "su_ bpm update >/dev/null; su_ bpm install -y linux 2>&1 | tail -2; ls /boot/vmlinuz-*", 240)
        run("sync", "sync"); run.console.send("su_ reboot\n"); time.sleep(8); run.login()
        run("kernel-nuevo", "uname -r; for i in $(seq 60); do ip -4 route | grep -q default && break; sleep 1; done; test -d /sys/kernel/sched_ext")
    for n in os.environ["BUZZ_EXTRAS"].split(","):
        run(f"instalar-{n}", f"cd; su_ bpm install -y {n} > /tmp/i 2>&1; R=$?; tail -2 /tmp/i; test $R = 0", 240)
        if f"instalar-{n}" in run.bad: continue
        run(f"usar-{n}", "(" + CONSOLA[n] + ")", 120)
        run(f"quitar-{n}", f"cd; su_ bpm remove {n} 2>&1 | tail -1; ! bpm list | grep '^{n} '", 60)
    run("final", "su_ bpm check | tail -1 | grep presentes")
    p.kill(); print("CONSOLA_OK" if not run.bad else f"CONSOLA_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def menus():
    """Clic derecho en las apps de la barra y de Inicio: tareas de la app, anclar y desanclar, mover, cerrar todas, desinstalar"""
    p, run, shot, click, key = desk("menus.log")
    rc = lambda x, y: (click(x, y, "right"), time.sleep(0.4))
    D, S = "~/.config/buzz-shell/dock", "~/.config/buzz-shell/start"
    rc(640, 776); shot("m1-brave"); key("esc")
    run("dos-ventanas", "(buzz-monitor >/dev/null 2>&1 &); sleep 1; (buzz-monitor >/dev/null 2>&1 &); sleep 4")
    rc(785, 776); shot("m2-ventana")
    key("esc"); rc(618, 776); click(690, 688); time.sleep(0.5)   # «Desanclar de la barra de tareas»
    run("desanclado", f"cat {D}; test -s {D} && ! grep -q brave {D}"); shot("m2b-sin-brave")
    key("esc", "esc"); click(508, 776); time.sleep(1); shot("m3-inicio")
    rc(560, 270); shot("m4-menu-inicio"); key("esc", "esc")
    run("registro", f"tail -2 $XDG_RUNTIME_DIR/buzz-shell.log; cat {D} {S}", must=False)
    p.kill(); print("MENUS_OK" if not run.bad else f"MENUS_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def taskbar():
    """Barra: ordenar iconos arrastrando, icono y deslizador de volumen; bordes y punteros de las ventanas"""
    p, run, shot, click, key = desk("taskbar.log")
    run("antes", "grep -c . ~/.config/buzz-shell/dock 2>/dev/null; amixer sget Master | tail -1", must=False)
    shot("t1-barra")
    # 5 ancladas + Inicio + búsqueda: centros en 486, 530, 574, 618…; la primera app a la última posición
    click.drag(596, 776, 785, 776, "t2-arrastrando"); click.move(640, 400); shot("t3-orden")
    run("orden", "cat ~/.config/buzz-shell/dock; tail -1 ~/.config/buzz-shell/dock | grep -x buzz-files")
    click(1120, 776); shot("t4-panel")
    run("volumen-antes", "amixer sget Master | grep -o '[0-9]*%' | head -1")
    # deslizador: panel de 360 px pegado a la derecha (908–1268), raya entre 968 y 1208
    click.drag(1072, 568, 1028, 568, "t5-volumen")
    run("volumen-cambiado", "sleep 2; amixer -M sget Master | grep -o '[0-9]*%' | head -1 | tr -d % | awk '{exit !($1>=20 && $1<=30)}'")
    click(944, 568)
    run("silenciado", "sleep 2; amixer sget Master | grep -q '\\[off\\]'"); shot("t6-mudo"); click(944, 568); key("esc")
    run("ventana", "(buzz-files >/dev/null 2>&1 &); sleep 4")
    shot("t7-ventana")
    p.kill(); print("TASKBAR_OK" if not run.bad else f"TASKBAR_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def files():
    """Explorador: pendrive FAT con etiqueta, móvil MTP (si está aft-mtp-mount), propiedades. Y que bpm check no dé falsos ausentes sin ser root"""
    global qemu
    img = f"{W}/usb.img"; subprocess.run(["truncate", "-s", "64M", img], check=True); subprocess.run(["mkfs.vfat", "-n", "MIS FOTOS", img], check=True, stdout=subprocess.DEVNULL)
    open(f"{W}/hola.txt", "w").write("hola\n"); subprocess.run(["mcopy", "-i", img, f"{W}/hola.txt", "::hola.txt"], check=True)
    mtp = f"{W}/movil"; os.makedirs(f"{mtp}/DCIM", exist_ok=True); open(f"{mtp}/DCIM/foto.txt", "w").write("una foto\n")
    q0 = qemu
    qemu = lambda extra, a, b: q0(extra + ["-device", "qemu-xhci,id=xh", "-drive", f"if=none,id=pen,format=raw,file={img}", "-device", "usb-storage,bus=xh.0,drive=pen,removable=on",
                                           "-device", f"usb-mtp,bus=xh.0,rootdir={mtp},desc=MovilPrueba,readonly=false"], a, b)
    p, run, shot, click, key = desk("files.log")
    run("limpio", "rm -f ~/antes.md5")   # lo deja el ensayo de actualización y mueve las filas de sitio
    run("check-sin-root", "bpm check; ! bpm check 2>&1 | grep -E '^.{0,9}falta'")
    run("permisos", "stat -c '%U:%G %a' /usr/bin/badmin; for d in /dev/vda1 /dev/vda2 /dev/vda3 /dev/vda ../etc /dev/../vda1; do badmin mount $d 2>&1 && exit 1; done; lsblk -o NAME,FSTYPE,LABEL 2>/dev/null")
    run("explorador", "(WAYLAND_DEBUG=1 buzz-files >/tmp/f.log 2>&1 &); sleep 5"); shot("f1-panel")
    run("usb", "D=$(readlink -f /dev/disk/by-label/MIS*); badmin mount $D; cat '/run/media/tester/MIS FOTOS/hola.txt' && touch '/run/media/tester/MIS FOTOS/nuevo' && grep 'MIS' /proc/mounts | grep nosuid | grep nodev; sleep 3"); shot("f2-montado")
    run("sistema-oculto", "! badmin mount $(readlink -f /dev/disk/by-label/BuzzOS)")
    # arrastrar un archivo a una carpeta; luego otra ruta escrita en la barra de dirección
    run("crear", "echo dato > ~/aaa.txt"); click(240, 77); time.sleep(1); shot("f4-con-archivo")
    click.drag(370, 450, 370, 226, "f5-arrastrando"); time.sleep(1); shot("f6-soltado")
    run("arrastrado", "ls ~ ~/Documentos; test -f ~/Documentos/aaa.txt && ! test -e ~/aaa.txt")
    click(700, 77); time.sleep(1); shot("f7-direccion"); key("shift-7", "u", "s", "r", "shift-7", "s", "h", "a", "tab"); time.sleep(1); shot("f8-escrita"); key("ret"); time.sleep(1); shot("f9-usr-share")
    # varios a la vez: Ctrl+clic y arrastrar el grupo a Música
    run("crear-varios", "cd; for i in 1 2 3; do echo $i > zz$i.txt; done"); key("ctrl-l", "shift-7", "h", "o", "m", "e", "shift-7", "t", "e", "s", "t", "e", "r", "ret"); time.sleep(1)
    click(370, 450); click.hold("ctrl", True); click(370, 482); click.hold("ctrl", False); shot("g1-dos")
    click.drag(370, 482, 370, 322, "g2-arrastrando-dos"); time.sleep(1); shot("g3-soltados")
    run("varios", "ls ~/Música; test -f ~/Música/zz1.txt && test -f ~/Música/zz2.txt && test -f ~/zz3.txt")
    # fuera de la ventana: a la terminal, que escribe la ruta
    key("meta_l-left"); run("terminal", "(WAYLAND_DEBUG=1 buzz-terminal >/tmp/t.log 2>&1 &); sleep 4"); key("meta_l-right"); time.sleep(1); shot("g4-lado-a-lado")
    key(*"touch", "spc"); click.drag(300, 428, 1000, 400, "g5-hacia-terminal"); time.sleep(1); shot("g6-en-terminal"); key("ret")
    run("traza", "grep -aE 'data_(device|source|offer)|button|start_drag' /tmp/f.log | tail -14 | cut -c1-150; grep -aE 'data_(device|source|offer)|ERROR|WARN' /tmp/t.log | tail -20 | cut -c1-170", must=False)
    run("a-otra-app", "sleep 1; find ~/zz1.txt ~/zz3.txt ~/aaa.txt -newer ~/Música 2>/dev/null | grep .")
    # el mismo disco desde el icono de la barra: menú con «Expulsar» y «Abrir»
    click(1059, 776); shot("f3-menu-expulsar"); key("esc")
    run("expulsar", "badmin umount $D && ! ls '/run/media/tester/MIS FOTOS' 2>/dev/null")
    # en las pruebas rápidas el programa de móviles puede no estar en el disco
    run("movil", "mkdir -p $XDG_RUNTIME_DIR/mtp/x && timeout 20 aft-mtp-mount $XDG_RUNTIME_DIR/mtp/x >/dev/null 2>&1; find $XDG_RUNTIME_DIR/mtp/x | head; cat $XDG_RUNTIME_DIR/mtp/x/*/DCIM/foto.txt && fusermount3 -u $XDG_RUNTIME_DIR/mtp/x", must=not os.environ.get("BUZZ_DEV"))
    p.kill(); print("FILES_OK" if not run.bad else f"FILES_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def notify():
    """Notificaciones: servicio D-Bus, emergentes, botones que contestan a la app, centro, «No molestar» y disco recién conectado"""
    global qemu
    img = f"{W}/usb2.img"; subprocess.run(["truncate", "-s", "64M", img], check=True); subprocess.run(["mkfs.vfat", "-n", "PENDRIVE", img], check=True, stdout=subprocess.DEVNULL)
    q0 = qemu; qemu = lambda extra, a, b: q0(extra + ["-device", "qemu-xhci,id=xh"], a, b)
    p, run, shot, click, key = desk("notify.log")
    run("bus", "export DBUS_SESSION_BUS_ADDRESS=unix:path=$XDG_RUNTIME_DIR/bus; pgrep -u tester -a dbus-daemon; dbus-send --session --print-reply --dest=org.freedesktop.Notifications /org/freedesktop/Notifications org.freedesktop.Notifications.GetServerInformation | grep BuzzOS")
    run("enviar", "notify-send -a brave-browser 'Descarga completa' 'El archivo <b>informe &amp; notas.pdf</b> ya está en la carpeta Descargas, listo para abrir.' && notify-send -u critical 'Importante' 'No desaparece solo'"); time.sleep(1); shot("n1-emergentes")
    run("con-botones", "(dbus-monitor --session \"interface='org.freedesktop.Notifications'\" > /tmp/mon.log 2>&1 &); sleep 1; dbus-send --session --print-reply --dest=org.freedesktop.Notifications /org/freedesktop/Notifications org.freedesktop.Notifications.Notify string:prueba uint32:0 string: string:'Llamada' string:'¿Contestar?' array:string:si,Contestar,no,Rechazar dict:string:variant: int32:30000"); time.sleep(1); shot("n2-botones")
    # botón izquierdo de la última tarjeta (pegada abajo a la derecha)
    click(990, 711); run("boton", "sleep 1; grep -A3 ActionInvoked /tmp/mon.log; grep -A3 ActionInvoked /tmp/mon.log | grep -q '\"si\"' && grep -q NotificationClosed /tmp/mon.log")
    time.sleep(7); shot("n3-solo-importante")
    click(1200, 776); time.sleep(1); shot("n4-centro")
    key("esc"); monitor(f"{W}/mon.sock", f"drive_add 0 if=none,id=pen2,format=raw,file={img}"); monitor(f"{W}/mon.sock", "device_add usb-storage,bus=xh.0,drive=pen2,id=pend"); time.sleep(3.5); shot("n5-disco")
    click(1050, 700); time.sleep(5); shot("n6-abierto"); run("registro", "grep -a lanzando $XDG_RUNTIME_DIR/buzz-shell.log | tail -3; pgrep -a buzz-files; ls -l /dev/sd* /dev/disk/by-label; timeout 5 buzz-files --drive x 2>&1 | tail -5", must=False); run("disco", "grep PENDRIVE /proc/mounts")
    run("imagen-mala", "dbus-send --session --print-reply --dest=org.freedesktop.Notifications /org/freedesktop/Notifications org.freedesktop.Notifications.CloseNotification uint32:99999; pgrep -x buzz-shell")
    p.kill(); print("NOTIFY_OK" if not run.bad else f"NOTIFY_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def editor():
    """Editor de texto: escribir, guardar eligiendo nombre, buscar y reemplazar, deshacer, aviso al cerrar sin guardar, abrir desde el Explorador"""
    p, run, shot, click, key = desk("editor.log")
    n = "pgrep -x buzz-edit | wc -l"
    run("abrir", "(buzz-edit >/tmp/e.log 2>&1 &); sleep 5"); shot("e1-vacio")
    key(*"hola", "spc", *"mundo", "ret", "tab", *"dos", "ret", *"hola"); time.sleep(0.5); shot("e2-escrito")
    key("ctrl-s"); time.sleep(1); shot("e3-guardar-como"); key(*["backspace"] * 16, *"nota", "dot", *"txt", "ret"); time.sleep(1)
    run("guardado", r"cat -A ~/Documentos/nota.txt; printf 'hola mundo\n\tdos\n\thola' | cmp - ~/Documentos/nota.txt"); shot("e4-guardado")
    key("ctrl-h"); time.sleep(0.5); key(*"hola", "tab", *"adios"); time.sleep(0.5); shot("e5-reemplazar"); key("ret", "ret", "esc", "ctrl-s"); time.sleep(1)
    run("reemplazado", "grep -c adios ~/Documentos/nota.txt; test $(grep -o adios ~/Documentos/nota.txt | wc -l) = 2"); key("ctrl-z", "ctrl-z", "ctrl-s"); time.sleep(1)
    run("deshecho", "grep -c hola ~/Documentos/nota.txt; ! grep adios ~/Documentos/nota.txt")
    # cerrar con cambios: pregunta; Esc cancela; Intro guarda
    key("ctrl-end", "x", "alt-f4"); time.sleep(1); shot("e6-aviso"); run("sigue", f"test $({n}) = 1"); key("esc"); run("sin-guardar", "! grep -q holax ~/Documentos/nota.txt")
    key("alt-f4"); time.sleep(1); key("ret"); time.sleep(2); run("cerrado-guardando", f"test $({n}) = 0 && grep holax ~/Documentos/nota.txt")
    run("abrir-varios", "seq 1 3000 | sed 's/$/ una línea bastante larga con acentos: canción, niño, 日本語, para comprobar cómo se ajusta al ancho de la ventana y dónde cae el cursor/' > ~/largo.txt; (xdg-open ~/Documentos/nota.txt &); sleep 4; (buzz-edit ~/largo.txt:1500 /etc/passwd ~/largo.txt:1500 /usr/bin/ls >>/tmp/e.log 2>&1 &); sleep 4"); shot("e7-varios")
    key("ctrl-tab"); time.sleep(0.5); key("shift-down", "shift-down", "shift-end"); time.sleep(0.5); shot("e8-seleccion"); key("alt-z"); time.sleep(0.5); shot("e9-sin-ajuste")
    run("solo-lectura", "test $(stat -c %U /etc/passwd) = root; cat /tmp/e.log; pgrep -x buzz-edit")
    p.kill(); print("EDITOR_OK" if not run.bad else f"EDITOR_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def dnd():
    """Depuración: arrastrar del Explorador a la terminal con trazas de Wayland"""
    p, run, shot, click, key = desk("dnd.log")
    run("abrir", "echo 1 > ~/zz1.txt; (WAYLAND_DEBUG=1 buzz-files >/tmp/f.log 2>&1 &); sleep 5"); key("meta_l-left")
    run("terminal", "(WAYLAND_DEBUG=1 buzz-terminal >/tmp/t.log 2>&1 &); sleep 4"); key("meta_l-right"); time.sleep(1); shot("h1")
    run("marca", "wc -l /tmp/f.log /tmp/t.log")
    click.drag(300, 428, 1000, 400, "h2"); time.sleep(2); shot("h3")
    # otra vez: con texto ya escrito en la terminal; y tras mover algo dentro del Explorador
    click(1000, 400); key("ctrl-u", *"touch", "spc"); click.drag(300, 428, 1000, 400); time.sleep(1.5); shot("h4")
    run("otro", "echo 2 > ~/aaa.txt"); time.sleep(3); click.drag(300, 428, 300, 226); time.sleep(1); shot("h5")
    click(1000, 400); key("ctrl-u"); click.drag(300, 428, 1000, 400); time.sleep(1.5); shot("h6")
    run("f", "grep -aE 'data_(device|source|offer)|button|start_drag' /tmp/f.log | tail -25 | cut -c1-150", must=False)
    run("t", "grep -aE 'data_(device|source|offer)' /tmp/t.log | tail -25 | cut -c1-150; tail -3 $XDG_RUNTIME_DIR/buzz-shell.log", must=False)
    p.kill()

def shortcuts():
    """Atajos de Windows y bloqueo: con la sesión bloqueada no se ve ni se escribe nada hasta poner la contraseña"""
    p, run, shot, click, key = desk("shortcuts.log")
    n = lambda app: f"pgrep -x {app} | wc -l"
    run("ayudante", "stat -c '%U %a' /usr/bin/buzz-unlock | grep -x 'root 4755' && buzz-unlock --can && printf tester | buzz-unlock && ! printf mala | buzz-unlock")
    key("ctrl-alt-t"); time.sleep(5); run("ctrl-alt-t", f"test $({n('buzz-terminal')}) = 1"); shot("s1-terminal")
    key("meta_l-left"); time.sleep(1); shot("s2-izquierda")
    key("meta_l-e"); time.sleep(5); run("win-e", f"test $({n('buzz-files')}) = 1"); key("meta_l-right"); time.sleep(1); shot("s3-derecha")
    key("alt-tab"); time.sleep(1); shot("s4-alt-tab")
    key("meta_l-up"); time.sleep(1); shot("s5-maximizada"); key("meta_l-down"); time.sleep(1); shot("s6-normal")
    key("meta_l-a"); time.sleep(1); shot("s7-panel"); key("esc")
    key("meta_l-l"); time.sleep(3); shot("s8-bloqueado")
    # lo tecleado no debe llegar a la terminal, ni los atajos abrir nada
    for k in "touch": key(k)
    key("spc", "c", "o", "l", "a", "d", "o", "ret"); time.sleep(5); shot("s9-clave-mala")
    key("ctrl-alt-t", "meta_l-i", "alt-f4"); time.sleep(4)
    run("sigue-bloqueado", f"! test -e ~/colado && test $({n('buzz-terminal')}) = 1 && test $({n('buzz-settings')}) = 0 && test $({n('buzz-files')}) = 1")
    shot("s10-sigue-bloqueado")
    key(*["backspace"] * 14); key(*"tester", "ret"); time.sleep(4); shot("s11-desbloqueado")
    key("meta_l-i"); time.sleep(5); run("desbloqueado", f"test $({n('buzz-settings')}) = 1")
    key("meta_l-m"); time.sleep(1); shot("s12-minimizadas")
    p.kill(); print("SHORTCUTS_OK" if not run.bad else f"SHORTCUTS_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def terminal():
    """buzz-terminal: pestañas, colores, teclado, aviso al cerrar con algo en marcha, copiar y pegar"""
    p, run, shot, click, key = desk("terminal.log")
    def typ(t):
        for ch in t: key_(ch)
    def key_(ch): monitor_fast(f"{W}/mon.sock", "sendkey " + {" ": "spc", "\n": "ret", "-": "slash", ";": "shift-comma", "/": "shift-7", ".": "dot"}.get(ch, ch))
    n = "pgrep -x buzz-terminal >/dev/null && ps -eo ppid,comm | awk -v p=$(pgrep -x buzz-terminal) '$1==p' | wc -l"
    run("abrir", "(cd /usr; setsid buzz-terminal >/tmp/t.log 2>&1 &); sleep 4; pgrep -x buzz-terminal"); shot("c1-terminal")
    typ("ls /usr\n"); time.sleep(1); shot("c2-ls")
    key("ctrl-shift-t"); time.sleep(1); run("dos-pestañas", n + " | grep -x 2"); typ("pwd\n"); time.sleep(0.5); shot("c3-pestañas")
    typ("sleep 500\n"); time.sleep(0.7); key("ctrl-shift-w"); time.sleep(0.7); shot("c4-aviso")
    run("sigue-abierta", n + " | grep -x 2; pgrep -x sleep")
    key("esc"); run("cancelar", n + " | grep -x 2"); key("ctrl-shift-w"); key("ret"); run("cerrada", "sleep 1; " + n + " | grep -x 1 && ! pgrep -x sleep")
    typ("htop\n"); time.sleep(2); shot("c5-htop"); typ("q"); time.sleep(0.5)
    typ("exit\n"); run("exit-cierra", "sleep 1; ! pgrep -x buzz-terminal"); run("registro", "cat /tmp/t.log", must=False)
    p.kill(); print("TERMINAL_OK" if not run.bad else f"TERMINAL_FAIL {run.bad}")
    if run.bad: sys.exit(1)

def rdp():
    """Escritorio remoto: FreeRDP → BuzzOS, BuzzOS → BuzzOS (dos VMs) y BuzzOS → servidor FreeRDP.
    FreeRDP (implementación independiente) se usa si está en BUZZ_FRDP=/carpeta/extraída; si no, se prueba solo BuzzOS ↔ BuzzOS"""
    global FWD, W, DISK
    port = 33000 + os.getpid() % 900; PW = "claveremota9"
    W0 = W; bad = []
    def check(name, ok):
        print(f"=== {name}: {'OK' if ok else 'FALLO'}", flush=True)
        if not ok: bad.append(name)
    # VM B (cliente): copia del disco antes de arrancar la A
    WB = W0 + "/b"; os.makedirs(WB, exist_ok=True); subprocess.run(["cp", DISK, f"{WB}/disk.qcow2"], check=True)
    # VM A: servidor
    FWD = port
    pa, ra, shota, clicka, keya = desk("rdp-a.log")
    ra("activar", f"echo {PW} | buzz-rdpd --enable && stat -c %a ~/.config/buzzos/remote/server.json | grep -x 600 && (setsid buzz-rdpd >~/rdpd.log 2>&1 </dev/null &) ; sleep 2; buzz-rdpd --status; pgrep -x buzz-rdpd")
    # VM B: cliente (copia ligera del mismo disco base, con los programas nuevos ya inyectados)
    FWD = None
    F = os.environ.get("BUZZ_FRDP")
    if F:
        env = dict(os.environ, DISPLAY=f":{90 + os.getpid() % 9}", LD_LIBRARY_PATH=f"{F}/usr/lib/x86_64-linux-gnu", PATH=f"{F}/usr/bin:" + os.environ["PATH"], HOME=W0)
        procs = [subprocess.Popen(["Xvfb", env["DISPLAY"], "-screen", "0", "1280x800x24"], env=env, stderr=subprocess.DEVNULL)]
        time.sleep(1)
        x = lambda c, t=15: subprocess.run(c, shell=True, env=env, capture_output=True, text=True, timeout=t)
        def grab(n): x(f"import -window root {W0}/{n}.png")
        con = f"xfreerdp /v:127.0.0.1:{port} /u:tester /cert:ignore /f /log-level:ERROR"
        b = x(con + " /p:otraclave99 /sec:nla", 25); print(b.stdout[-600:], b.stderr[-300:]); check("clave-mala-rechazada", "LOGON_FAILURE" in b.stdout + b.stderr or "AUTHENTICATION" in b.stdout + b.stderr)
        b = x(con + f" /p:{PW} /sec:tls", 25); check("sin-nla-rechazado", b.returncode not in (0, 124) and "NEGO" in (b.stdout + b.stderr).upper() or "SECURITY" in (b.stdout + b.stderr).upper())
        f = subprocess.Popen(con + f" /p:{PW} +clipboard", shell=True, env=env, stdout=open(f"{W0}/xfreerdp.log", "w"), stderr=subprocess.STDOUT); procs.append(f)
        time.sleep(5); grab("r1-freerdp"); check("freerdp-conectado", f.poll() is None)
        shota("r1-vm")
        x("xdotool mousemove 640 300 key super"); time.sleep(1.5); grab("r2-freerdp-inicio"); x("xdotool key Escape"); time.sleep(0.5)
        # RDP envía posiciones de tecla; el X de pruebas tiene teclado US y la VM español: «;» es ñ, «/» es -, la tecla 94 es < >, AltGr+2 es @
        def tecla(t):
            for part in re.split(r"([>@])", t):
                if part == ">": x("xdotool key shift+94")
                elif part == "@": x("xdotool keydown 108 key 11 keyup 108")
                elif part: x("xdotool type --delay 40 '" + part.replace("ñ", ";").replace("-", "/") + "'")
        ra("guion", "printf 'printf \"\\\\033]52;c;%%s\\\\007\" $(printf copiado-en-buzzos | base64)\\n' > ~/cp.sh; cat ~/cp.sh")
        x("xdotool key super+Return"); time.sleep(3); tecla("echo Teclado-OK ñ @ > tecla.txt"); x("xdotool key Return"); time.sleep(1); grab("r3-freerdp-terminal")
        ra("teclado", "cat ~/tecla.txt; grep -qx 'Teclado-OK ñ @' ~/tecla.txt")
        subprocess.run("printf 'pegado-desde-fuera' | xclip -selection clipboard", shell=True, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=5); time.sleep(1.5)
        tecla("echo "); x("xdotool key ctrl+shift+v"); time.sleep(1); tecla(" > pega.txt"); x("xdotool key Return"); time.sleep(1)
        ra("pegar", "grep -qx pegado-desde-fuera ~/pega.txt")
        tecla("bash cp.sh"); x("xdotool key Return"); time.sleep(2); grab("r4-freerdp-copiar")
        o = x("timeout 4 xclip -selection clipboard -o"); print("portapapeles:", o.stdout); check("copiar", o.stdout == "copiado-en-buzzos")
        procs.remove(f); subprocess.run(["pkill", "-P", str(f.pid)]); f.wait(8); time.sleep(1)
    # BuzzOS → BuzzOS
    W = WB; DISK = f"{WB}/disk.qcow2"
    try: pb, rb, shotb, clickb, keyb = desk("rdp-b.log")
    finally: W = W0
    def sb(n):
        global W
        W = WB; shotb(n); W = W0; os.replace(f"{WB}/{n}.png", f"{W0}/{n}.png")
    def kb(*k):
        global W
        W = WB; keyb(*k); W = W0
    names = {" ": "spc", ".": "dot", ":": "shift-dot"}
    def typ(t):
        for ch in t: monitor_fast(f"{WB}/mon.sock", f"sendkey {names.get(ch, ch)}")
    rb("abrir", f"(buzz-rdp 10.0.2.2:{port} >/tmp/r0 2>&1 &); sleep 4"); sb("s1-conexion")
    typ("tester"); kb("tab"); typ(PW); sb("s2-datos"); kb("ret"); time.sleep(3); sb("s3-certificado")
    pos = blue_button(f"{WB}/s3-certificado.ppm"); check("pide-confirmar-certificado", pos is not None)
    clickb(*(pos or (430, 300))); time.sleep(5); sb("s4-remoto"); shota("s4-vm-a")
    ra("sesion", "tail -3 ~/rdpd.log; ss -tn 2>/dev/null | head; ls $XDG_RUNTIME_DIR/buzz-remote.raw")
    kb("meta_l"); time.sleep(1.5); sb("s5-inicio-remoto"); kb("esc"); kb("ctrl-alt-ret"); time.sleep(2); sb("s6-ventana")
    rb("cliente", "cat /tmp/r0 | head; grep -c claveremota ~/.config/buzzos/remote/client.json | grep -x 0; pgrep -x buzz-rdp-sessio")
    rb("cerrar", "pkill -x buzz-rdp-sessio; pkill -x buzz-rdp; sleep 2"); ra("desconectado", "! ls $XDG_RUNTIME_DIR/buzz-remote.raw; pgrep -x buzz-rdpd"); shota("s7-vm-a-fin")
    if F:
        # algo reconocible que ver: un cartel rojo y un reloj que se mueve
        procs += [subprocess.Popen(c, shell=True, env=env) for c in ("exec xmessage -bg red -fg white -geometry 600x300+200+200 'Pantalla del servidor FreeRDP'", "exec xclock -update 1 -geometry 250x250+900+100")]
        procs.append(subprocess.Popen(f"exec freerdp-shadow-cli /port:{port + 1} -auth /sec:tls", shell=True, env=env, stdout=open(f"{W0}/shadow.log", "w"), stderr=subprocess.STDOUT)); time.sleep(2)
        js = '{"host":"10.0.2.2","port":%d,"user":"x","domain":"","password":"x","width":0,"height":0,"fullscreen":false,"clipboard":true,"sound":true}' % (port + 1)
        rb("a-freerdp-cert", f"echo '{js}' | buzz-rdp-session | tee /tmp/r1; grep -o '\"fp\":\"[^\"]*' /tmp/r1 | cut -d'\"' -f4 > /tmp/fp; test -s /tmp/fp")
        rb("a-freerdp", f"(echo '{js[:-1]},\"trusted\":\"'$(cat /tmp/fp)'\"}}' | buzz-rdp-session >/tmp/r2 2>&1 &); sleep 6; cat /tmp/r2; grep -q connected /tmp/r2"); sb("t1-a-freerdp")
        d = open(f"{WB}/t1-a-freerdp.ppm", "rb").read()[-1280 * 800 * 3:]
        check("imagen-del-servidor-freerdp", sum(d[i] > 200 and d[i + 1] < 50 and d[i + 2] < 50 for i in range(0, len(d), 300)) > 200)
        for q in procs: q.terminate()
    ra("ajustes", "(buzz-settings --page remote >/dev/null 2>&1 &); sleep 5"); shota("u1-ajustes")
    bad += ra.bad + rb.bad; pa.kill(); pb.kill()
    print("RDP_OK" if not bad else f"RDP_FAIL {bad}")
    if bad: sys.exit(1)

def blue_button(ppm):
    """Centro aproximado del primer botón de color de énfasis (zona azul maciza) de una captura"""
    d = open(ppm, "rb").read(); w, h = map(int, d.split(b"\n", 3)[1].split()); px = d[-w * h * 3:]
    def blue(x, y): r, g, b = px[(y * w + x) * 3:(y * w + x) * 3 + 3]; return r < 130 and 150 < g < 225 and b > 225
    for y in range(80, h - 80, 4):
        for x in range(330, 900, 6):
            if all(blue(x + i, y + j) for i, j in ((0, 0), (8, 0), (0, 3), (8, 3), (2, 20), (60, 1), (60, 20))): return x + 12, y + 10

def monitor_fast(sock, cmd):
    m = socket.socket(socket.AF_UNIX); m.connect(sock); m.settimeout(1)
    while b"(qemu)" not in m.recv(65536): pass
    m.sendall((cmd + "\n").encode()); time.sleep(0.12); m.close()

def archive():
    """Gestor de comprimidos: abrir, navegar, extraer, contraseña, crear y menú del Explorador"""
    p, run, shot, click, key = desk("archive.log")
    run("preparar", "cd ~/Descargas && mkdir -p 'Fotos de viaje/París' && echo hola > 'Fotos de viaje/París/notas.txt' && head -c 3000000 /dev/urandom > 'Fotos de viaje/mar.jpg' && "
        "bsdtar -a -cf fotos.zip 'Fotos de viaje' && bsdtar --format 7zip -cf fotos.7z 'Fotos de viaje' && zip -qr -P clave secreto.zip 'Fotos de viaje' && ls")
    run("inicio", "(buzz-archive >/tmp/a0 2>&1 &); sleep 4"); shot("z1-inicio"); run("cerrar1", "pkill -x buzz-archive; sleep 1")
    run("abrir-7z", "(buzz-archive fotos.7z >/tmp/a1 2>&1 &); sleep 4"); shot("z2-contenido"); run("cerrar2", "pkill -x buzz-archive; sleep 1")
    run("extraer-panel", "(buzz-archive --extract fotos.zip >/tmp/a2 2>&1 &); sleep 4"); shot("z3-extraer"); key("ret"); time.sleep(2); shot("z4-extraido")
    run("extraido", "cmp 'Fotos de viaje/mar.jpg' 'fotos/Fotos de viaje/mar.jpg' && cat 'fotos/Fotos de viaje/París/notas.txt'; pkill -x buzz-archive; sleep 1")
    run("con-clave", "(buzz-archive --extract secreto.zip >/tmp/a3 2>&1 &); sleep 4"); key("ret"); time.sleep(2); shot("z5-clave")
    key("m", "a", "l", "ret"); time.sleep(2); shot("z6-clave-mala"); key("c", "l", "a", "v", "e", "ret"); time.sleep(2); shot("z7-clave-buena")
    run("clave-extraido", "cmp 'Fotos de viaje/mar.jpg' 'secreto/Fotos de viaje/mar.jpg' && pkill -x buzz-archive && sleep 1")
    run("crear", "(buzz-archive --create 'Fotos de viaje' >/tmp/a4 2>&1 &); sleep 4"); shot("z8-crear"); key("ret"); time.sleep(2); shot("z9-creado")
    run("creado", "bsdtar -tf 'Fotos de viaje.zip' && pkill -x buzz-archive; sleep 1")
    run("explorador", "(buzz-files ~/Descargas >/tmp/a5 2>&1 &); sleep 4"); click(500, 370, "right"); shot("z10-menu-explorador")
    run("registros", "cat /tmp/a[0-5] | head -20; ls $XDG_RUNTIME_DIR | grep -c buzz-archive- | grep -x 0")
    p.kill(); print("ARCHIVE_OK" if not run.bad else f"ARCHIVE_FAIL {run.bad}")
    if run.bad: sys.exit(1)

{"tv": tv, "actualizatv": actualizatv, "ajustestv": ajustestv, "internettv": internettv, "canalestv": canalestv, "asistentetv": asistentetv, "release": release, "dispositivos": dispositivos, "dns": dns, "clip": clip, "cuenta": cuenta, "tienda": tienda, "pass": passw, "orden": orden, "steam": steam, "isocuenta": isocuenta, "grabar": grabar, "agenda": agenda, "campos": campos, "calc": calc, "vulkan": vulkan, "inicio": inicio, "medios": medios, "escritorio": escritorio, "pathvector": pathvector, "undo": undo, "ventanas": ventanas, "cortafuegos": cortafuegos, "recien": recien, "pantallas": pantallas, "consola": consola, "claves": claves, "vaapi": vaapi, "repocuda": repocuda, "nvidia": nvidia, "wine": wine, "wine2": wine2, "minima": minima, "seguridad": seguridad, "videos": videos, "papelera": papelera, "limpiar": limpiar, "extras": extras, "menus": menus, "dnd": dnd, "notify": notify, "editor": editor, "files": files, "shortcuts": shortcuts, "taskbar": taskbar, "terminal": terminal, "sound": sound, "upgrade": upgrade_core, "usb": usb_boot, "brave": brave, "archive": archive, "rdp": rdp, "inject": inject, "online": online, "actions": actions, "features": features, "install": install, "packages": packages, "superkey": superkey, "ctxmenu": ctxmenu, "dm": dm, "splash": splash, "debug-desktop": debug_desktop, "vga": vga_matrix, "keyboard": keyboard, "settings": settings_check, "installed-desktop": installed_desktop, "boot-bios": lambda: boot_installed(False), "boot-uefi": lambda: boot_installed(True),
 "desktop": desktop}[sys.argv[1]]()
