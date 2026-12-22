#!/bin/sh
# /init del instalador de BuzzOS Router para el Redmi AC2100 (corre desde la RAM; lo arranca Breed)
# Graba el núcleo en la partición «kernel» y el sistema en «ubi», pone también el núcleo en «kernel_stock» (quita Padavan) y reinicia.
# No toca Bootloader (Breed), Config, Bdata ni factory.
# La configuración queda de fábrica: «ubi» se borra entera (ahí está todo lo de BuzzOS). «Config» (la nvram de Xiaomi/Padavan) no se
# borra a propósito: Breed puede guardar ahí su entorno (xiaomi.r3g.bootfw=2) y sin él arrancaría desde la partición de antes
export PATH=/bin
mount -t proc proc /proc; mount -t sysfs sys /sys; mount -t devtmpfs dev /dev 2>/dev/null
exec >/dev/console 2>&1
led() { for l in /sys/class/leds/*"$1"*status*; do [ -e "$l/brightness" ] && echo none > "$l/trigger" && echo "$2" > "$l/brightness"; done; }
parpadeo() { for l in /sys/class/leds/*"$1"*status*; do [ -e "$l/trigger" ] && echo timer > "$l/trigger"; done; }
mal() {
  echo; echo "!!! BuzzOS: NO se ha instalado: $1"; echo "!!! El router se queda así: apágalo y entra en Breed (reset al encender)."
  led white 0; parpadeo amber; while true; do sleep 3600; done
}
echo; echo "=== Instalador de BuzzOS Router (Redmi AC2100) ==="
led white 0; led amber 1
# --- 1. comprobar que es el router que esperamos, sin escribir nada
grep -q 'xiaomi,redmi-router-ac2100' /proc/device-tree/compatible || mal "esto no es un Redmi AC2100"
parte() { awk -v n="\"$1\"" '$4 == n { sub(":", "", $1); print $1 " " $2 }' /proc/mtd; }
set -- $(parte kernel); K=$1; KT=$2; set -- $(parte ubi); U=$1; UT=$2; set -- $(parte factory); F=$1; set -- $(parte kernel_stock); P=$1; PT=$2
echo "particiones:"; cat /proc/mtd
[ -n "$K" ] && [ -n "$U" ] && [ -n "$F" ] || mal "no están las particiones kernel, ubi y factory"
[ "$KT" = 00400000 ] || mal "la partición kernel no mide 4 MiB ($KT)"
[ "$UT" = 07580000 ] || mal "la partición ubi no mide 117,5 MiB ($UT)"
[ -n "$P" ] && [ "$PT" = 00400000 ] || mal "la partición kernel_stock (la del sistema anterior) no es la esperada"
# la carga (núcleo y sistema) la grabó Breed justo detrás del instalador, desde 0x200000 (kernel_stock, kernel, ubi):
# empieza en el primer bloque de 128 KiB después de la uImage. Se copia a la RAM antes de borrar nada.
L=$(head -c 16 /dev/$P | od -A n -t u1 -j 12 | awk '{ print (($1*256+$2)*256+$3)*256+$4 }')
[ -n "$L" ] && [ "$L" -gt 0 ] && [ "$L" -lt 8388608 ] || mal "no encuentro el instalador en kernel_stock (Breed tiene que grabarlo en 0x200000)"
OFF=$(( (L + 64 + 131071) / 131072 * 131072 )); echo ">>> leyendo el sistema desde la flash (posición $OFF)"
mkdir -p /instalar; cat /dev/$P /dev/$K /dev/$U 2>/dev/null | tail -c +$((OFF + 1)) | tar -x -C /instalar 2>/dev/null
cd /instalar && [ -f sumas.txt ] || mal "no está el sistema detrás del instalador"
sha256sum -c sumas.txt || mal "los archivos del instalador están dañados"
T=$(stat -c %s kernel1.bin); [ "$T" -le 4194304 ] || mal "el núcleo no cabe"
# --- 2. el núcleo
echo ">>> grabando el núcleo en /dev/$K"; parpadeo white
flash_eraseall /dev/$K || mal "no se pudo borrar la partición kernel"
nandwrite -p /dev/$K kernel1.bin || mal "no se pudo grabar el núcleo"
# lo grabado tiene que leerse igual
head -c $T /dev/$K | cmp -s - kernel1.bin || mal "el núcleo grabado no coincide (Breed sigue ahí: vuelve a grabar el instalador)"
# --- 3. el sistema: UBI nuevo, un volumen «rootfs» con todo el sitio, y los archivos
echo ">>> borrando el sistema anterior y su configuración (/dev/$U)"
flash_eraseall /dev/$U || mal "no se pudo borrar la partición ubi"
N=${U#mtd}; ubiattach -m $N -d 0 /dev/ubi_ctrl || mal "no se pudo preparar UBI"
ubimkvol /dev/ubi0 -N rootfs -m || mal "no se pudo crear el volumen"
mkdir -p /mnt; mount -t ubifs -o compr=zstd ubi0:rootfs /mnt || mount -t ubifs ubi0:rootfs /mnt || mal "no se pudo montar el sistema"
echo ">>> copiando el sistema (unos minutos)"
xz -dc raiz.tar.xz | tar -x -C /mnt || mal "no se pudo copiar el sistema"
[ -x /mnt/usr/bin/brouter ] && [ -f /mnt/etc/inittab ] || mal "el sistema copiado está incompleto"
sync; umount /mnt; ubidetach -d 0 /dev/ubi_ctrl; sync
# --- 4. el sistema anterior (Padavan o el de Xiaomi) se sustituye por el mismo núcleo de BuzzOS: así arranca BuzzOS
# tanto si Breed arranca desde «kernel_stock» (0x200000, donde Breed graba el firmware) como desde «kernel» (0x600000)
echo ">>> sustituyendo el sistema anterior por BuzzOS (/dev/$P, kernel_stock)"
flash_eraseall /dev/$P && nandwrite -p /dev/$P kernel1.bin && head -c $T /dev/$P | cmp -s - kernel1.bin || \
  echo "aviso: no se pudo grabar kernel_stock; BuzzOS está en «kernel» (Breed: xiaomi.r3g.bootfw = 2)"; sync
echo; echo "=== BuzzOS Router instalado. Reiniciando… ==="
echo "Conecta el PC a un puerto de casa (1, 2 o 3) y abre https://192.168.77.1"
led amber 0; led white 1; sleep 3; reboot -f
