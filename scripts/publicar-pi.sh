#!/bin/bash
# publicar-pi.sh [URL] — publica el repositorio de la Raspberry Pi 5 («rpi5») en el bpm-server.
# Firma AQUÍ (la clave no sale de este equipo); sube solo lo que falte. El token se lee de ~/.config/bpm/token.
# SIN="paquete …" deja paquetes fuera. PRUEBA=1 prepara la lista y no sube nada.
set -euo pipefail
URL=${1:-https://bpk.buzzster.xyz}; REPO=rpi5
SRC=/mnt/lfs-pi5/var/lib/bpm/repo/core; SIN=${SIN-tv-twitch}
D=$(mktemp -d); trap 'rm -rf "$D"' EXIT
# lo que solo sirve para compilar no hace falta en una tele
for f in "$SRC"/*.bpk; do
  n=$(basename "$f"); p=${n%-*-*-aarch64.bpk}
  case " $SIN bpm-server cmake python-glad2 python-mako python-pyyaml xorgproto xcb-proto xtrans wayland-protocols " in *" $p "*) continue ;; esac
  ln -s "$f" "$D/$n"
done
echo ":: $(ls "$D" | sed 's/-[^-]*-[^-]*-aarch64.bpk//' | sort -u | wc -l) paquetes para $URL/$REPO (fuera: ${SIN:-nada})"
[ -z "${PRUEBA:-}" ] || { ls "$D"; exit 0; }
INDICE=$(curl -fsS "$URL/") || { echo "no se puede hablar con $URL"; exit 1; }
grep -q "$REPO" <<<"$INDICE" || { echo "el servidor no tiene todavía el repositorio «$REPO»: créalo primero (mira deploy/README.md)"; exit 1; }
BPM_REPO_DIR="$D" /root/lfs/deploy/publish.sh "$URL" "$REPO"
