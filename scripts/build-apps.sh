#!/bin/bash
# Compila recetas sueltas para el repositorio sin rehacer la imagen, y las quita después del sistema base (quedan solo en el repo)
# uso: build-apps.sh [receta…]   (por defecto, recipes/apps-order.txt)
set -e
LFS=/mnt/lfs-pi5; S=/root/lfs-pi5/scripts; WS=/root/lfs-pi5/buzzos
R=("$@"); [ $# = 0 ] && R=($(cat $WS/recipes/apps-order.txt))
rm -rf $LFS/usr/share/bpm/recipes; cp -r $WS/recipes $LFS/usr/share/bpm/
cp /etc/resolv.conf $LFS/etc/resolv.conf.build; $S/chroot-mount.sh
trap '$S/chroot-umount.sh; rm -f $LFS/etc/resolv.conf.build' EXIT
rc=0; $S/build-recipes.sh "${R[@]}" || rc=$?
inst=$(chroot $LFS /usr/bin/bpm list | sed 's/\x1b\[[0-9;]*m//g' | awk '{print $1}')
rm_list=$(for p in "${R[@]}"; do echo "$inst" | grep -qx "$p" && echo $p; done | tac || true)
[ $rc != 0 ] || [ -z "$rm_list" ] || chroot $LFS /usr/bin/bpm remove $rm_list >/dev/null
rm -f $LFS/etc/bird/bird.conf.bpksave; rmdir $LFS/etc/bird 2>/dev/null || true
exit $rc
