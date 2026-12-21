#!/bin/bash
# Escribe el /etc/bpm.conf de la imagen de la Pi: solo el repositorio en línea de la Raspberry Pi 5 («rpi5»).
# BUZZ_REPO_URL=https://…/rpi5 usa otro servidor; BUZZ_REPO_URL= (vacío) usa el repositorio local de la imagen (sin internet)
LFS=${LFS:-/mnt/lfs-pi5}
URL="${BUZZ_REPO_URL-https://bpk.buzzster.xyz/rpi5}"
N=rpi5; [ -n "$URL" ] || N=core
cat > $LFS/etc/bpm.conf <<EOT
# /etc/bpm.conf — repositorios de bpm
# Los índices de repositorios http(s) tienen que estar firmados por una clave de /etc/bpm/keys/ (buzzos.pub es la oficial).
# Si un paquete está en varios repositorios se instala la versión más alta. Tras cambiar algo: sudo bpm update
[[repo]]
name = "$N"
url = "${URL:-file:///var/lib/bpm/repo/core}"
EOT
