#!/bin/bash
# Imagen de BuzzOS Router para una placa: img/BuzzOS-Router-0.1-PLACA.img (+ .xz con XZ=1). uso: mk-router-img.sh [rpi5|bpi-r64|x86]
# Parte del sistema ya compilado de la tele (/mnt/lfs-pi5, que no se toca), sin escritorio, tele ni compiladores, y añade lo del router.
#   p1 FAT «BOOT» (en /boot): arranque; el router deja ahí wifi.txt con la clave inicial    p2 ext4 «router»: el sistema
set -e
P=${1:-rpi5}; D=/root/lfs-pi5; LFS=/mnt/lfs-pi5; REPO=$LFS/var/lib/bpm/repo/core; BPM=$D/buzzos/target/x86_64-unknown-linux-musl/release/bpm; KEY=/root/lfs/keys/buzzos.key
raiz_en() { echo "PARTUUID=$1-0$2"; }   # cómo se nombra una partición: identificador del disco, número
particiones() { # archivo, identificador, inicio y tamaño de /boot
  printf 'label: dos\nlabel-id: 0x%s\nstart=%sMiB, size=%sMiB, type=c, bootable\nstart=%sMiB, type=83\n' $2 $INICIO $ARRANQUE $((INICIO+ARRANQUE)) | sfdisk -q $1; }
P_BOOT=1; P_RAIZ=2; MNT_BOOT=/boot; BASE_KERNEL=linux-rpi; REPOS="$D/router/repo $REPO"; OBJDUMP=aarch64-linux-gnu-objdump; URL_REPOS=
. $D/router/placas/$P.sh; IMG=$D/img/BuzzOS-Router-0.1-$P.img; W=$D/img/rw$([ $P = rpi5 ] || echo -$P); mkdir -p $W
mountpoint -q $LFS/proc && { echo "el chroot sigue montado"; exit 1; }
# --- 1. qué paquetes se quedan y qué archivos sobran
QUEDAN=" buzzos-base bpm bsh bsvc bpower btime bedit sysfetch ca-certificates curl dhcpcd htop iw libmnl libnftnl libnl nano nftables openssh openssl sudo unbound wireless-regdb $PLACA_PAQUETES "
NUEVOS="linux-firmware-red dnsmasq hostapd ppp openvpn wireguard-tools bird2 bgpq4 pathvector brouter"
L=$LFS/var/lib/bpm/local; F=$W/fuera; : > $F.t; : > $F.q
for d in $L/*/; do n=$(basename $d); case "$QUEDAN" in *" $n "*) grep -v '/$' $d/files >> $F.q;; *) grep -v '/$' $d/files >> $F.t; echo "var/lib/bpm/local/$n" >> $F.t;; esac; done
sort -u $F.q -o $F.q; sort -u $F.t | comm -23 - $F.q | sed 's#^#/#; s/[][*?\\]/\\&/g' > $F
[ "$KERNEL" = $BASE_KERNEL ] || grep '^boot/\|^usr/lib/modules/' $L/$BASE_KERNEL/files | sed 's#^#/#' >> $F
EX=(/sources /buildsys /logs /tools '/opt/*' '/var/cache/bpm/*' '/var/lib/bpm/repo' '/var/lib/bpm/sync/*' '/var/tmp/*' '/tmp/*' '/proc/*' '/sys/*' '/dev/*' '/run/*' '/root/*' '/home/*' '/var/log/*'
    /etc/resolv.conf* '/etc/ssh/ssh_host_*' /etc/machine-id /var/lib/dbus '/usr/libexec/qemu-binfmt' /usr/libexec/gcc '/usr/lib/gcc' /usr/include '/usr/lib/*.a' '/usr/lib/*.la' '/usr/lib/python3*' '/usr/lib/perl5' '/usr/lib/cmake' /usr/lib/pkgconfig
    '/usr/share/doc' '/usr/share/man' '/usr/share/info' '/usr/share/icons' '/usr/share/cmake*' /usr/share/i18n /usr/share/groff '/usr/share/texi2any' '/usr/share/texinfo' '/usr/share/gdb' '/usr/share/gcc*' '/usr/share/automake*' '/usr/share/autoconf*' '/usr/share/bison' /usr/share/aclocal /usr/share/vim
    '/usr/share/locale/*' /usr/share/bpm/recipes '/usr/bin/*gcc*' '/usr/bin/*g++*' /usr/bin/cpp /usr/bin/c++ /usr/bin/cc '/usr/bin/gcov*' /usr/bin/lto-dump '/usr/bin/python3*' '/usr/bin/perl*' '/usr/bin/vim*' /usr/bin/gdb '/usr/bin/gp-*' /usr/bin/gprofng '/etc/skel/*' /etc/buzz-shell /etc/buzz-dm.conf /etc/bluetooth /etc/bfw /etc/alsa /etc/bcec /usr/lib/firmware/dvb-*.fw
    /etc/rc.d/rc?.d/S01splash /etc/rc.d/rc?.d/S99splash '/etc/rc.d/rc?.d/*bfw' '/etc/rc.d/rc?.d/*unbound' '/etc/rc.d/rc?.d/*dhcpcd' '/etc/rc.d/rc?.d/*bcec' '/etc/rc.d/rc?.d/*badmin' '/etc/rc.d/rc?.d/*seatd' '/etc/rc.d/rc?.d/*dbus' '/etc/rc.d/rc?.d/*blue*' '/etc/rc.d/rc?.d/*wpa*' '/etc/rc.d/rc?.d/*sshd')
printf '%s\n' "${EX[@]}" >> $F
R=$W/raiz; mountpoint -q $W/raiz && { echo "$R está montado"; exit 1; }; mkdir -p $R
echo ">>> sistema $(date +%T)"; rsync -aHAX --numeric-ids --delete --delete-excluded --exclude-from=$F $LFS/ $R/
mkdir -p $R/{tmp,var/tmp,var/log,run,proc,sys,dev,root,home,opt,etc/bpm}; chmod 1777 $R/tmp $R/var/tmp; chmod 700 $R/root
# --- 2. lo del router, desde un repositorio de paso (dentro de la raíz, para que lo vea bpm)
touch $R/etc/buzzos-router; mkdir -p $R/repo-r; for n in $NUEVOS $KERNEL bpm; do f=$(ls -t $(for r in $REPOS; do echo $r/$n-[0-9]*.bpk; done) 2>/dev/null | head -1); [ -n "$f" ] || { echo "falta el paquete $n"; exit 1; }; cp $f $R/repo-r/; echo "  ${f##*/}"; done
$BPM repo-index $R/repo-r --name core --sign $KEY >/dev/null
printf '[[repo]]\nname = "core"\nurl = "file:///repo-r"\n' > $R/etc/bpm.conf; cp /etc/resolv.conf $R/etc/resolv.conf
mkdir -p $R/dev; mount --bind /dev $R/dev; mount -t proc proc $R/proc; trap 'umount $R/dev $R/proc 2>/dev/null' EXIT
# los avisos de paquetes que «ya no están» no importan: lo quitado sobraba. El kernel va primero, para que quede uno solo
rm -f $R/etc/buzzos-pi; chroot $R /usr/bin/bpm update >/dev/null; chroot $R /usr/bin/bpm upgrade -y; [ $KERNEL = linux-rpi ] || chroot $R /usr/bin/bpm install -y $KERNEL; chroot $R /usr/bin/bpm install -y $NUEVOS
[ $P != rpi5 ] || cp -a $LFS/etc/buzzos-pi $R/etc/ 2>/dev/null || true
FALTAN=$(cd $R; for f in $(find usr/bin usr/sbin usr/lib/pppd -type f -perm /111); do $OBJDUMP -p $f 2>/dev/null | awk -v f=$f '/NEEDED/{print $2, f}'; done | while read -r l f; do [ -e usr/lib/$l ] || find usr/lib -name $l | grep -q . || echo "$f($l)"; done); [ -z "$FALTAN" ] || { echo "AVISO, sin sus bibliotecas:" $FALTAN; }
umount $R/dev $R/proc; trap - EXIT; rm -r $R/repo-r
# --- 3. configuración
sed -i '/^[0-9]:2345:respawn/d; /^S0:/d' $R/etc/inittab
sed -i 's|^# End /etc/inittab|rt:2345:respawn:/usr/bin/brouter daemon >>/var/log/brouter.log 2>\&1\np1:2345:respawn:/usr/bin/brouter pantalla </dev/tty1 >/dev/tty1 2>/dev/null\n&|' $R/etc/inittab
sed -i 's#^root:[^:]*:#root:!:#' $R/etc/shadow     # nadie entra por consola: se administra por la web
echo buzzos-router > $R/etc/hostname; printf '127.0.0.1 localhost\n127.0.1.1 buzzos-router\n::1       localhost ip6-localhost ip6-loopback\n' > $R/etc/hosts
printf '# el propio router pregunta a su DNS (unbound)\nnameserver 127.0.0.1\noptions timeout:3\n' > $R/etc/resolv.conf
echo 'UTC' > /dev/null; ln -sf /usr/share/zoneinfo/Europe/Madrid $R/etc/localtime
ln -sf ../init.d/pi-firstboot $R/etc/rc.d/rcS.d/S45pi-firstboot
if declare -F sistema >/dev/null; then sistema $R; fi
find $R/etc/rc.d -xtype l -delete   # arranques de servicios que se quitaron (cups…)
if [ -n "$URL_REPOS" ]; then { echo "# /etc/bpm.conf — repositorios de bpm (los índices tienen que venir firmados por una clave de /etc/bpm/keys/)"; for x in $URL_REPOS; do printf '[[repo]]\nname = "%s"\nurl = "%s"\n' ${x%%=*} ${x#*=}; done; } > $R/etc/bpm.conf
else BUZZ_REPO_URL=${BUZZ_REPO_URL-https://bpk.buzzster.xyz/rpi5} LFS=$R $D/scripts/image-bpm-conf.sh; fi
rm -rf $R/var/cache/bpm; mkdir -p $R/var/cache/bpm
# lo que se quitó arriba (documentación, cabeceras…) sale también de las listas de bpm: así «bpm check» da todo bien
python3 -I - $R $MNT_BOOT <<'PY'
import os,sys,glob
R,B=sys.argv[1],sys.argv[2].strip('/')+'/'; n=0
for f in glob.glob(R+'/var/lib/bpm/local/*/files'):
    l=open(f).read().splitlines(); k=[x for x in l if (B!='boot/' and x.startswith(B)) or os.path.lexists(os.path.join(R,x.rstrip('/')))]
    if len(k)!=len(l): n+=len(l)-len(k); open(f,'w').write(''.join(x+'\n' for x in k))
print(f">>> {n} archivos quitados de las listas de bpm")
PY
# --- 4. imagen
USED=$(du -sxm $R | cut -f1); ROOT=$(( USED * 130 / 100 + 500 )); echo ">>> imagen: sistema de $USED MiB $(date +%T)"
rm -f $IMG; truncate -s $(( INICIO + ARRANQUE + ROOT ))M $IMG; ID=$(od -An -tx4 -N4 /dev/urandom | tr -d ' ')
particiones $IMG $ID
LOOP=$(losetup -fP --show $IMG); M=$W/m; mkdir -p $M; trap 'umount -R $M 2>/dev/null; losetup -d $LOOP 2>/dev/null' EXIT
mkfs.vfat -F 32 -n BOOT ${LOOP}p$P_BOOT >/dev/null; mkfs.ext4 -q -L router -O ^metadata_csum_seed ${LOOP}p$P_RAIZ
mount ${LOOP}p$P_RAIZ $M; mkdir -p $M$MNT_BOOT; mount ${LOOP}p$P_BOOT $M$MNT_BOOT
if [ $MNT_BOOT = /boot ]; then rsync -aHAX --numeric-ids --exclude='/boot/*' $R/ $M/; cp -r --no-preserve=ownership $R/boot/. $M/boot/; else rsync -aHAX --numeric-ids --exclude="$MNT_BOOT/*" $R/ $M/; fi
printf '%s  /      ext4  defaults,noatime  0 1\n%s  '$MNT_BOOT'  vfat  defaults,noatime,quiet,umask=0077  0 2\nproc      /proc          proc      nosuid,noexec,nodev  0 0\nsysfs     /sys           sysfs     nosuid,noexec,nodev  0 0\ndevpts    /dev/pts       devpts    gid=5,mode=620       0 0\ntmpfs     /run           tmpfs     defaults             0 0\ndevtmpfs  /dev           devtmpfs  mode=0755,nosuid     0 0\ntmpfs     /dev/shm       tmpfs     nosuid,nodev         0 0\ncgroup2   /sys/fs/cgroup cgroup2   nosuid,noexec,nodev  0 0\n' $(raiz_en $ID $P_RAIZ) $(raiz_en $ID $P_BOOT) > $M/etc/fstab
arranque $M $ID $IMG; ls $M/boot | grep -vE 'dtb$' | tr '\n' ' '; umount -R $M; e2fsck -fy ${LOOP}p$P_RAIZ >/dev/null 2>&1 || true; losetup -d $LOOP; trap - EXIT
[ -z "$XZ" ] || xz -T6 -6 -kf $IMG
ls -la $IMG*; echo ROUTER_IMG_OK $(date +%T)
