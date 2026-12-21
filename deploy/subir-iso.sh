#!/bin/bash
# subir-iso.sh — sube la ISO, su suma SHA-256 y su ficha (release.json) a la web y borra las ISO anteriores.
#
#   deploy/subir-iso.sh usuario@servidor [iso/BuzzOS-X.Y-x86_64.iso]
#   SOLO_FICHA=1 deploy/subir-iso.sh usuario@servidor   solo .sha256 y release.json (la ISO se descarga de Google Drive)
#
# Sin ISO, usa la más nueva de iso/. Se copia primero a tu carpeta del servidor, se comprueba allí y solo
# entonces se pone en /srv/buzzos-web/descargas (con sudo, que te pedirá la contraseña). Si algo falla, la
# ISO anterior sigue publicada. La web lee release.json al abrirse: no hace falta volver a publicarla.
set -euo pipefail
die() { printf '\033[1;31merror:\033[0m %s\n' "$*" >&2; exit 1; }
L=$(cd "$(dirname "$0")/.." && pwd); H=${1:-}; [[ "$H" =~ ^[A-Za-z0-9._@-]+$ ]] || die "uso: $0 usuario@servidor [ISO]"
ISO=${2:-$(ls -t "$L"/iso/BuzzOS-*-x86_64.iso 2>/dev/null | head -1)}; [ -f "$ISO" ] || die "no encuentro la ISO"
N=$(basename "$ISO"); [[ "$N" =~ ^BuzzOS-[0-9.]+-x86_64\.iso$ ]] || die "nombre de ISO inesperado: $N"
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
echo ":: comprobando $N"
SUM=$(sha256sum "$ISO" | cut -d' ' -f1); echo "$SUM  $N" > "$T/$N.sha256"
[ ! -f "$ISO.sha256" ] || [ "$(cut -d' ' -f1 "$ISO.sha256")" = "$SUM" ] || die "$N no coincide con $N.sha256"
RELEASE_OUT=$T/release.json python3 -I "$L/web/scripts/version.py" "$ISO" /mnt/lfs/var/lib/bpm/repo/core/index.toml > /dev/null
echo ":: subiendo a $H (la ISO tarda un rato)"
ssh "$H" 'mkdir -p ~/.buzzos-subida'
if [ -n "${SOLO_FICHA:-}" ]; then rsync -t "$T/$N.sha256" "$T/release.json" "$H:.buzzos-subida/"; else rsync -t --partial --progress "$ISO" "$T/$N.sha256" "$T/release.json" "$H:.buzzos-subida/"; fi
echo ":: publicando"
ssh -t "$H" "set -e; DESCARGAS=$(printf %q "${DESCARGAS:-}"); cd ~/.buzzos-subida; [ -n \"${SOLO_FICHA:-}\" ] || sha256sum -c --quiet $N.sha256; D=\${DESCARGAS:-/srv/buzzos-web/descargas}
  sudo install -d \$D; if [ -e $N ]; then sudo install -m 644 $N \$D/; fi; sudo install -m 644 $N.sha256 \$D/; sudo install -m 644 release.json \$D/release.json.nuevo; sudo mv -f \$D/release.json.nuevo \$D/release.json
  for f in \$D/BuzzOS-*-x86_64.iso \$D/BuzzOS-*-x86_64.iso.sha256; do [ -e \"\$f\" ] || continue; case \"\${f##*/}\" in $N|$N.sha256) ;; *) echo \"   borro \${f##*/}\"; sudo rm -f -- \"\$f\";; esac; done
  rm -f $N $N.sha256 release.json; rmdir ~/.buzzos-subida; ls -l \$D"
echo ":: listo: $N ($SUM)"
