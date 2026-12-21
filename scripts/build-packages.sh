#!/bin/bash
# Paquetes para publicar, sin ISO: compila el escritorio y ensaya «bpm upgrade» en una VM con la versión publicada.
cd /root/lfs-pi5
back() { ln -sfn dash /bin/sh; [ ! -e /etc/bash.bashrc.buzzos-aside ] || mv /etc/bash.bashrc.buzzos-aside /etc/bash.bashrc; }
trap back EXIT; trap 'exit 1' INT TERM
ln -sfn bash /bin/sh; mv /etc/bash.bashrc /etc/bash.bashrc.buzzos-aside
scripts/stage5-desktop.sh > logs/stage5.out 2>&1; rc=$?; back
[ $rc = 0 ] || { tail -15 logs/stage5.out; echo "STAGE5_FAIL rc=$rc"; exit 1; }
grep -m1 STAGE5_OK logs/stage5.out; tail -3 logs/stage5.out
w=/root/lfs-pi5/iso/test-par/release; mkdir -p $w; rm -f $w/disk.qcow2 $w/*.png
qemu-img create -q -f qcow2 -F qcow2 -b /root/lfs-pi5/iso/test/disk.qcow2 $w/disk.qcow2
BUZZ_MEM=3072 BUZZ_W=$w timeout 1200 python3 scripts/test-qemu.py release > logs/test-release.out 2>&1; tail -1 logs/test-release.out
