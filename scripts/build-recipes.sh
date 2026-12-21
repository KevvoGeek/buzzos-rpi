#!/bin/bash
# Compila e instala en $LFS las recetas indicadas que falten (misma lógica que stage5-desktop.sh, que llama a este script)
# uso: build-recipes.sh receta…
set -e
LFS=/mnt/lfs-pi5; S=/root/lfs-pi5/scripts; REPO=/var/lib/bpm/repo/core; WS=/root/lfs-pi5/buzzos
for r in "$@"; do
  # se omite si ya está instalada la misma versión-release de la receta; si ya está compilada en el
  # repositorio (p. ej. un paquete que solo va en el repo y se desinstaló), se instala desde ahí
  want=$(awk -F'"' '/^version *=/{v=$2} /^release *=/{gsub(/[^0-9]/,"",$0); r=$0} END{print v"-"(r?r:1)}' $WS/recipes/$r/BUILD.toml)
  if chroot $LFS /usr/bin/bpm list | sed 's/\x1b\[[0-9;]*m//g' | grep -qx "$r $want"; then echo "skip $r"; continue; fi
  if [ -f $LFS$REPO/$r-$want-aarch64.bpk ]; then
    echo ">>> instalar $r $want (ya compilado)"; chroot $LFS /usr/bin/bpm install -y $REPO/$r-$want-aarch64.bpk >/dev/null; continue
  fi
  echo ">>> bpm build $r $(date +%T)"
  $S/chroot-run.sh "cp /etc/resolv.conf /etc/resolv.conf.orig; cp /etc/resolv.conf.build /etc/resolv.conf; \
     cd /tmp && bpm build /usr/share/bpm/recipes/$r -o $REPO --install; rc=\$?; \
     mv /etc/resolv.conf.orig /etc/resolv.conf; exit \$rc" > $LFS/logs/bpm/$r.log 2>&1 \
    || { echo "!!! FALLÓ $r (ver $LFS/logs/bpm/$r.log)"; tail -30 $LFS/logs/bpm/$r.log; exit 1; }
done
