#!/bin/bash
# Firmware de Pascal (Tesla P4…): se saca en este equipo del archivo oficial de NVIDIA; no se distribuye extraído
F=/usr/lib/firmware/nvidia-rs/580.178.04; O=/usr/share/nvidia-cuda/nv-kernel.o_binary
[ -f $F/gp10x.fw ] && exit 0
[ -f $O ] || { echo "nvdriver: falta el paquete nvidia-cuda"; exit 1; }
d=$(mktemp -d); trap 'rm -rf $d' EXIT; mkdir -p $d/tools $F; cp /usr/lib/nvdriver/extract_gv100_firmware.py $d/tools/
(cd $d && python3 tools/extract_gv100_firmware.py --rm-object $O --family gp10x) >$d/log 2>&1 || { echo "nvdriver: no se pudo preparar el firmware:"; tail -3 $d/log; exit 1; }
find $d -name gp10x.fw -exec install -m644 {} $F/gp10x.fw \; ; [ -f $F/gp10x.fw ]
