#!/bin/bash
# Acelera el chroot ARM64: herramientas de shell del PC (x86-64, nativas) en /opt/xc/hostbin, delante en el PATH.
# configure y make lanzan miles de procesos; emulados con qemu-user cada uno cuesta mucho, nativos casi nada.
# Fuera a propósito: uname/arch (dirían x86_64), perl, python y m4 (otros programas guardan su ruta o su configuración).
# Las rutas /opt/xc/hostbin que queden escritas en scripts instalados se cambian a /usr/bin al cerrar la imagen
# (mk-pi-img.sh); por si alguna queda dentro de un binario, la imagen lleva /opt/xc/hostbin con enlaces a /usr/bin.
set -e
L=/mnt/lfs-pi5; H=$L/opt/xc/hostbin; X=$L/opt/xc/x86
mkdir -p $H $X
T="bash sh make sed grep egrep fgrep gawk awk cat cp mv rm ln mkdir rmdir chmod chown touch ls tr sort uniq head tail wc cut
   expr test [ dirname basename env sleep printf echo install tee od cmp diff find xargs tar gzip xz bzip2 date true false
   comm join paste split csplit seq stat readlink realpath mktemp nproc md5sum sha256sum sum cksum fold fmt nl pr tac rev
   ptx expand unexpand shuf truncate sync pwd mkfifo dd df du id whoami groups logname hostid tty"
for t in $T; do [ $t = sh ] && continue
  s=$(command -v $t 2>/dev/null || true); [ -n "$s" ] && [ -f "$s" ] || continue
  s=$(readlink -f "$s"); file -b "$s" | grep -q 'ELF 64-bit.*x86-64' || continue
  cp -f "$s" $H/$t
  ldd "$s" 2>/dev/null | awk '/=> \//{print $3} /ld-linux-x86-64/{print $1}' | while read -r lib; do if [ -f "$lib" ]; then cp -Lfn "$lib" $X/; fi; done
done
# bash como sh: configure y make usan CONFIG_SHELL/SHELL
for f in $H/*; do
  [ -L "$f" ] && continue
  file -b "$f" | grep -q 'interpreter' && patchelf --set-interpreter /opt/xc/x86/ld-linux-x86-64.so.2 "$f"
  patchelf --set-rpath /opt/xc/x86 "$f" 2>/dev/null || true
done
# las dependencias indirectas (libselinux → libpcre2…) se buscan junto a cada biblioteca
for f in $X/*.so*; do case ${f##*/} in ld-linux*|libc.so*) continue;; esac; patchelf --set-rpath '$ORIGIN' "$f" 2>/dev/null || true; done
# prueba: que corran dentro del chroot y que uname siga diciendo aarch64
ln -sf bash $H/sh
/usr/sbin/chroot $L /usr/bin/env -i PATH=/opt/xc/wrap:/opt/xc/hostbin:/usr/bin:/usr/sbin /opt/xc/hostbin/bash -c \
  'echo hola | sed s/hola/adios/ | grep adios && gawk "BEGIN{print 6*7}" && make --version | head -1 && uname -m && id -un && ls -ld /tmp | cut -c1-10'
echo HOSTBIN_OK
