#!/bin/bash
# limpiar-repo.sh — en el servidor de paquetes: libera sitio borrando los .bpk antiguos que ya no están en el índice.
#
#   sudo ./limpiar-repo.sh            muestra qué borraría y cuánto ocupa (no borra nada)
#   sudo ./limpiar-repo.sh --borrar   lo borra
#
# Se conserva todo lo que está en index.toml y todo lo subido después de él (lo que espera al próximo índice firmado).
# Deshacer una actualización en los equipos («bpm rollback») no descarga nada del servidor: usa sus propias copias.
set -euo pipefail
DIR=${REPO_DIR:-/srv/bpm/core}; BORRAR=0; [ "${1:-}" = --borrar ] && BORRAR=1
cd "$DIR" && [ -s index.toml ] || { echo "no encuentro $DIR/index.toml" >&2; exit 1; }
df -h . | tail -1 | awk '{print ":: disco: " $4 " libres de " $2 " (" $5 " usado)"}'
n=0; b=0
for f in *.bpk .subida-*; do
  [ -f "$f" ] || continue
  case $f in .subida-*) [ -n "$(find "$f" -mmin +60)" ] || continue ;;
    *) grep -qF "\"$f\"" index.toml && continue; [ "$f" -nt index.toml ] && continue ;; esac
  s=$(stat -c %s "$f"); n=$((n+1)); b=$((b+s))
  if [ $BORRAR = 1 ]; then rm -f -- "$f"; else echo "   $f"; fi
done
G=$(awk "BEGIN {printf \"%.1f\", $b/1e9}")
if [ $BORRAR = 1 ]; then echo ":: borrados $n archivos ($G GB)"; df -h . | tail -1 | awk '{print ":: ahora: " $4 " libres"}'
else echo ":: se borrarían $n archivos ($G GB). Para hacerlo: sudo $0 --borrar"; fi
