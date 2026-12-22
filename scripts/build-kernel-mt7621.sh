#!/bin/bash
# Kernel del Redmi AC2100 (MT7621): fuentes 7.3.9 de siempre + parches y DTS de OpenWrt 25.12 (src/ac2100/linux).
# Crea router/repo-mipsel/linux-mt7621-<versión>-<revisión>-mipsel.bpk con /boot/kernel1.bin (uImage para la partición «kernel»).
# uso: build-kernel-mt7621.sh REVISIÓN      (SOLO_CONFIG=1: solo la configuración)
set -e
R=${1:?revisión}; D=/root/lfs-pi5; S=$D/src/ac2100; T=$S/linux; O=$S/k; P=$S/kpkg; OUT=$D/router/repo-mipsel; J=${J:-8}
BPM=$D/buzzos/target/x86_64-unknown-linux-musl/release/bpm; . $S/env.sh; export ARCH=mips CROSS_COMPILE=$CROSS; mkdir -p $O $OUT
M="make -s -C $T O=$O"; V=$($M kernelversion); K=$V-buzzos-mt7621-$R; OW=$S/openwrt/target/linux
# base: las de OpenWrt (generic + mt7621) y encima lo nuestro
cat $OW/generic/config-6.12 $OW/ramips/mt7621/config-6.12 > $O/.config
printf 'CONFIG_LOCALVERSION="-buzzos-mt7621-%s"\n' $R > $O/frag; cat $D/scripts/kernel-mt7621.config >> $O/frag
(cd $O; $T/scripts/kconfig/merge_config.sh -m -O $O .config frag >/dev/null 2>&1); $M olddefconfig >/dev/null 2>&1
for o in $(grep -o '^CONFIG_[A-Za-z0-9_]*=[ym]' $O/frag | cut -d= -f1 | sort -u); do grep -qE "^$o=(y|m)" $O/.config || echo "AVISO: $o no quedó activada"; done
[ -z "$SOLO_CONFIG" ] || exit 0
$M -j$J vmlinux modules; $M ralink/mt7621_xiaomi_redmi-router-ac2100.dtb 2>/dev/null || $M -j$J dtbs; [ "$($M kernelrelease)" = $K ]
DTB=$(find $O/arch/mips/boot/dts/ralink -name 'mt7621_xiaomi_redmi-router-ac2100.dtb'); [ -n "$DTB" ]
# como hace OpenWrt (uimage-lzma-loader): el núcleo con el DTB detrás, comprimido con lzma dentro de su cargador, en un uImage sin comprimir
W=$S/kimg; rm -rf $W; mkdir -p $W; $CROSS"objcopy" -O binary -R .reginfo -R .notes -R .note -R .comment -R .mdebug -R .note.gnu.build-id -S $O/vmlinux $W/vmlinux.bin
cat $W/vmlinux.bin $DTB > $W/vmlinux-dtb.bin; [ $(stat -c %s $W/vmlinux-dtb.bin) -lt $((0x1f00000)) ] || { echo "el núcleo descomprimido pisaría el cargador (0x82000000)"; exit 1; }; lzma -9 -c $W/vmlinux-dtb.bin > $W/kernel.lzma; python3 -I $D/router/parches/lzma-loader/tamano-lzma.py $W/kernel.lzma $(stat -c %s $W/vmlinux-dtb.bin)
# el cargador se copia a sí mismo a 0x82000000 y descomprime el núcleo en 0x80001000, donde se enlaza el del MT7621
cp -a $OW/ramips/image/lzma-loader/src $W/loader; python3 -I $D/router/parches/lzma-loader/leds-ac2100.py $W/loader; make -s -C $W/loader CROSS_COMPILE=$CROSS LZMA_TEXT_START=0x82000000 LOADADDR=0x80001000 LOADER_DATA=$W/kernel.lzma \
  BOARD="xiaomi,redmi-router-ac2100" PLATFORM=mt7621 SUBTARGET=mt7621 CACHE_FLAGS=-DCONFIG_CACHELINE_SIZE=32 clean all >/dev/null
mkimage -A mips -O linux -T kernel -C none -a 0x80001000 -e 0x80001000 -n "BuzzOS Router $K" -d $W/loader/loader.bin $W/kernel1.bin >/dev/null
TAM=$(stat -c %s $W/kernel1.bin); echo "kernel1.bin: $TAM bytes (máximo 4194304)"; [ $TAM -le 4194304 ] || { echo "no cabe en la partición del núcleo"; exit 1; }
rm -rf $P; mkdir -p $P/boot $P/usr/lib; $M INSTALL_MOD_PATH=$P/usr INSTALL_MOD_STRIP=1 modules_install; rm -f $P/usr/lib/modules/$K/build
cp $W/kernel1.bin $P/boot/kernel1.bin; cp $O/vmlinux $W/vmlinux.qemu 2>/dev/null; cp $O/System.map $P/boot/System.map-$K; cp $O/.config $P/boot/config-$K
install -Dm644 $T/COPYING $P/usr/share/licenses/linux-mt7621/COPYING
BPM_ARCH=mipsel $BPM pack $P --name linux-mt7621 --version $V-$R --description "Kernel Linux para el Redmi AC2100 (MediaTek MT7621)" -o $OUT >/dev/null
echo KERNEL_MT7621_OK $K
