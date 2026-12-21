#!/bin/bash
# Raspberry Pi 5 de principio a fin tras stage1: base ARM64 → escritorio → imagen .img
cd /root/lfs-pi5; L=logs
grep -q PI_BASE_OK $L/pi-build-rest.out 2>/dev/null || { scripts/pi-build-rest.sh > $L/pi-build-rest.out 2>&1; grep -q PI_BASE_OK $L/pi-build-rest.out || { tail -20 $L/pi-build-rest.out; exit 1; }; }
grep -q PI_STAGE5_OK $L/pi-stage5.out 2>/dev/null || { scripts/pi-stage5.sh > $L/pi-stage5.out 2>&1; grep -q PI_STAGE5_OK $L/pi-stage5.out || { tail -30 $L/pi-stage5.out; exit 1; }; }
scripts/mk-pi-img.sh > $L/mk-pi-img.out 2>&1; tail -12 $L/mk-pi-img.out
