# PC x86_64 (pensado para los mini PC con Celeron N2940 y 4 puertos Intel I210): lo que cambia al hacer la imagen del router
# Parte de BuzzOS para PC (/mnt/lfs), no del sistema de la tele. Disco GPT: 1 bios_grub · 2 EFI (/boot/efi, FAT) · 3 router (raíz, ext4)
# Arranca con GRUB en BIOS y en UEFI de 64 y de 32 bits (algunos Bay Trail lo traen así) y con buzzboot, que ofrece el núcleo anterior
# si el nuevo falla. El primer puerto de red trae internet y los demás son la casa (lo decide brouter al primer arranque)
PLACA_NOMBRE="PC x86_64"; KERNEL=linux-router; BASE_KERNEL=linux; PLACA_PAQUETES="glibc buzzboot linux-firmware-wifi"   # glibc: en el PC va aparte de buzzos-base
LFS=/mnt/lfs; REPO=$LFS/var/lib/bpm/repo/core; REPOS="$D/router/repo-x86 $REPO"; OBJDUMP=objdump
URL_REPOS="core=https://bpk.buzzster.xyz/core"
INICIO=2; ARRANQUE=256; P_BOOT=2; P_RAIZ=3; MNT_BOOT=/boot/efi
raiz_en() { echo "PARTUUID=$1-0000-4000-8000-00000000000$2"; }
particiones() {
  local u="0000-4000-8000-00000000000"
  sgdisk -n 1:2048:4095 -c 1:bios_grub -t 1:ef02 -n 2:$((INICIO*2048)):+${ARRANQUE}M -c 2:EFI -t 2:ef00 -n 3:$(((INICIO+ARRANQUE)*2048)):0 -c 3:router -t 3:8300 \
    -U $2-$u"0" $(for n in 1 2 3; do echo "-u $n:$2-$u$n"; done) $1 >/dev/null
}
sistema() { # agrandar la raíz en el primer arranque, sin sfdisk (en GPT hay que mover también la copia del final)
  echo x86 > $1/etc/buzzos-x86; mkdir -p $1/boot/efi
  mkdir -p $1/etc/rc.d/init.d; sed -e 's#^ *echo ", +" | sfdisk .*#      brouter ampliar "$disk" "$num"#; /^ *partx -u/d; s/la Raspberry Pi/el equipo/; s/de la tarjeta (o del disco USB\/NVMe)/del disco/' /mnt/lfs-pi5/etc/rc.d/init.d/pi-firstboot > $1/etc/rc.d/init.d/pi-firstboot
  chmod 755 $1/etc/rc.d/init.d/pi-firstboot; grep -q 'brouter ampliar' $1/etc/rc.d/init.d/pi-firstboot
  # sin escritorio: buzzboot espera poco
  mkdir -p $1/etc/buzzboot; echo 3 > $1/etc/buzzboot/timeout
}
arranque() { # raíz montada, identificador, archivo de la imagen (el disco es $LOOP)
  local M=$1 fs; fs=$(blkid -s UUID -o value ${LOOP}p$P_RAIZ)
  echo "root=$(raiz_en $2 $P_RAIZ) ro rootwait net.ifnames=0 console=tty0 console=ttyS0,115200 loglevel=4 panic=10" > $M/etc/buzzboot/options
  for d in dev proc sys; do mount --bind /$d $M/$d; done; trap 'umount $M/dev $M/proc $M/sys 2>/dev/null; umount -R $W/m 2>/dev/null; losetup -d $LOOP 2>/dev/null' EXIT
  chroot $M grub-install --target=i386-pc --boot-directory=/boot $LOOP 2>&1 | grep -v 'Installation finished'
  chroot $M grub-install --target=x86_64-efi --efi-directory=/boot/efi --removable --no-nvram 2>&1 | grep -v 'Installation finished'
  chroot $M grub-install --target=i386-efi --efi-directory=/boot/efi --removable --no-nvram 2>&1 | grep -v 'Installation finished'
  cat > $M/boot/grub/grub.cfg <<X
# BuzzOS Router: grub.cfg (en UEFI arranca antes buzzboot; GRUB queda para BIOS y como «modo avanzado»)
set default=0
set timeout=3
insmod part_gpt
insmod ext2
search --no-floppy --fs-uuid --set=root $fs
serial --unit=0 --speed=115200
terminal_input console serial
terminal_output console serial
if [ -f /boot/grub/kernels.cfg ] ; then source /boot/grub/kernels.cfg ; fi
menuentry "Reiniciar" { reboot }
X
  chroot $M /usr/sbin/buzzboot-update
  ls $M/boot/efi/EFI/BOOT $M/boot/efi/EFI/BuzzOS | tr '\n' ' '; echo
  umount $M/dev $M/proc $M/sys
}
