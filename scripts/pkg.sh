#!/bin/bash
# pkg.sh <tarball-prefix> <script-del-libro> : descomprime, entra, ejecuta los comandos del libro, limpia
# Si existe logs/<script>.done se omite (permite reanudar).
set -e
tarpfx=$1; script=$2
SRC=${SRC:-$LFS/sources}; LOGS=${LOGS:-$LFS/logs}
stamp=$LOGS/$(echo $script | tr / _).done
[ -f "$stamp" ] && { echo "skip $script"; exit 0; }
tarball=$(ls $SRC/$tarpfx*.tar.* | head -1)
cd $SRC
dir=$(tar -tf $tarball | head -1 | cut -d/ -f1)
rm -rf "$SRC/$dir"; tar -xf $tarball; cd "$SRC/$dir"
echo ">>> $script ($tarball) $(date +%T)"
bash -e -x $SCRIPTS/$script > $LOGS/$(echo $script | tr / _).log 2>&1 \
  || { echo "!!! FALLÓ $script — ver $LOGS/$(echo $script | tr / _).log"; exit 1; }
cd $SRC; rm -rf "$SRC/$dir"; touch "$stamp"
