#!/bin/bash
# Capítulos 5 y 6: se ejecuta como usuario lfs con el entorno del cap. 4.4
set -e
export SCRIPTS=/mnt/lfs-pi5/buildsys/cmds/ LOGS=/mnt/lfs-pi5/logs SRC=/mnt/lfs-pi5/sources
P=/mnt/lfs-pi5/buildsys/pkg.sh
$P binutils-2 chapter05/binutils-pass1.sh
$P gcc-1      chapter05/gcc-pass1.sh
$P linux-     chapter05/linux-headers.sh
$P glibc-     chapter05/glibc.sh
$P gcc-1      chapter05/gcc-libstdc++.sh
for p in m4 ncurses bash coreutils diffutils file findutils gawk grep gzip make patch sed tar xz; do
  $P $p- chapter06/$p.sh
done
$P binutils-2 chapter06/binutils-pass2.sh
$P gcc-1      chapter06/gcc-pass2.sh
echo STAGE1_OK
