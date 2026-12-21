#!/bin/bash
# ISO completa + instalación + todas las pruebas en paralelo + instalación mínima
cd /root/lfs-pi5
ln -sfn bash /bin/sh; mv /etc/bash.bashrc /etc/bash.bashrc.buzzos-aside
scripts/build-final.sh > logs/build-final.out 2>&1; rc=$?; echo "EXIT=$rc" >> logs/build-final.out
ln -sfn dash /bin/sh; mv /etc/bash.bashrc.buzzos-aside /etc/bash.bashrc
[ $rc = 0 ] || { echo RELEASE_FAIL build; exit 1; }
mkdir -p iso/test-min
(BUZZ_PROFILE=minimal BUZZ_W=/root/lfs-pi5/iso/test-min timeout 500 python3 scripts/test-qemu.py install > logs/test-min-install.out 2>&1
 BUZZ_PROFILE=minimal BUZZ_W=/root/lfs-pi5/iso/test-min timeout 400 python3 scripts/test-qemu.py boot-bios > logs/test-min-boot.out 2>&1
 echo "minimal: $(tail -1 logs/test-min-install.out) $(tail -1 logs/test-min-boot.out)") &
timeout 500 python3 scripts/test-qemu.py install 2>&1 | tail -1
BUZZ_JOBS=3 scripts/test-all.sh; wait; echo RELEASE_DONE
