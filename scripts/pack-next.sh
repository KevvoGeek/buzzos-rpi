#!/bin/bash
# Desarrollo: empaqueta lo propio (herramientas y apps) en repo/next, igual que stage5, sin tocar la imagen ni el repositorio que se publica
set -e; LFS=/mnt/lfs-pi5; REPO=/var/lib/bpm/repo/next; WS=/root/lfs-pi5/buzzos; G=/root/lfs-pi5/buzzos-gui; BB=/root/lfs-pi5/buzzboot; SH=/root/lfs-pi5/buzzos-shell; REL=$(date +%y%m%d%H%M); R=$LFS$REPO
BPM=$WS/target/x86_64-unknown-linux-musl/release/bpm
(cd $WS && cargo build --release 2>&1 | grep -E '^(error|warning)' -A9 || true) & (cd $G && CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 cargo build --release --target x86_64-unknown-linux-gnu --no-default-features --target-dir target-dev 2>&1 | grep -E '^error' -A9 || true) & wait
rm -f $R/{bpm,bsh,bedit,bsvc,sysfetch,binstall,badmin,bpower,btime,bfw,bpm-server,buzz-apps,buzz-desktop,buzzboot}-0*.bpk
eval "$(sed -n '/^declare -A DESC/,/^done/p' /root/lfs-pi5/scripts/stage5-desktop.sh)"
REL_G=$G/target-dev/x86_64-unknown-linux-gnu/release
S5=/root/lfs-pi5/scripts/stage5-desktop.sh
d=$(mktemp -d); eval "$(sed -n '/^for b in buzz-files/,/rm -rf \$d$/p' $S5)"
eval "$(sed -n '/^echo ">>> buzz-desktop"/,/rm -rf \$d$/p' $S5)"
d=$(mktemp -d); eval "$(sed -n '/^install -Dm644 \$BB\/target/,/rm -rf \$d$/p' $S5)"
rm -f $R/buzz-shell-0*.bpk; (cd $SH && cargo build --release 2>&1 | grep -E '^error' -A9 || true); d=$(mktemp -d); eval "$(sed -n '/^install -Dm755 \$SH\/target\/release\/buzz-shell/,/rm -rf \$d$/p' $S5)"
ls $R | wc -l
