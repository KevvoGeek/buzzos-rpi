#!/bin/bash
# Compila el kernel en el chroot y crea el paquete linux-<versión>-<revisión>.bpk en el repositorio local.
# uso: build-kernel.sh REVISIÓN      El árbol se conserva en /mnt/lfs-pi5/sources/kbuild: los cambios pequeños compilan en poco tiempo.
# OUT=carpeta: dónde dejar el paquete (por defecto, el repositorio local)
# Cada revisión tiene su propio «uname -r» (7.3.10-buzzos7): los módulos del kernel anterior conviven con los del nuevo.
# Al estilo de CachyOS: parches de scripts/kernel-parches (planificador BORE) y, si el chroot tiene clang, compilación con
# Clang + ThinLTO (LLVM=1). Los módulos externos (nvdriver) deben compilarse también con LLVM=1.
set -e
V=7.3.10; R=${1:?revisión}; K=$V-buzzos$R; L=/mnt/lfs-pi5; S=/root/lfs-pi5/scripts; T=$L/sources/kbuild; P=$L/sources/kpkg
BPM=/root/lfs-pi5/buzzos/target/x86_64-unknown-linux-musl/release/bpm
H=$(cat $S/kernel-parches/*.patch | sha256sum | cut -c1-12)
[ -f $T/.v-$V-$H ] || { rm -rf $T; mkdir -p $T; tar -xf $L/sources/linux-$V.tar.xz -C $T --strip-components=1
  for p in $S/kernel-parches/*.patch; do echo "parche $(basename $p)"; patch -d $T -p1 -s < $p; done; touch $T/.v-$V-$H; }
LLVM=; [ -x $L/usr/bin/clang ] && [ -x $L/usr/bin/ld.lld ] && LLVM=1
cp $S/kernel-buzzos.config $T/.config.frag; echo "CONFIG_LOCALVERSION=\"-buzzos$R\"" >> $T/.config.frag; echo "CONFIG_LOCALVERSION_AUTO=n" >> $T/.config.frag
MNT=0; mountpoint -q $L/proc || { MNT=1; $S/chroot-mount.sh; }
rc=0; $S/chroot-run.sh "set -e; ${LLVM:+export LLVM=1;} cd /sources/kbuild; make defconfig; scripts/kconfig/merge_config.sh -m .config .config.frag; make olddefconfig
  for o in \$(grep -v '^#' .config.frag | grep -o '^CONFIG_[A-Z0-9_]*=y'  | cut -d= -f1); do grep -q \"^\$o=y\" .config || echo \"AVISO: \$o no quedó activada\"; done
  make -s; [ \"\$(make -s kernelrelease)\" = $K ]
  rm -rf /sources/kpkg; mkdir -p /sources/kpkg/boot /sources/kpkg/usr/lib
  make -s INSTALL_MOD_PATH=/sources/kpkg/usr INSTALL_MOD_STRIP=1 modules_install; rm -f /sources/kpkg/usr/lib/modules/$K/build
  cp arch/x86/boot/bzImage /sources/kpkg/boot/vmlinuz-$K; cp System.map /sources/kpkg/boot/System.map-$K; cp .config /sources/kpkg/boot/config-$K" || rc=$?
[ $MNT = 0 ] || $S/chroot-umount.sh
[ $rc = 0 ] || exit $rc
[ -f $P/usr/lib/modules/$K/modules.dep ] || { echo "faltan los módulos"; exit 1; }
$BPM pack $P --name linux --version $V-$R --description "Kernel Linux y sus módulos" --replaces buzzos-base --script /root/lfs-pi5/buzzos/recipes/linux/linux.install -o ${OUT:-$L/var/lib/bpm/repo/core}
rm -rf $P; echo KERNEL_OK $K; echo "AVISO: nvdriver va ligado al kernel: ejecuta scripts/build-nvdriver.sh y publícalos juntos"
