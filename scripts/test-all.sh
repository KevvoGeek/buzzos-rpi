#!/bin/bash
# Pruebas en paralelo sobre el disco ya instalado (test-qemu.py install): cada una en su copia ligera (qcow2 superpuesto)
# uso: test-all.sh [prueba…]   BUZZ_JOBS=3 a la vez
export BUZZ_KNEW=${BUZZ_KNEW:-/root/lfs/iso/test-kernel/linux-7.3.8-1-x86_64.bpk}   # kernel con otro uname -r, para ensayar la actualización
cd /root/lfs-pi5; B=${BUZZ_BASE:-/root/lfs/iso/test/disk.qcow2}; P=/root/lfs-pi5/iso/test-par; export BUZZ_MEM=3072
T=("$@"); [ $# = 0 ] && T=(tv asistentetv)
one() {
  local B=$B N=${1//[:,]/-}; N=${N:0:60}; w=$P/$N; rm -rf "$w"; mkdir -p "$w"
  # undo:bios|uefi → arranque con ese firmware · seguridad, cortafuegos: parten de un equipo con la versión anterior y lo actualiza de verdad
  case $1 in undo:*) export BUZZ_FWS=${1#undo:} ;; seguridad|cortafuegos) B=${BUZZ_PREV:-$B} ;; esac
  qemu-img create -q -f qcow2 -F qcow2 -b $B "$w/disk.qcow2"
  # extras:a,b,c → instalar y abrir esos programas
  case $1 in extras:*|consola:*) export BUZZ_EXTRAS=${1#*:} ;; esac
  BUZZ_W=$w timeout 900 python3 scripts/test-qemu.py ${1%%:*} > logs/test-$N.out 2>&1
  echo "$1: rc=$? $(tail -1 logs/test-$N.out)"; rm -f "$w/disk.qcow2" "$w/b/disk.qcow2"
}
export -f one; export B P
printf '%s\n' "${T[@]}" | xargs -P "${BUZZ_JOBS:-3}" -I{} bash -c 'one {}'
