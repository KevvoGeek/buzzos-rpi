#!/bin/bash
# ISO con los mismos paquetes que hay en repo/core, sin recompilar nada: actualiza la imagen desde el repositorio local y la empaqueta
set -e; cd /root/lfs-pi5; L=/mnt/lfs-pi5; S=$PWD/scripts
trap '$S/chroot-umount.sh; $S/image-bpm-conf.sh' EXIT
BUZZ_REPO_URL= $S/image-bpm-conf.sh; $S/chroot-mount.sh
$S/chroot-run.sh 'set -e; bpm update; bpm upgrade -y; if bpm list | grep -q "^libva-utils "; then bpm remove libva-utils; fi; fc-cache -f; bpm check | tail -1; bpm check | grep -q presentes; bpm upgrade -y | tail -1'
rm -f $L/etc/ssh/ssh_host_*
$S/chroot-umount.sh; $S/image-bpm-conf.sh; trap - EXIT
# cada paquete de la imagen tiene que ser el del repositorio
chroot $L /usr/bin/bpm list | sed 's/\x1b\[[0-9;]*m//g' | awk '{print $1"-"$2}' | while read -r p; do [ "$p" = buzzos-base-0.1-1 ] || grep -q "\"$p-x86_64.bpk\"" $L/var/lib/bpm/repo/core/index.toml || { echo "!!! no está en el repositorio: $p"; exit 1; }; done
[ ! -f iso/BuzzOS-0.1-x86_64.iso ] || { n=iso/anterior/$(date -r iso/BuzzOS-0.1-x86_64.iso +%Y%m%d-%H%M); mkdir -p $n; mv iso/BuzzOS-0.1-x86_64.iso iso/BuzzOS-0.1-x86_64.iso.sha256 $n/; }
$S/build-iso.sh
! unsquashfs -l iso/work/iso/buzzos/root.sfs | grep -E 'ssh_host_|/build-nv|/var/lib/bpm/repo/|\.bpk$|buzzos\.key' || { echo "!!! hay archivos que no deben ir en la ISO"; exit 1; }
