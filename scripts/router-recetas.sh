#!/bin/bash
# Compila paquetes del router SIN instalarlos en el sistema de la tele (que sirve de taller). uso: router-recetas.sh receta…
LFS=/mnt/lfs-pi5; S=/root/lfs-pi5/scripts; REPO=/var/lib/bpm/repo/core; cd /root/lfs-pi5
cp /etc/resolv.conf $LFS/etc/resolv.conf.orig-r; cp $LFS/etc/resolv.conf $LFS/etc/resolv.conf.antes-r 2>/dev/null
$S/chroot-mount.sh; trap 'mv -f $LFS/etc/resolv.conf.antes-r $LFS/etc/resolv.conf; rm -f $LFS/etc/resolv.conf.orig-r; $S/chroot-umount.sh' EXIT
cp $LFS/etc/resolv.conf.orig-r $LFS/etc/resolv.conf
for r in "$@"; do rm -rf $LFS/usr/share/bpm/recipes/$r; cp -r buzzos/recipes/$r $LFS/usr/share/bpm/recipes/
  $S/chroot-run.sh "cd /tmp && bpm build /usr/share/bpm/recipes/$r -o $REPO" > logs/router-$r.log 2>&1 && echo "$r ok" || { echo "$r FALLA"; tail -25 logs/router-$r.log; }; done
