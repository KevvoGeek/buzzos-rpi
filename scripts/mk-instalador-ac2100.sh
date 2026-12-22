#!/bin/bash
# Instalador de BuzzOS Router para grabar desde Breed en el Redmi AC2100: img/BuzzOS-Router-0.1-ac2100-breed.bin
# Es un núcleo con todo en la RAM (busybox estático, kernel1.bin y el sistema en tar.xz) que graba «kernel» y «ubi» y reinicia.
# Usa la imagen ya hecha por mk-router-mt7621.sh (img/rw-ac2100/raiz e img/…-kernel1.bin). uso: mk-instalador-ac2100.sh
set -e
D=/root/lfs-pi5; S=$D/src/ac2100; T=$S/linux; O=$S/k-inst; I=$S/inst; RAIZ=$D/img/rw-ac2100/raiz; K1=$D/img/BuzzOS-Router-0.1-ac2100-kernel1.bin
OUT=$D/img/BuzzOS-Router-0.1-ac2100-breed.bin; J=${J:-8}; . $S/env.sh; export ARCH=mips CROSS_COMPILE=$CROSS
[ -x $RAIZ/usr/bin/brouter ] && [ -f $K1 ] || { echo "primero: scripts/mk-router-mt7621.sh"; exit 1; }
# --- 1. busybox estático con lo que hace falta para grabar
B=$S/b/busybox-inst; rm -rf $B; mkdir -p $B; tar -xf $S/dl/busybox-1.38.0.tar.bz2 -C $B --strip-components=1; cd $B; make defconfig >/dev/null
sed -i 's/^# CONFIG_STATIC is not set/CONFIG_STATIC=y/' .config
for o in FLASH_ERASEALL NANDWRITE UBIATTACH UBIDETACH UBIMKVOL TAR FEATURE_SEAMLESS_XZ UNXZ XZCAT CMP SHA256SUM STAT AWK; do grep -q "^CONFIG_$o=y" .config || sed -i "s/^# CONFIG_$o is not set/CONFIG_$o=y/" .config; done
sed -i 's/^CONFIG_TC=y/# CONFIG_TC is not set/' .config; yes '' | make oldconfig >/dev/null 2>&1
make -j$J CROSS_COMPILE=$CROSS >/dev/null 2>&1 || make CROSS_COMPILE=$CROSS 2>&1 | tail -20
for o in FLASH_ERASEALL NANDWRITE UBIATTACH UBIMKVOL TAR UNXZ CMP SHA256SUM; do grep -q "^CONFIG_$o=y" .config || { echo "busybox sin $o"; exit 1; }; done
file busybox | grep -q 'statically linked'
make CROSS_COMPILE=$CROSS busybox.links >/dev/null 2>&1 || ./applets/busybox.mkll include/autoconf.h > busybox.links 2>/dev/null || true
[ -s busybox.links ] || ./busybox --list-full 2>/dev/null > busybox.links || qemu-mipsel ./busybox --list-full > busybox.links; grep -q 'bin/sh$' busybox.links || { echo 'busybox sin sh'; exit 1; }
# --- 2. lo que va en la RAM
rm -rf $I; mkdir -p $I/instalar; cp $K1 $I/instalar/kernel1.bin
# xz -6: para descomprimir bastan unos 9 MiB de memoria (con -9 serían 65)
tar --numeric-owner -C $RAIZ -cf - . | xz -6 -T$J -c > $I/instalar/raiz.tar.xz
(cd $I/instalar; sha256sum kernel1.bin raiz.tar.xz > sumas.txt)
L=$I/lista; { echo "dir /dev 755 0 0"; echo "nod /dev/console 600 0 0 c 5 1"; echo "dir /proc 755 0 0"; echo "dir /sys 755 0 0"; echo "dir /mnt 755 0 0"; echo "dir /bin 755 0 0"
  echo "file /bin/busybox $B/busybox 755 0 0"; for a in $(grep -o '[^/]*$' $B/busybox.links | sort -u); do [ $a = busybox ] || echo "slink /bin/$a busybox 777 0 0"; done
  echo "file /init $D/router/ac2100/instalar.sh 755 0 0"; echo "dir /instalar 755 0 0"; } > $L
# el sistema NO va en la RAM del núcleo (Breed no arranca imágenes tan grandes): va pegado detrás, en un tar
tar --numeric-owner --format=ustar -C $I/instalar -cf $I/carga.tar kernel1.bin raiz.tar.xz sumas.txt
# --- 3. el núcleo de siempre con esa RAM dentro y sin montar nada de la NAND al arrancar
mkdir -p $O; cp $S/k/.config $O/.config
printf 'CONFIG_BLK_DEV_INITRD=y\nCONFIG_INITRAMFS_SOURCE="%s"\nCONFIG_INITRAMFS_COMPRESSION_NONE=y\nCONFIG_LOCALVERSION="-buzzos-mt7621-instalador"\n' $L >> $O/.config
make -s -C $T O=$O olddefconfig >/dev/null; grep -q '^CONFIG_BLK_DEV_INITRD=y' $O/.config; make -s -C $T O=$O -j$J vmlinux
DTB=$(find $S/k/arch/mips/boot/dts/ralink -name 'mt7621_xiaomi_redmi-router-ac2100.dtb'); W=$S/inst-img; rm -rf $W; mkdir -p $W; cp $DTB $W/i.dtb
fdtput -t s $W/i.dtb /chosen bootargs-override "console=ttyS0,115200n8 loglevel=6 rdinit=/init"
fdtput -t s $W/i.dtb /leds/status_amber linux,default-trigger heartbeat   # latido en ámbar = el núcleo del instalador arrancó
${CROSS}objcopy -O binary -R .reginfo -R .notes -R .note -R .comment -R .mdebug -R .note.gnu.build-id -S $O/vmlinux $W/vmlinux.bin
cat $W/vmlinux.bin $W/i.dtb > $W/k.bin; TK=$(stat -c %s $W/k.bin); echo "núcleo + RAM: $((TK/1048576)) MiB"
# como el kernel1.bin normal: se descomprime en 0x80001000 y el cargador va en 0x82000000 (el núcleo no puede llegar ahí)
[ $TK -lt $((0x1f00000)) ] || { echo "el núcleo del instalador es demasiado grande"; exit 1; }
lzma -9 -c $W/k.bin > $W/k.lzma; python3 -I $D/router/parches/lzma-loader/tamano-lzma.py $W/k.lzma $TK; cp -a $S/openwrt/target/linux/ramips/image/lzma-loader/src $W/loader; python3 -I $D/router/parches/lzma-loader/leds-ac2100.py $W/loader
make -s -C $W/loader CROSS_COMPILE=$CROSS LZMA_TEXT_START=0x82000000 LOADADDR=0x80001000 LOADER_DATA=$W/k.lzma \
  BOARD="xiaomi,redmi-router-ac2100" PLATFORM=mt7621 SUBTARGET=mt7621 CACHE_FLAGS=-DCONFIG_CACHELINE_SIZE=32 clean all >/dev/null
mkimage -A mips -O linux -T kernel -C none -a 0x80001000 -e 0x80001000 -n "BuzzOS Router instalador" -d $W/loader/loader.bin $W/u.bin >/dev/null
TU=$(stat -c %s $W/u.bin); echo "lo que arranca Breed: $((TU/1024)) KiB"; [ $TU -lt 8388608 ]
# uImage, relleno hasta el siguiente bloque de 128 KiB y la carga: el instalador la busca ahí
{ cat $W/u.bin; head -c $(( (TU+131071)/131072*131072 - TU )) /dev/zero; cat $I/carga.tar; } > $OUT
(cd $D/img; sha256sum $(basename $OUT) > $(basename $OUT).sha256); echo "$(basename $OUT): $(( $(stat -c %s $OUT) / 1048576 )) MiB"; echo INSTALADOR_OK
