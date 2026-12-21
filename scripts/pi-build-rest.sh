#!/bin/bash
# BuzzOS para Raspberry Pi 5, tras el toolchain cruzado (stage1): 7.2 → compilador rápido (/opt/xc) → chroot ARM64 emulado
# con qemu-user (cap. 7 y 8) → configuración (9-11). El sistema ARM corre emulado, pero gcc/binutils son x86 nativos.
set -e
LFS=/mnt/lfs-pi5; S=/root/lfs-pi5/scripts
grep -q STAGE1_OK /root/lfs-pi5/logs/stage1.out || { echo "el toolchain (stage1) no terminó"; exit 1; }
cp $S/*.sh $LFS/buildsys/; cp /root/lfs-pi5/book/pages.txt $LFS/buildsys/
rm -rf $LFS/buildsys/cmds; cp -r /root/lfs-pi5/book/cmds $LFS/buildsys/
if [ ! -f $LFS/logs/ch7-owner.done ]; then   # 7.2
  chown --from lfspi -R root:root $LFS/{usr,var,etc,tools}
  chown -R root:root $LFS/{sources,buildsys,logs}
  touch $LFS/logs/ch7-owner.done
fi
echo "=== compilador rápido (x86 → aarch64) $(date +%T)"; $S/pi-xc.sh > /root/lfs-pi5/logs/pi-xc.log 2>&1; tail -4 /root/lfs-pi5/logs/pi-xc.log
grep -q '^42$' /root/lfs-pi5/logs/pi-xc.log || { echo "!!! el compilador rápido no funciona"; exit 1; }
$S/chroot-mount.sh
trap '$S/chroot-umount.sh' EXIT
$S/pi-xc-host.sh > /root/lfs-pi5/logs/pi-xc-host.log 2>&1 && tail -1 /root/lfs-pi5/logs/pi-xc-host.log || { echo "!!! hostbin"; exit 1; }
echo "=== STAGE 2 (cap. 7-8) $(date +%T)"; $S/chroot-run.sh /buildsys/stage2-chroot.sh
echo "=== STAGE 3 (cap. 9-11) $(date +%T)"; $S/chroot-run.sh /buildsys/stage3-config.sh
echo "PI_BASE_OK $(date +%T)"
