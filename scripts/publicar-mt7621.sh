#!/bin/bash
# publicar-mt7621.sh [URL] — publica el repositorio del Redmi AC2100 («mt7621», mipsel) en el bpm-server.
# Firma AQUÍ (la clave no sale de este equipo); sube solo lo que falte. El token se lee de ~/.config/bpm/token.
# Va solo la última versión de cada paquete. SIN="paquete …" deja paquetes fuera. PRUEBA=1 prepara la lista y no sube nada.
set -euo pipefail
URL=${1:-https://bpk.buzzster.xyz}; REPO=mt7621
SRC=/root/lfs-pi5/router/repo-mipsel; SIN=${SIN-expat}   # expat solo hacía falta para compilar unbound
D=$(mktemp -d); trap 'rm -rf "$D"' EXIT
for p in $(ls "$SRC" | grep -- '-mipsel\.bpk$' | sed 's/-[^-]*-[^-]*-mipsel\.bpk$//' | sort -u); do
  case " $SIN " in *" $p "*) continue ;; esac
  f=$(ls -t "$SRC/$p"-[0-9]*-mipsel.bpk | head -1); ln -s "$f" "$D/$(basename "$f")"
done
echo ":: $(ls "$D" | wc -l) paquetes para $URL/$REPO (fuera: ${SIN:-nada})"
[ -z "${PRUEBA:-}" ] || { ls "$D"; exit 0; }
INDICE=$(curl -fsS "$URL/") || { echo "no se puede hablar con $URL"; exit 1; }
grep -q "$REPO" <<<"$INDICE" || { echo "el servidor no tiene todavía el repositorio «$REPO»: crea /srv/bpm/$REPO y reinicia bpm-server"; exit 1; }
BPM_REPO_DIR="$D" /root/lfs/deploy/publish.sh "$URL" "$REPO"
