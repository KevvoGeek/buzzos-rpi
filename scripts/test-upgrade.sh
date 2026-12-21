#!/bin/bash
# ¿Se puede actualizar un sistema con el índice anterior al repositorio actual? Sin VM: raíz temporal, sin scripts de paquete.
# uso: test-upgrade.sh indice-anterior.toml bpm-a-probar
set -e
IDX=$1; BPM=$2; L=/mnt/lfs-pi5; R=$L/var/lib/bpm/repo/core; T=$(mktemp -d -p "${TMPDIR:-/var/tmp}"); trap 'rm -rf "$T"' EXIT
mkdir -p $T/{etc/bpm/keys,var/lib/bpm/repo,var/lib/bpm/local,tmp}; cp $L/etc/bpm/keys/*.pub $T/etc/bpm/keys/
cp -r $L/var/lib/bpm/local/buzzos-base $T/var/lib/bpm/local/; ln -s $R $T/var/lib/bpm/repo/core
printf '[[repo]]\nname="core"\nurl="file:///var/lib/bpm/repo/core"\n' > $T/etc/bpm.conf
# los paquetes del índice anterior que lleva un escritorio instalado (sin los que son solo del repositorio ni los enormes)
NO="mpv libplacebo python-glad2 ffmpeg libass libvpx dav1d x264 lame opus libvorbis libogg nasm jq oniguruma tree tmux libevent rsync harfbuzz fribidi bpm-server binstall buzz-installer linux-firmware-wifi"
F=(); while read -r n f; do grep -qw -- "$n" <<<"$NO" || F+=("$R/$f"); done < <(awk -F'"' '/^name = /{n=$2} /^file = /{print n, $2}' $IDX)
N=/root/lfs-pi5/buzzos/target/x86_64-unknown-linux-musl/release/bpm
$N --root $T install -y --no-deps --no-scripts "${F[@]}" >/dev/null; echo "antes: $($N --root $T list | wc -l) paquetes"
$BPM --root $T update >/dev/null; $BPM --root $T upgrade -y 2>&1 | grep -v 'descargando\|terminó con\|chroot' | tail -${LINES_OUT:-6}
$BPM --root $T upgrade -y 2>&1 | grep -q 'al día' && echo "UPGRADE_OK ($BPM)" || { echo "UPGRADE_FAIL ($BPM)"; exit 1; }
