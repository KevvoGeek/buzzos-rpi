#!/bin/bash
# Imagen para grabar en una tarjeta microSD (o USB/NVMe) de la Raspberry Pi 5: BuzzOS-0.1-rpi5.img (+ .xz y .sha256)
#   p1 FAT32 «BOOT» (512 MiB, montada en /boot): firmware lee config.txt, cmdline.txt, kernel_2712.img, dtb y overlays
#   p2 ext4 «buzzos»: el sistema. En el primer arranque se agranda hasta el final de la tarjeta (pi-firstboot)
# El primer arranque abre el asistente (solo modo TV: usuario, idioma, zona horaria).
set -e
LFS=/mnt/lfs-pi5; OUT=/root/lfs-pi5/img; IMG=$OUT/BuzzOS-0.1-rpi5.img
grep -q PI_STAGE5_OK /root/lfs-pi5/logs/pi-stage5.out || { echo "falta pi-stage5.sh"; exit 1; }
mountpoint -q $LFS/proc && { echo "el chroot sigue montado"; exit 1; }
mkdir -p $OUT; W=$OUT/w; mkdir -p $W/boot $W/root
EXCL=(--exclude=/sources --exclude=/buildsys --exclude=/logs --exclude=/tools --exclude=/opt/xc --exclude=/var/cache/bpm/sources/*
      --exclude=/var/tmp/* --exclude=/tmp/* --exclude=/etc/resolv.conf.build --exclude=/usr/libexec/qemu-binfmt --exclude=/boot/*
      # claves propias de cada equipo (sshd crea las suyas al arrancar), restos de la compilación y firmware de TDT que no se
      # redistribuye (se baja con «sudo dvb-firmware-get»; la Astrometa no lo necesita)
      --exclude=/etc/ssh/ssh_host_* --exclude=/etc/machine-id --exclude=/var/lib/dbus/machine-id --exclude=/root/.python_history
      --exclude=/usr/lib/firmware/dvb-*.fw
      # en una tele no se compila ni se leen manuales: paquetes descargados, documentación, cabeceras y compiladores fuera
      --exclude=/var/cache/bpm/* --exclude=/usr/share/doc --exclude=/usr/share/man --exclude=/usr/share/info --exclude=/usr/include
      --exclude=/usr/lib/gcc --exclude=/usr/libexec/gcc --exclude=/usr/lib/*.a
      # los paquetes vienen de https://bpk.buzzster.xyz/rpi5: sin copia local del repositorio ni su índice
      --exclude=/var/lib/bpm/repo --exclude=/var/lib/bpm/sync/*)
# de las traducciones de otros programas, solo español e inglés
for l in $(ls $LFS/usr/share/locale); do case $l in es*|en*|locale.alias) ;; *) EXCL+=(--exclude=/usr/share/locale/$l) ;; esac; done
# tamaño: lo que ocupa el sistema + 10 % + 300 MiB de margen (el resto de la tarjeta se añade en el primer arranque)
USED=$(du -sxm "${EXCL[@]/=\//=$LFS/}" $LFS 2>/dev/null | cut -f1)   # du compara la ruta completa
BOOT=512; ROOT=$(( USED * 110 / 100 + 300 )); SIZE=$(( 4 + BOOT + ROOT ))
echo ">>> imagen de $SIZE MiB (sistema: $USED MiB)"
rm -f $IMG; truncate -s ${SIZE}M $IMG
ID=$(od -An -tx4 -N4 /dev/urandom | tr -d ' ')
sfdisk -q $IMG <<EOF
label: dos
label-id: 0x$ID
start=4MiB, size=${BOOT}MiB, type=c, bootable
start=$(( 4 + BOOT ))MiB, type=83
EOF
LOOP=$(losetup -fP --show $IMG); trap 'umount -R $W/boot $W/root 2>/dev/null; losetup -d $LOOP 2>/dev/null' EXIT
mkfs.vfat -F 32 -n BOOT ${LOOP}p1 >/dev/null
# un inodo por cada 8 KiB (el doble de lo normal): los temas de iconos son unos 150.000 archivos pequeños
mkfs.ext4 -q -L buzzos -i 8192 -O ^metadata_csum_seed ${LOOP}p2
mount ${LOOP}p2 $W/root; mkdir -p $W/root/boot; mount ${LOOP}p1 $W/root/boot
echo ">>> copiando el sistema"
# aquí nadie ha tocado la configuración: si un paquete dejó la suya como .bpknew, es la que vale
find $LFS/etc -xdev -name '*.bpknew' | while read -r f; do mv "$f" "${f%.bpknew}"; echo "configuración nueva: ${f%.bpknew}"; done
rsync -aHAX --numeric-ids "${EXCL[@]}" $LFS/ $W/root/
# lo que se ha dejado fuera tampoco figura en la lista de archivos de cada paquete: así «bpm check» no lo da por perdido
# (/boot se copia después, aparte)
python3 -I - $W/root <<'PY'
import os,sys,glob
R=sys.argv[1]; n=0
for f in glob.glob(R+'/var/lib/bpm/local/*/files'):
    l=open(f).read().splitlines(); k=[x for x in l if x.startswith('boot/') or os.path.lexists(os.path.join(R,x.rstrip('/')))]
    if len(k)!=len(l): n+=len(l)-len(k); open(f,'w').write(''.join(x+'\n' for x in k))
print(f">>> {n} archivos quitados de las listas de bpm")
PY
mkdir -p $W/root/{sources,tmp,var/tmp}; chmod 1777 $W/root/tmp $W/root/var/tmp; rmdir $W/root/sources
# /boot (FAT): sin dueños ni enlaces; lo que instaló el paquete linux-rpi y buzzos-pi
cp -r --no-preserve=ownership $LFS/boot/. $W/root/boot/
PU="$ID"
cat > $W/root/boot/cmdline.txt <<EOF
console=serial0,115200 console=tty1 root=PARTUUID=$PU-02 rootfstype=ext4 rootwait fsck.repair=yes quiet splash loglevel=3
EOF
R=$W/root
cat > $R/etc/fstab <<EOF
# /etc/fstab de BuzzOS para Raspberry Pi 5
PARTUUID=$PU-02  /      ext4  defaults,noatime  0 1
PARTUUID=$PU-01  /boot  vfat  defaults,noatime,quiet,umask=0022  0 2
proc      /proc          proc      nosuid,noexec,nodev  0 0
sysfs     /sys           sysfs     nosuid,noexec,nodev  0 0
devpts    /dev/pts       devpts    gid=5,mode=620       0 0
tmpfs     /run           tmpfs     defaults             0 0
devtmpfs  /dev           devtmpfs  mode=0755,nosuid     0 0
tmpfs     /dev/shm       tmpfs     nosuid,nodev         0 0
cgroup2   /sys/fs/cgroup cgroup2   nosuid,noexec,nodev  0 0
EOF
echo buzzos-pi > $R/etc/hostname
printf '127.0.0.1 localhost\n127.0.1.1 buzzos-pi\n::1       localhost ip6-localhost ip6-loopback\n' > $R/etc/hosts
# primer arranque: agrandar la raíz, y el asistente (buzz-dm entra solo como root y buzz-session abre buzz-tv-setup)
ln -sf ../init.d/pi-firstboot $R/etc/rc.d/rcS.d/S45pi-firstboot
touch $R/etc/buzzos-firstboot $R/etc/buzzos-live
[ -f $R/etc/buzz-dm.conf ] && sed -i 's/^autologin=.*/autologin=root/' $R/etc/buzz-dm.conf
sed -i 's#^1:2345:respawn:/sbin/agetty --noclear tty1 9600#1:2345:respawn:/sbin/agetty --noclear --autologin root tty1 9600#' $R/etc/inittab
# consola serie de la Pi (UART del conector de depuración): útil para ver el arranque sin pantalla
sed -i '/^S0:.*ttyS0/d' $R/etc/inittab   # la Pi 5 no tiene ttyS0, y el identificador S0 no puede repetirse
grep -q ttyAMA10 $R/etc/inittab || echo 'S0:2345:respawn:/sbin/agetty -L --autologin root 115200 ttyAMA10 vt100' >> $R/etc/inittab
# sin contraseña hasta el asistente (solo entra root en tty1 y por el puerto serie; ssh no permite contraseñas vacías)
sed -i 's#^root:[^:]*:#root::#' $R/etc/shadow
LFS=$R /root/lfs-pi5/scripts/image-bpm-conf.sh
sync; umount $W/root/boot; umount $W/root
e2fsck -fy ${LOOP}p2 >/dev/null 2>&1 || true
losetup -d $LOOP; trap - EXIT
echo ">>> comprimiendo"
rm -f $IMG.xz; xz -T0 -6 -k $IMG
(cd $OUT && sha256sum ${IMG##*/} ${IMG##*/}.xz > ${IMG##*/}.sha256)
ls -la $OUT; echo PI_IMG_OK
