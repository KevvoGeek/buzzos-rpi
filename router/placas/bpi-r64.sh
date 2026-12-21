# Banana Pi BPI-R64 (MediaTek MT7622, 2 Cortex-A53, 1 GB): lo que cambia al hacer la imagen del router (lo lee scripts/mk-router-img.sh)
# Tarjeta GPT: 1 bl2 (sector 1024) · 2 fip (2 MiB) · 3 ubootenv (4 MiB) · 4 BOOT (/boot, FAT) · 5 router (raíz, ext4)
# Los cargadores (ATF + U-Boot, libres) son los de la imagen oficial de OpenWrt para esta placa, comprobada con su suma; aquí solo
# cambia el entorno de U-Boot, que ejecuta /boot/boot.scr. El sector 0 también es el suyo: la placa busca ahí el cargador
PLACA_NOMBRE="Banana Pi BPI-R64"; KERNEL=linux-mt7622; PLACA_PAQUETES="linux-firmware-wifi"
INICIO=16; ARRANQUE=256; P_BOOT=4; P_RAIZ=5
OW=$D/src/r64/dl/openwrt-25.12.7-mediatek-mt7622-bananapi_bpi-r64-sdcard.img
echo "82e2443e38b56dd27337772d86863ca823ce42eb15d646be2149449994ab8e3b  $OW.gz" | sha256sum -c --quiet && [ -f $OW ] || { echo "falta la imagen de OpenWrt de la que salen los cargadores: $OW.gz"; exit 1; }
raiz_en() { echo "PARTUUID=$1-0000-4000-8000-00000000000$2"; }
particiones() {
  local u="0000-4000-8000-00000000000" n
  sgdisk -a 1 -n 1:1024:2047 -c 1:bl2 -t 1:8300 -A 1:set:0 -A 1:set:2 -n 2:4096:8191 -c 2:fip -t 2:ef00 -A 2:set:0 -n 3:8192:10239 -c 3:ubootenv -t 3:8300 -A 3:set:0 \
    -n 4:$((INICIO*2048)):+${ARRANQUE}M -c 4:BOOT -t 4:0700 -n 5:$(((INICIO+ARRANQUE)*2048)):0 -c 5:router -t 5:8300 -U $2-$u"0" $(for n in 1 2 3 4 5; do echo "-u $n:$2-$u$n"; done) $1 >/dev/null
  dd if=$OW of=$1 conv=notrunc bs=512 count=1 status=none; dd if=$OW of=$1 conv=notrunc bs=512 skip=1024 seek=1024 count=1024 status=none; dd if=$OW of=$1 conv=notrunc bs=512 skip=4096 seek=4096 count=4096 status=none
  printf '%s\n' 'bootdelay=1' 'disco=mmc 1' 'loadaddr=0x50000000' 'bootcmd=if load $disco:4 $loadaddr boot.scr ; then source $loadaddr ; fi ; echo "BuzzOS: no arranca, se reintenta" ; sleep 10 ; reset' > $W/uenv.txt
  mkenvimage -r -s 0x80000 -o $W/uenv.bin $W/uenv.txt; for n in 8192 9216; do dd if=$W/uenv.bin of=$1 conv=notrunc bs=512 seek=$n status=none; done
}
sistema() { # lo propio de la placa en la raíz: agrandar sin sfdisk, que cambiaría el sector 0
  echo bpi-r64 > $1/etc/buzzos-r64
  mkdir -p $1/etc/rc.d/init.d; sed -e 's#^ *echo ", +" | sfdisk .*#      brouter ampliar "$disk" "$num"#; /^ *partx -u/d; s/la Raspberry Pi/la placa/' /mnt/lfs-pi5/etc/rc.d/init.d/pi-firstboot > $1/etc/rc.d/init.d/pi-firstboot
  chmod 755 $1/etc/rc.d/init.d/pi-firstboot; grep -q 'brouter ampliar' $1/etc/rc.d/init.d/pi-firstboot
}
arranque() { # raíz, identificador, archivo de la imagen
  cat > $W/boot.txt <<X
# BuzzOS Router. Con el botón de reinicio (RST) pulsado al encender arranca el núcleo anterior
setenv bootargs "console=ttyS0,115200n8 swiotlb=512 root=$(raiz_en $2 5) rootfstype=ext4 rootwait fsck.repair=yes net.ifnames=0 loglevel=4 panic=10"
setenv nucleo 'load \$disco:4 0x50000000 Image\$v.gz && unzip 0x50000000 0x58000000 && load \$disco:4 0x4f000000 mt7622-bananapi-bpi-r64\$v.dtb && booti 0x58000000 - 0x4f000000'
setenv v
if button reset ; then setenv v -anterior ; fi
run nucleo
setenv v -anterior
run nucleo
setenv v
run nucleo
X
  mkimage -A arm64 -O linux -T script -C none -n "BuzzOS Router" -d $W/boot.txt $1/boot/boot.scr >/dev/null
}
