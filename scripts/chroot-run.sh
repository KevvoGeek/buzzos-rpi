#!/bin/bash
# 7.4: ejecuta un comando dentro del chroot con el entorno del libro
# BuzzOS Pi: delante en el PATH, el compilador rápido (/opt/xc/wrap) y las herramientas nativas del PC (/opt/xc/hostbin)
P=/usr/bin:/usr/sbin; CS=
[ -d /mnt/lfs-pi5/opt/xc/hostbin ] && { P=/opt/xc/hostbin:$P; CS=CONFIG_SHELL=/opt/xc/hostbin/bash; }
[ -d /mnt/lfs-pi5/opt/xc/wrap ] && P=/opt/xc/wrap:$P
chroot /mnt/lfs-pi5 /usr/bin/env -i HOME=/root TERM="${TERM:-xterm}" PATH=$P $CS \
  MAKEFLAGS="-j$(nproc)" TESTSUITEFLAGS="-j$(nproc)" /bin/bash -c "$*"
