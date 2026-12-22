#!/bin/bash
# Núcleo del BuzzOS Router para PC (x86_64): el de BuzzOS para PC más lo del router (scripts/kernel-router-x86.config).
# uso: build-kernel-router-x86.sh REVISIÓN    → router/repo-x86/linux-router-7.3.10-REV-x86_64.bpk
# Se compila en el chroot de BuzzOS para PC (/mnt/lfs), en un árbol propio (/sources/kbuild-router): el del núcleo del PC no se toca.
# Va con su «uname -r» (7.3.10-buzzosREV-router) y choca con «linux»: un equipo tiene uno u otro.
set -e
V=7.3.10; R=${1:?revisión}; K=$V-buzzos$R-router; L=/mnt/lfs; S=/root/lfs/scripts; D=/root/lfs-pi5; T=$L/sources/kbuild-router; P=$L/sources/kpkg-router
BPM=$D/buzzos/target/x86_64-unknown-linux-musl/release/bpm; O=${OUT:-$D/router/repo-x86}; mkdir -p $O
H=$(cat $S/kernel-parches/*.patch | sha256sum | cut -c1-12)
[ -f $T/.v-$V-$H ] || { rm -rf $T; mkdir -p $T; tar -xf $L/sources/linux-$V.tar.xz -C $T --strip-components=1
  for p in $S/kernel-parches/*.patch; do echo "parche $(basename $p)"; patch -d $T -p1 -s < $p; done; touch $T/.v-$V-$H; }
LLVM=; [ -x $L/usr/bin/clang ] && [ -x $L/usr/bin/ld.lld ] && LLVM=1
cat $S/kernel-buzzos.config $D/scripts/kernel-router-x86.config > $T/.config.frag; printf 'CONFIG_LOCALVERSION="-buzzos%s-router"\nCONFIG_LOCALVERSION_AUTO=n\n' $R >> $T/.config.frag
MNT=0; mountpoint -q $L/proc || { MNT=1; $S/chroot-mount.sh; }
# 8 de los 12 hilos: que el equipo siga respondiendo
rc=0; $S/chroot-run.sh "set -e; export MAKEFLAGS=-j8; ${LLVM:+export LLVM=1;} cd /sources/kbuild-router; make defconfig; scripts/kconfig/merge_config.sh -m .config .config.frag; make olddefconfig
  for o in \$(grep -v '^#' .config.frag | grep -o '^CONFIG_[A-Z0-9_]*=[ym]' | cut -d= -f1); do grep -q \"^\$o=[ym]\" .config || echo \"AVISO: \$o no quedó activada\"; done
  make -s; [ \"\$(make -s kernelrelease)\" = $K ]
  rm -rf /sources/kpkg-router; mkdir -p /sources/kpkg-router/boot /sources/kpkg-router/usr/lib
  make -s INSTALL_MOD_PATH=/sources/kpkg-router/usr INSTALL_MOD_STRIP=1 modules_install; rm -f /sources/kpkg-router/usr/lib/modules/$K/build
  cp arch/x86/boot/bzImage /sources/kpkg-router/boot/vmlinuz-$K; cp System.map /sources/kpkg-router/boot/System.map-$K; cp .config /sources/kpkg-router/boot/config-$K" || rc=$?
[ $MNT = 0 ] || $S/chroot-umount.sh
[ $rc = 0 ] || exit $rc
[ -f $P/usr/lib/modules/$K/modules.dep ] || { echo "faltan los módulos"; exit 1; }
BPM_ARCH=x86_64 $BPM pack $P --name linux-router --version $V-$R --description "Kernel Linux del BuzzOS Router para PC" --conflicts linux --script $D/buzzos/recipes/linux-router/linux-router.install -o $O
rm -rf $P; echo KERNEL_OK $K
