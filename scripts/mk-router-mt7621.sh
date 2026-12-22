#!/bin/bash
# Imagen de BuzzOS Router para el Redmi AC2100 (MT7621). Desde los paquetes de router/repo-mipsel, sin árbol de partida:
#   img/BuzzOS-Router-0.1-ac2100-kernel1.bin   uImage para la partición «kernel» (0x600000, 4 MiB)
#   img/BuzzOS-Router-0.1-ac2100-rootfs0.bin   imagen UBI para la partición «ubi» (0xa00000, 117,5 MiB), con un volumen «rootfs» UBIFS
#   img/BuzzOS-Router-0.1-ac2100-qemu.img      la misma raíz en ext4, para probarla en QEMU (Malta)
# uso: mk-router-mt7621.sh
set -e
D=/root/lfs-pi5; S=$D/src/ac2100; REPO=$D/router/repo-mipsel; KEY=/root/lfs/keys/buzzos.key; W=$D/img/rw-ac2100; R=$W/raiz
BPM=$D/buzzos/target/x86_64-unknown-linux-musl/release/bpm; MB=$D/buzzos/target/mipsel-unknown-linux-musl/release
mkdir -p $W $D/img; mountpoint -q $R && { echo "$R está montado"; exit 1; }
PAQUETES="musl busybox openssl libmnl libnftnl nftables libnl iw hostapd unbound dnsmasq dhcpcd ppp wireguard-tools iproute2 curl wireless-regdb
  linux-firmware-mt76 ncurses readline bird2 bgpq4 pathvector linux-mt7621 brouter bpm"
# --- 1. brouter y bpm para mipsel (los del resto ya están en el repositorio)
. $S/env.sh; . ~/.cargo/env; REL=$(date +%y%m%d%H%M)
(cd $D/buzzos; cargo +nightly build --release -p brouter -p bpm --target mipsel-unknown-linux-musl -Zbuild-std=std,panic_abort 2>&1 | tail -1)
p=$(mktemp -d); install -Dm755 $MB/brouter $p/usr/bin/brouter; install -d -m700 $p/etc/brouter; install -d $p/usr/share/brouter/complementos
BPM_ARCH=mipsel $BPM pack $p --name brouter --version 0.1.0-$REL --description "BuzzOS Router: la web de administración y el cerebro del router" \
  --depends busybox,linux-firmware-mt76,dnsmasq,unbound,dhcpcd,hostapd,ppp,nftables,iproute2,iw,wireless-regdb,wireguard-tools,bird2,bgpq4,pathvector,openssl,curl -o $REPO >/dev/null; rm -rf $p
p=$(mktemp -d); install -Dm755 $MB/bpm $p/usr/bin/bpm; BPM_ARCH=mipsel $BPM pack $p --name bpm --version 0.1.0-$REL --description "Gestor de paquetes de BuzzOS" --depends musl,curl -o $REPO >/dev/null; rm -rf $p
# el complemento del portal cautivo (solo un archivo; no va en la imagen: se instala desde la Tienda)
R2=$D/buzzos/recipes/rt-portal; V2=$(sed -n 's/^version = "\(.*\)"/\1/p' $R2/BUILD.toml)
if [ ! -e $REPO/rt-portal-$V2-1-mipsel.bpk ]; then p=$(mktemp -d); install -Dm644 $R2/portal.toml $p/usr/share/brouter/complementos/portal.toml
  BPM_ARCH=mipsel $BPM pack $p --name rt-portal --version $V2-1 --description "$(sed -n 's/^description = "\(.*\)"/\1/p' $R2/BUILD.toml)" --depends brouter -o $REPO >/dev/null; rm -rf $p; fi
# solo la última versión de cada paquete en el índice
$BPM repo-index $REPO --name mt7621 --sign $KEY >/dev/null
# --- 2. la raíz: los paquetes instalados con bpm (sus listas de archivos quedan para «bpm check» y las actualizaciones)
rm -rf $R; mkdir -p $R/{usr/bin,usr/sbin,usr/lib,etc,var,run,tmp,proc,sys,dev,root,boot,mnt}; ln -s usr/bin $R/bin; ln -s usr/sbin $R/sbin; ln -s usr/lib $R/lib
chmod 1777 $R/tmp; chmod 700 $R/root; mkdir -p $R/etc/bpm/keys; cp /root/lfs/keys/buzzos.pub $R/etc/bpm/keys/
# bpm lee file:// dentro de la raíz: el repositorio va dentro (con enlaces duros) mientras se instala
mkdir -p $R/repo-r; cp -l $REPO/*.bpk $REPO/index.toml $REPO/index.toml.sig $R/repo-r/; printf '[[repo]]\nname = "mt7621"\nurl = "file:///repo-r"\n' > $R/etc/bpm.conf
BPM_ARCH=mipsel $BPM --root $R update >/dev/null; BPM_ARCH=mipsel $BPM --root $R install -y $PAQUETES >/dev/null; rm -r $R/repo-r
for n in $PAQUETES; do [ -d $R/var/lib/bpm/local/$n ] || { echo "no se instaló $n"; exit 1; }; done
# --- 3. configuración del sistema
printf '# /etc/bpm.conf — repositorios de bpm (los índices tienen que venir firmados por una clave de /etc/bpm/keys/)\n[[repo]]\nname = "mt7621"\nurl = "https://bpk.buzzster.xyz/mt7621"\n' > $R/etc/bpm.conf
cat > $R/etc/passwd <<'X'
root:x:0:0:root:/root:/bin/sh
dhcpcd:x:52:52:dhcpcd:/var/lib/dhcpcd:/bin/false
unbound:x:88:88:unbound:/var/lib/unbound:/bin/false
bird:x:89:89:bird:/run/bird:/bin/false
nobody:x:65534:65534:nobody:/:/bin/false
X
cat > $R/etc/group <<'X'
root:x:0:
dhcpcd:x:52:
unbound:x:88:
bird:x:89:
nogroup:x:65534:
X
printf 'root:!:20000:0:99999:7:::\ndhcpcd:!:20000::::::\nunbound:!:20000::::::\nbird:!:20000::::::\nnobody:!:20000::::::\n' > $R/etc/shadow; chmod 600 $R/etc/shadow
echo buzzos-router > $R/etc/hostname; printf '127.0.0.1 localhost\n127.0.1.1 buzzos-router\n::1       localhost ip6-localhost ip6-loopback\n' > $R/etc/hosts
printf '# el propio router pregunta a su DNS (unbound)\nnameserver 127.0.0.1\noptions timeout:3\n' > $R/etc/resolv.conf
printf 'export PATH=/usr/sbin:/usr/bin\nexport PS1="\\h:\\w# "\n' > $R/etc/profile; echo /bin/sh > $R/etc/shells
printf 'NAME="BuzzOS Router"\nID=buzzos\nVERSION_ID=0.1\nPRETTY_NAME="BuzzOS Router 0.1 (Redmi AC2100)"\n' > $R/etc/os-release
touch $R/etc/buzzos-router; echo ac2100 > $R/etc/buzzos-mt7621
# la hora de España sin el archivo de zonas: la regla POSIX basta para musl
echo 'CET-1CEST,M3.5.0,M10.5.0/3' > $R/etc/TZ
cat > $R/etc/inittab <<'X'
# /etc/inittab de busybox
::sysinit:/etc/init.d/rcS
::respawn:/usr/bin/brouter daemon >>/var/log/brouter.log 2>&1
::respawn:/usr/sbin/ntpd -n -p pool.ntp.org -p time.cloudflare.com
ttyS0::respawn:/sbin/getty -L 115200 ttyS0 vt100
::ctrlaltdel:/sbin/reboot
::shutdown:/etc/init.d/rcK
X
mkdir -p $R/etc/init.d
cat > $R/etc/init.d/rcS <<'X'
#!/bin/sh
# arranque de BuzzOS Router (Redmi AC2100)
mount -t proc proc /proc; mount -t sysfs sys /sys; mount -t devtmpfs dev /dev 2>/dev/null; mkdir -p /dev/pts /dev/shm; mount -t devpts devpts /dev/pts; mount -t tmpfs -o mode=1777 shm /dev/shm
mount -t tmpfs -o mode=755,nosuid,nodev run /run; mount -t tmpfs -o mode=1777,nosuid,nodev tmp /tmp; mount -o remount,rw / 2>/dev/null
mkdir -p /var/log /var/lib /var/tmp /run/lock; chmod 1777 /var/tmp; [ -L /var/run ] || { rm -rf /var/run; ln -s /run /var/run; }
hostname -F /etc/hostname; export TZ=$(cat /etc/TZ)
# la última hora conocida (no hay reloj con pila): así los certificados valen hasta que ntpd la corrija
[ -f /var/lib/hora ] && [ "$(date +%s)" -lt "$(cat /var/lib/hora)" ] && date -s "@$(cat /var/lib/hora)" >/dev/null
for m in /proc/sys/kernel/printk; do echo 4 > $m; done
# los módulos del Wi-Fi (no hay udev que los cargue)
for m in mt7603e mt7615e; do modprobe $m 2>/dev/null; done
mkdir -p /var/lib/unbound /var/lib/dhcpcd /run/bird; [ -s /var/lib/unbound/root.key ] || cp /usr/share/unbound/root.key /var/lib/unbound/root.key; chown -R unbound:unbound /var/lib/unbound; chown bird:bird /run/bird
[ -f /var/lib/semilla ] && cat /var/lib/semilla > /dev/urandom; dd if=/dev/urandom of=/var/lib/semilla bs=512 count=1 2>/dev/null
ip link set lo up
# los puertos con nombre en el device-tree (el de internet es «wan»; el núcleo lo llama eth1): como hace OpenWrt
for n in /sys/class/net/*; do i=${n##*/}; l=$(tr -d '\000' < $n/of_node/label 2>/dev/null); [ -n "$l" ] && [ "$l" != "$i" ] && [ ! -e /sys/class/net/$l ] && ip link set "$i" name "$l"; done
# LED: blanco fijo cuando arranca
for l in /sys/class/leds/amber:status /sys/class/leds/*amber*status*; do [ -e $l/brightness ] && echo 0 > $l/brightness; done
for l in /sys/class/leds/white:status /sys/class/leds/*white*status*; do [ -e $l/brightness ] && echo 1 > $l/brightness; done
# sin pantalla: lo del arranque queda guardado y, si a los 3 minutos no va, el LED avisa en ámbar parpadeando
( sleep 180; { date; uname -a; cat /proc/mtd; ip -br link; ip -br addr; ps; tail -50 /var/log/brouter.log; dmesg; } > /var/log/arranque.txt 2>&1; sync
  pidof brouter >/dev/null && pidof dnsmasq >/dev/null && exit 0
  for l in /sys/class/leds/*white*status*; do echo 0 > $l/brightness; done; for l in /sys/class/leds/*amber*status*; do echo timer > $l/trigger; done ) &
X
cat > $R/etc/init.d/rcK <<'X'
#!/bin/sh
date +%s > /var/lib/hora; dd if=/dev/urandom of=/var/lib/semilla bs=512 count=1 2>/dev/null; sync
X
chmod 755 $R/etc/init.d/rcS $R/etc/init.d/rcK
# brouter apaga y reinicia con «shutdown»: en busybox son reboot/poweroff
printf '#!/bin/sh\n# shutdown -r|-h now, como lo pide brouter\ncase "$1" in -h|-P) exec poweroff ;; *) exec reboot ;; esac\n' > $R/usr/sbin/shutdown; chmod 755 $R/usr/sbin/shutdown
echo "$(date +%s)" > $R/var/lib/hora 2>/dev/null || { mkdir -p $R/var/lib; date +%s > $R/var/lib/hora; }
rm -rf $R/var/cache/bpm; mkdir -p $R/var/cache/bpm
K=$(ls $R/usr/lib/modules); depmod -b $R/usr -a $K 2>/dev/null || depmod -b $R -a $K
# --- 4. imágenes
cp $R/boot/kernel1.bin $D/img/BuzzOS-Router-0.1-ac2100-kernel1.bin
# NAND de 128 MiB: páginas de 2 KiB, bloques de 128 KiB (LEB de 124 KiB)
mkfs.ubifs -r $R -m 2048 -e 126976 -c 1000 -x zstd -o $W/rootfs.ubifs --squash-uids 2>/dev/null || mkfs.ubifs -r $R -m 2048 -e 126976 -c 1000 -x lzo -o $W/rootfs.ubifs
printf '[rootfs]\nmode=ubi\nimage=%s\nvol_id=0\nvol_type=dynamic\nvol_name=rootfs\nvol_flags=autoresize\n' $W/rootfs.ubifs > $W/ubinize.ini
ubinize -m 2048 -p 128KiB -o $D/img/BuzzOS-Router-0.1-ac2100-rootfs0.bin $W/ubinize.ini
T=$(stat -c %s $D/img/BuzzOS-Router-0.1-ac2100-rootfs0.bin); echo "rootfs0.bin: $((T/1048576)) MiB de 117"; [ $T -le $((0x7580000)) ] || { echo "no cabe"; exit 1; }
# para QEMU: ext4 con la misma raíz
Q=$D/img/BuzzOS-Router-0.1-ac2100-qemu.img; rm -f $Q; truncate -s 512M $Q; mkfs.ext4 -q -F -L router -d $R $Q
(cd $D/img; sha256sum BuzzOS-Router-0.1-ac2100-kernel1.bin BuzzOS-Router-0.1-ac2100-rootfs0.bin > BuzzOS-Router-0.1-ac2100.sha256)
du -sh $R | cut -f1 | sed 's/^/raíz: /'; for x in sbin/init bin/sh bin/mount usr/bin/brouter usr/sbin/dnsmasq; do [ -e "$R/$x" ] || [ -L "$R/$x" ] || { echo "a la raíz le falta /$x"; exit 1; }; done
echo IMAGEN_AC2100_OK
