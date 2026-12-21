#!/bin/bash
# Solo buzz-shell: compila y empaqueta igual que stage5-desktop.sh (mismo trozo), para arreglos de última hora sin rehacer lo demás
set -e
LFS=/mnt/lfs-pi5; REPO=/var/lib/bpm/repo/core; SH=/root/lfs-pi5/buzzos-shell; KEY=/root/lfs-pi5/keys/buzzos.key
BPM=/root/lfs-pi5/buzzos/target/x86_64-unknown-linux-musl/release/bpm; REL=$(date +%y%m%d%H%M)
eval "$(sed -n '/^echo ">>> buzz-shell"/,/^echo ">>> buzz-desktop"/p' /root/lfs-pi5/scripts/stage5-desktop.sh | sed '$d')"
$BPM repo-index $LFS$REPO --name core --sign $KEY | tail -1
ls -la $LFS$REPO/buzz-shell-*-$REL-*.bpk
