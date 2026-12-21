#!/bin/bash
# pi-en-linea.sh USUARIO [IP] — una sola vez, para una BuzzOS TV instalada antes de que hubiera repositorio en línea:
# la apunta a https://bpk.buzzster.xyz/rpi5 y la actualiza. Pide la contraseña de la tele (SSH y sudo). Después, desde Ajustes.
set -e
U=${1:?usuario de la tele}; IP=${2:-$(cat "$(dirname "$0")/../.tv-ip" 2>/dev/null)}; : "${IP:?falta la IP de la tele}"; URL=${BUZZ_REPO_URL:-https://bpk.buzzster.xyz/rpi5}
[[ $U =~ ^[a-z][a-z0-9_-]*$ ]] || { echo "usuario no válido"; exit 1; }
curl -fsS -o /dev/null "$URL/index.toml" || { echo "el repositorio $URL todavía no está publicado"; exit 1; }
R='set -e; [ -e /etc/buzzos-pi ] || { echo "esto no es una BuzzOS TV"; exit 1; }
[ -e /etc/bpm.conf.antes ] || cp /etc/bpm.conf /etc/bpm.conf.antes
printf "%s\n" "# /etc/bpm.conf — repositorios de bpm (índices firmados por una clave de /etc/bpm/keys/)" "[[repo]]" "name = \"rpi5\"" "url = \"'$URL'\"" > /etc/bpm.conf
# /boot es FAT: sin «quiet» rechaza los permisos de los archivos del kernel al actualizar
grep -qE "[[:space:]]/boot[[:space:]].*quiet" /etc/fstab || sed -i -E "s#^([^[:space:]]+[[:space:]]+/boot[[:space:]]+vfat[[:space:]]+)#\1quiet,#" /etc/fstab
umount /boot; mount /boot   # «remount» no aplica esa opción
mount | grep -q " /boot .*quiet" || { echo "no se ha podido preparar /boot"; exit 1; }
rm -f /var/lib/bpm/sync/core.toml
bpm update; bpm upgrade -y; bpm check | tail -1; echo "Lista. Reinicia la tele: sudo bpower reboot"'
exec ssh -t -o StrictHostKeyChecking=accept-new "$U@$IP" "sudo sh -c $(printf %q "$R")"
