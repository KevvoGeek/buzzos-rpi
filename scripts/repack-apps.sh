#!/bin/bash
# Solo buzz-apps: compila y empaqueta igual que stage5-desktop.sh. Uso: repack-apps.sh [directorio de salida dentro de /mnt/lfs-pi5]
set -e
LFS=/mnt/lfs-pi5; REPO=${1:-/var/lib/bpm/repo/next}; G=/root/lfs-pi5/buzzos-gui; REL=$(date +%y%m%d%H%M)
BPM=/root/lfs-pi5/buzzos/target/x86_64-unknown-linux-musl/release/bpm
eval "$(sed -n '/^(cd \$G && cargo build --release/,/^# el instalador gráfico/p' /root/lfs-pi5/scripts/stage5-desktop.sh | sed '$d')"
ls $LFS$REPO/buzz-apps-*-$REL-*.bpk
