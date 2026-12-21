#!/bin/bash
# Demo del escritorio web del router: datos inventados, no toca la red de este equipo.
#   router-demo.sh        solo desde este PC: http://127.0.0.1:8099
#   router-demo.sh red    también desde otros equipos que lleguen a este PC
D=${XDG_CACHE_HOME:-$HOME/.cache}/brouter-demo; mkdir -p "$D"; L=127.0.0.1
if [ "$1" = red ]; then L=0.0.0.0; for i in $(ip -4 -o addr show scope global | awk '{sub("/.*","",$4); print $4}'); do echo "Ábrela en http://$i:8099"; done; else echo "Ábrela en http://127.0.0.1:8099"; fi
echo "Para cerrarla: Ctrl+C"
echo "Preparando la última versión…"; . ~/.cargo/env; (cd /root/lfs-pi5/buzzos && cargo build -q --release -p brouter) || echo "No compila ahora mismo: se abre la anterior"
exec /root/lfs-pi5/buzzos/target/x86_64-unknown-linux-musl/release/brouter daemon --demo --escuchar $L:8099 --dir "$D"
