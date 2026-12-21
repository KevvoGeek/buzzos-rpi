#!/bin/bash
# Pone el buzz-shell recién compilado en una tarjeta ya configurada, para probarlo sin volver a grabar.
# uso: pi-parche.sh /dev/sdX     Guarda los originales al lado, con .antes; no toca nada más.
set -eu
D=${1:?falta el dispositivo de la tarjeta}; S=/root/lfs-pi5/buzzos-shell/target/aarch64-unknown-linux-gnu/release/buzz-shell
[ "$(lsblk -dno TYPE "$D")" = disk ] || { echo "$D no es un disco"; exit 1; }
[ "$(lsblk -no LABEL "${D}2")" = buzzos ] && [ "$(lsblk -no LABEL "${D}1")" = BOOT ] || { echo "$D no es una tarjeta de BuzzOS"; exit 1; }
M=$(mktemp -d); mount "${D}2" "$M"; trap 'umount "$M"; rmdir "$M"' EXIT
[ -e "$M/etc/buzzos-pi" ] || { echo "no es BuzzOS para la Pi"; exit 1; }
for f in buzz-shell buzz-session; do [ -e "$M/usr/bin/$f.antes" ] || cp -p "$M/usr/bin/$f" "$M/usr/bin/$f.antes"; done
install -m755 "$S" "$M/usr/bin/buzz-shell"
# Vulkan y OpenGL permitidos, y en el registro, qué tarjeta prueba la app y por qué la descarta
install -m755 /root/lfs-pi5/buzzos-gui/desktop/buzz-session "$M/usr/bin/buzz-session"
sed -i 's/ARGS+=(-c buzz-tv)/ARGS+=(-c "env RUST_LOG=warn,gpui_renderer_wgpu=info buzz-tv")/' "$M/usr/bin/buzz-session"
grep -c 'gpui_renderer_wgpu=info' "$M/usr/bin/buzz-session"; bash -n "$M/usr/bin/buzz-session"
sync; echo PARCHE_OK
