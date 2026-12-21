#!/bin/bash
# Desarrollo: prueba binarios nuevos en la VM sin rehacer la ISO. uso: dev-test.sh PRUEBA local:/destino…
cd /root/lfs-pi5; t=$1; shift; w=/root/lfs-pi5/iso/test-par/dev-$t; rm -rf $w; mkdir -p $w
qemu-img create -q -f qcow2 -F qcow2 -b /root/lfs-pi5/iso/test/disk.qcow2 $w/disk.qcow2
export BUZZ_MEM=3072 BUZZ_W=$w; BUZZ_INJECT=$(IFS=,; echo "$*") timeout 200 python3 scripts/test-qemu.py inject | tail -3
timeout 400 python3 scripts/test-qemu.py $t > logs/dev-$t.out 2>&1; tail -1 logs/dev-$t.out
