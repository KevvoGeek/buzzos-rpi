#!/bin/bash
# Kernel de la Banana Pi BPI-R64 (MT7622), de las mismas fuentes que el de la Pi 5, aparte (src/r64).
# Crea router/repo/linux-mt7622-<versión>-<revisión>-aarch64.bpk. uso: build-kernel-r64.sh REVISIÓN
set -e
R=${1:?revisión}; S=/root/lfs-pi5/scripts; T=/root/lfs-pi5/src/r64/arbol; O=/root/lfs-pi5/src/r64/k; P=/root/lfs-pi5/src/r64/kpkg; OUT=/root/lfs-pi5/router/repo
BPM=/root/lfs-pi5/buzzos/target/x86_64-unknown-linux-musl/release/bpm; export ARCH=arm64 CROSS_COMPILE=aarch64-linux-gnu-; J=${J:-9}; mkdir -p $O
M="make -s -C $S/../src/r64/arbol O=$O"; V=$($M kernelversion); K=$V-buzzos-r64-$R
# de las opciones comunes no van las que son de una tele
grep -vE 'DRM|CEC|_BT|BT=|USB_VIDEO|HID|NTFS|BTRFS|CIFS|DM_|HZ_1000|SCHED_CLASS_EXT|TRANSPARENT_HUGEPAGE|CONFIG_BRIDGE=|UINPUT' $S/kernel-pi5.config | cat - $S/kernel-r64.config > $O/frag
printf 'CONFIG_LOCALVERSION="-buzzos-r64-%s"\nCONFIG_LOCALVERSION_AUTO=n\n' $R >> $O/frag
$M defconfig; sed -i -E '/^CONFIG_ARCH_[A-Z0-9_]+=y/{/ARCH_(MEDIATEK|HAS|SUPPORTS|WANT|USE|ENABLE|HAVE|KEEP|MMAP|SELECT|INLINE|BINFMT|STACKWALK|SPARSEMEM|DEFAULT|FORCE|CLOCKSOURCE|MHP|PROC|DMA|FLATMEM|MIGHT|HIBERNATION|SUSPEND|CORRECT|NEED|PTE|INVALIDATE|WEAK|LINEAR|MEMORY|ENABLE|HANDLES|32BIT|HUGETLB|IRQ)/!d}' $O/.config
(cd $O; $T/scripts/kconfig/merge_config.sh -m -O $O .config frag >/dev/null); $M olddefconfig
for o in $(grep -o '^CONFIG_[A-Za-z0-9_]*=[ym]' $O/frag | cut -d= -f1 | sort -u); do grep -qE "^$o=(y|m)" $O/.config || echo "AVISO: $o no quedó activada"; done
[ -z "$SOLO_CONFIG" ] || exit 0
[ -n "$SOLO_PAQUETE" ] || $M -j$J Image.gz modules mediatek/mt7622-bananapi-bpi-r64.dtb; [ "$($M kernelrelease)" = $K ]
rm -rf $P; mkdir -p $P/boot $P/usr/lib; $M INSTALL_MOD_PATH=$P/usr INSTALL_MOD_STRIP=1 modules_install; rm -f $P/usr/lib/modules/$K/build
cp $O/arch/arm64/boot/Image.gz $P/boot/Image.gz; cp $O/arch/arm64/boot/dts/mediatek/mt7622-bananapi-bpi-r64.dtb $P/boot/; cp $O/System.map $P/boot/System.map-$K; cp $O/.config $P/boot/config-$K
install -Dm644 $T/COPYING $P/usr/share/licenses/linux-mt7622/COPYING
BPM_ARCH=aarch64 $BPM pack $P --name linux-mt7622 --version $V-$R --description "Kernel Linux para Banana Pi BPI-R64 (MediaTek MT7622)" --conflicts linux-rpi --script /root/lfs-pi5/buzzos/recipes/linux/linux-mt7622.install -o $OUT
echo KERNEL_R64_OK $K
