#!/bin/bash
# Genera BuzzOS-<ver>-x86_64.iso (live + instalador) a partir de /mnt/lfs-pi5
set -e
LFS=/mnt/lfs-pi5
OUT=/root/lfs-pi5/iso
W=$OUT/work
VER=0.1
S=/root/lfs-pi5/scripts
KVER=$(ls $LFS/boot | sed -n 's/^vmlinuz-//p' | head -1)
[ -n "$KVER" ] || { echo "no hay kernel en $LFS/boot"; exit 1; }
# comprobaciones de cordura: un kernel sin módulos arranca, pero sin red, sonido ni GPU
MODV=$(ls $LFS/lib/modules | head -1)
n=$(find $LFS/lib/modules/$MODV/kernel -name '*.ko*' 2>/dev/null | wc -l)
[ "$n" -gt 100 ] || { echo "!!! $LFS/lib/modules/$MODV solo tiene $n módulos: el kernel no se instaló bien"; exit 1; }
for m in snd-hda-intel snd-hda-codec-generic i915 amdgpu; do
  find $LFS/lib/modules/$MODV/kernel -name "$m.ko*" | grep -q . || { echo "!!! falta el módulo $m"; exit 1; }
done
# si /boot/config es bastante más nuevo que vmlinuz, la última compilación del kernel no llegó a copiarlo
KCONF=$(ls $LFS/boot/config-* | head -1)
[ "$(stat -c %Y $KCONF)" -le "$(( $(stat -c %Y $LFS/boot/vmlinuz-$KVER) + 600 ))" ] \
  || { echo "!!! $KCONF es más nuevo que vmlinuz-$KVER: la compilación del kernel falló"; exit 1; }
$S/chroot-umount.sh
rm -rf $W; mkdir -p $W/iso/{boot/grub,buzzos} $W/initrd

echo ">>> squashfs del sistema"
# con el repositorio en línea, los .bpk no van en la ISO ni se copian al instalar
SIN_REPO=(); grep -q '^url = "file://' $LFS/etc/bpm.conf || SIN_REPO=('var/lib/bpm/repo')
mksquashfs $LFS $W/iso/buzzos/root.sfs -noappend -comp zstd -Xcompression-level 19 -b 1M -quiet \
  -wildcards -e 'build-nv' 'etc/ssh/ssh_host_*' 'sources' 'buildsys' 'logs' 'tools' 'dev/*' 'proc/*' 'sys/*' 'run/*' 'tmp/*' \
  'var/tmp/*' 'var/cache/bpm/*' 'root/.bash_history' 'etc/resolv.conf.build' "${SIN_REPO[@]}"

echo ">>> initramfs"
cd $W/initrd
mkdir -p usr/{bin,sbin,lib} dev proc sys run newroot
ln -s usr/bin bin; ln -s usr/sbin sbin; ln -s usr/lib lib; ln -s usr/lib lib64
BINS="bash mount umount switch_root blkid mkdir sleep cat cp sed seq grep touch ls rm"
for b in $BINS; do
  p=$(chroot $LFS /usr/bin/bash -c "command -v $b") || { echo "falta $b"; exit 1; }
  cp -L $LFS$p usr/bin/
  for l in $(chroot $LFS /usr/bin/ldd $p | grep -o '/usr/lib[^ ]*\|/lib[^ ]*' ); do
    cp -nL $LFS$l usr/lib/ 2>/dev/null || cp -nL $LFS/usr$l usr/lib/
  done
done
install -m755 $S/initramfs-init init
mknod -m 600 dev/console c 5 1; mknod -m 666 dev/null c 1 3
find . -print0 | cpio --null -o -H newc --quiet | zstd -19 -q > $W/iso/boot/initrd.img

echo ">>> kernel, GRUB (BIOS) y buzzboot (UEFI)"
cp $LFS/boot/vmlinuz-$KVER $W/iso/boot/vmlinuz
# tema de GRUB igual que buzzboot
mkdir -p $W/iso/boot/grub/themes; cp -r /root/lfs-pi5/buzzboot/grub-theme $W/iso/boot/grub/themes/buzzos
LIVE="quiet splash loglevel=3"
cat > $W/iso/boot/grub/grub.cfg <<EOT
set default=0
set timeout=8
insmod all_video
insmod png
# el framebuffer de GRUB pasa al kernel: simpledrm da pantalla aunque no haya driver para la GPU
set gfxmode=auto
set gfxpayload=keep
insmod gfxterm
terminal_output gfxterm
search --no-floppy --label --set=root BUZZOS_LIVE
loadfont /boot/grub/themes/buzzos/inter-14.pf2
loadfont /boot/grub/themes/buzzos/inter-20.pf2
loadfont /boot/grub/themes/buzzos/inter-32.pf2
set theme=/boot/grub/themes/buzzos/theme.txt
export theme

menuentry "BuzzOS $VER Live" --class buzzos {
  linux /boot/vmlinuz $LIVE
  initrd /boot/initrd.img
}
menuentry "BuzzOS $VER Live (cargar en RAM)" --class buzzos {
  linux /boot/vmlinuz $LIVE copytoram
  initrd /boot/initrd.img
}
menuentry "BuzzOS $VER Live (mostrar mensajes y consola serie)" --class recovery {
  linux /boot/vmlinuz console=tty0 console=ttyS0,115200
  initrd /boot/initrd.img
}
menuentry "BuzzOS $VER Live (shell de depuración del initramfs)" --class recovery {
  linux /boot/vmlinuz buzzos.debug
  initrd /boot/initrd.img
}
menuentry "Apagar el equipo" --class power {
  halt
}
EOT

# UEFI: imagen FAT con buzzboot (gestor de arranque propio), el kernel y el initrd
BB=$LFS/usr/lib/buzzboot/buzzboot.efi
[ -f $BB ] || BB=/root/lfs-pi5/buzzboot/target/x86_64-unknown-uefi/release/buzzboot.efi
EFIIMG=$W/efiboot.img
kb=$(( ( $(stat -c%s $W/iso/boot/vmlinuz) + $(stat -c%s $W/iso/boot/initrd.img) + $(stat -c%s $BB) ) / 1024 + 6144 ))
rm -f $EFIIMG; mkfs.fat -C -n BUZZOS_EFI $EFIIMG $kb >/dev/null
mmd -i $EFIIMG ::/EFI ::/EFI/BOOT ::/EFI/BuzzOS
mcopy -i $EFIIMG $BB ::/EFI/BOOT/BOOTX64.EFI
mcopy -i $EFIIMG $W/iso/boot/vmlinuz $W/iso/boot/initrd.img ::/EFI/BuzzOS/
cat > $W/buzzboot.conf <<EOT
# buzzboot.conf de la ISO live
timeout 8
default 0
title BuzzOS $VER Live
linux \\EFI\\BuzzOS\\vmlinuz
initrd \\EFI\\BuzzOS\\initrd.img
options $LIVE
title BuzzOS $VER Live (cargar en RAM)
linux \\EFI\\BuzzOS\\vmlinuz
initrd \\EFI\\BuzzOS\\initrd.img
options $LIVE copytoram
title BuzzOS $VER Live (mostrar mensajes y consola serie)
linux \\EFI\\BuzzOS\\vmlinuz
initrd \\EFI\\BuzzOS\\initrd.img
options console=tty0 console=ttyS0,115200
title GRUB (modo avanzado)
efi \\EFI\\BuzzOS\\grubx64.efi
EOT
mcopy -i $EFIIMG $W/buzzboot.conf ::/EFI/BuzzOS/buzzboot.conf

ISO=$OUT/BuzzOS-$VER-x86_64.iso
BUZZ_EFIBOOT=$EFIIMG BUZZ_GRUBX64=$W/grubx64.efi grub-mkrescue --xorriso=$S/xorriso-buzzboot -o $ISO $W/iso -- -volid BUZZOS_LIVE 2>&1 | grep -v '^xorriso : UPDATE' || true
sha256sum $ISO > $ISO.sha256
ls -lh $ISO; cat $ISO.sha256
