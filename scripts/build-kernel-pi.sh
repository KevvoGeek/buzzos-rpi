#!/bin/bash
# Kernel de la Raspberry Pi 5 (raspberrypi/linux, rama rpi-7.3.y), compilado en el PC con el compilador cruzado de Debian
# (aarch64-linux-gnu-gcc). Crea el paquete linux-rpi-<versión>-<revisión>.bpk (arch aarch64).
# uso: build-kernel-pi.sh REVISIÓN
# Lo que va en la partición de arranque (FAT, montada en /boot): kernel_2712.img, bcm2712-rpi-5-b.dtb (y las demás Pi 5:
# 500, CM5), overlays/. Los módulos, en /usr/lib/modules/<versión>. El BORE de x86 no entra limpio en este árbol: aquí va sin él.
set -e
R=${1:?revisión}; S=/root/lfs-pi5/scripts; T=/root/lfs-pi5/src/k; P=/root/lfs-pi5/src/kpkg; L=/mnt/lfs-pi5
BPM=/root/lfs-pi5/buzzos/target/x86_64-unknown-linux-musl/release/bpm
export ARCH=arm64 CROSS_COMPILE=aarch64-linux-gnu-
J=${J:-$(nproc)}
cd $T
V=$(make -s kernelversion); K=$V-buzzos-pi$R
cp $S/kernel-pi5.config .config.frag
printf 'CONFIG_LOCALVERSION="-buzzos-pi%s"\nCONFIG_LOCALVERSION_AUTO=n\n' $R >> .config.frag
make -s bcm2712_defconfig
scripts/kconfig/merge_config.sh -m .config .config.frag >/dev/null
make -s olddefconfig
for o in $(grep -v '^#' .config.frag | grep -o '^CONFIG_[A-Z0-9_]*=[ym]' | cut -d= -f1); do grep -qE "^$o=(y|m)" .config || echo "AVISO: $o no quedó activada"; done
make -s -j$J Image.gz modules dtbs
[ "$(make -s kernelrelease)" = $K ]
rm -rf $P; mkdir -p $P/boot/overlays $P/usr/lib
make -s INSTALL_MOD_PATH=$P/usr INSTALL_MOD_STRIP=1 modules_install; rm -f $P/usr/lib/modules/$K/build
# en la Pi 5 el firmware carga kernel_2712.img (Image sin comprimir o gzip; vale cualquiera de los dos)
cp arch/arm64/boot/Image.gz $P/boot/kernel_2712.img
cp arch/arm64/boot/dts/broadcom/bcm2712*.dtb $P/boot/
cp arch/arm64/boot/dts/overlays/*.dtb* $P/boot/overlays/ 2>/dev/null || true
cp arch/arm64/boot/dts/overlays/README $P/boot/overlays/ 2>/dev/null || true
cp System.map $P/boot/System.map-$K; cp .config $P/boot/config-$K
install -Dm644 COPYING $P/usr/share/licenses/linux-rpi/COPYING
BPM_ARCH=aarch64 $BPM pack $P --name linux-rpi --version $V-$R --description "Kernel Linux para Raspberry Pi 5 (raspberrypi/linux), dtb y overlays" \
  --replaces buzzos-base --script /root/lfs-pi5/buzzos/recipes/linux/linux-rpi.install -o ${OUT:-$L/var/lib/bpm/repo/core}
echo KERNEL_PI_OK $K
