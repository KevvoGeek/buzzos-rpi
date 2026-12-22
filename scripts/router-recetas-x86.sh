#!/bin/bash
# Compila paquetes del router para PC (x86_64) en el chroot de BuzzOS para PC, sin instalarlos ni dejar sus recetas en él.
# uso: router-recetas-x86.sh receta…    → router/repo-x86/
LFS=/mnt/lfs; S=/root/lfs/scripts; D=/root/lfs-pi5; O=$D/router/repo-x86; mkdir -p $O
MNT=0; mountpoint -q $LFS/proc || { MNT=1; $S/chroot-mount.sh; }
cp $LFS/etc/resolv.conf $LFS/etc/resolv.conf.antes-r 2>/dev/null; cp /etc/resolv.conf $LFS/etc/resolv.conf
trap 'mv -f $LFS/etc/resolv.conf.antes-r $LFS/etc/resolv.conf 2>/dev/null; rm -rf $LFS/tmp/recetas-router $LFS/tmp/repo-router; [ $MNT = 0 ] || $S/chroot-umount.sh' EXIT
rm -rf $LFS/tmp/recetas-router $LFS/tmp/repo-router; mkdir -p $LFS/tmp/recetas-router $LFS/tmp/repo-router $LFS/var/cache/bpm/sources
for r in "$@"; do cp -r $D/buzzos/recipes/$r $LFS/tmp/recetas-router/
  for f in /mnt/lfs-pi5/var/cache/bpm/sources/*; do case "$(grep -o "[^/\"]*$(basename $f)" $D/buzzos/recipes/$r/BUILD.toml | head -1)" in "") ;; *) [ -e $LFS/var/cache/bpm/sources/$(basename $f) ] || cp $f $LFS/var/cache/bpm/sources/;; esac; done
  $S/chroot-run.sh "export MAKEFLAGS=-j8; cd /tmp && bpm build /tmp/recetas-router/$r -o /tmp/repo-router" > $D/logs/router-x86-$r.log 2>&1 && echo "$r ok" || { echo "$r FALLA"; tail -25 $D/logs/router-x86-$r.log; }
done
cp $LFS/tmp/repo-router/*.bpk $O/ 2>/dev/null; ls $O
