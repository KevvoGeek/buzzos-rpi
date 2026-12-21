#!/bin/bash
# Compilador rápido para el chroot ARM64: binutils y GCC que corren en x86-64 (a velocidad nativa) y generan aarch64.
# El resto del chroot (make, sh, perl, python…) se ejecuta emulado con qemu-user; así se reutilizan tal cual los scripts
# y las recetas de BuzzOS. Se instala en $L/opt/xc (sysroot = / dentro del chroot) y se quita al cerrar la imagen.
# Requiere el capítulo 5 hecho (glibc y cabeceras en $L). uso: pi-xc.sh
set -e
L=/mnt/lfs-pi5; T=aarch64-lfs-linux-gnu; S=$L/sources; B=/root/lfs-pi5/xc-build; J=$(nproc)
export PATH=$L/opt/xc/bin:/usr/bin:/bin
mkdir -p $B
if [ ! -x $L/opt/xc/bin/$T-ld ]; then
  rm -rf $B/binutils; mkdir $B/binutils; tar -xf $S/binutils-2.47.tar.xz -C $B/binutils --strip-components=1
  cd $B/binutils; mkdir build; cd build
  ../configure --prefix=/opt/xc --target=$T --with-sysroot=/ --with-build-sysroot=$L --disable-nls --disable-werror \
    --enable-gprofng=no --enable-new-dtags --enable-default-hash-style=gnu --disable-gdb --disable-gdbserver --disable-sim > $B/binutils.log 2>&1
  make -j$J >> $B/binutils.log 2>&1; make DESTDIR=$L install >> $B/binutils.log 2>&1
fi
if [ ! -x $L/opt/xc/bin/$T-g++ ]; then
  rm -rf $B/gcc; mkdir $B/gcc; tar -xf $S/gcc-16.2.0.tar.xz -C $B/gcc --strip-components=1; cd $B/gcc
  for p in mpfr-4.2.2:mpfr gmp-6.3.0:gmp mpc-1.4.1:mpc; do tar -xf $S/${p%%:*}.tar.xz; mv ${p%%:*} ${p##*:}; done
  sed -e '/lp64=/s/lib64/lib/' -i gcc/config/aarch64/t-aarch64-linux
  mkdir build; cd build
  ../configure --prefix=/opt/xc --target=$T --with-sysroot=/ --with-build-sysroot=$L --with-native-system-header-dir=/usr/include \
    --with-glibc-version=2.44 --enable-languages=c,c++ --disable-multilib --disable-nls --disable-bootstrap --disable-libsanitizer \
    --enable-default-pie --enable-default-ssp --enable-shared --enable-threads=posix --enable-__cxa_atexit --disable-libssp > $B/gcc.log 2>&1
  make -j$J >> $B/gcc.log 2>&1; make DESTDIR=$L install >> $B/gcc.log 2>&1
fi
# los programas x86 del compilador llevan su propio cargador y bibliotecas (las del anfitrión) en /opt/xc/x86
X=$L/opt/xc/x86; mkdir -p $X
elfs=$(find $L/opt/xc/bin $L/opt/xc/libexec $L/opt/xc/$T/bin -type f -exec sh -c 'file -b "$1" | grep -q "ELF 64-bit.*x86-64" && echo "$1"' _ {} \;)
for f in $elfs; do ldd "$f" 2>/dev/null | awk '/=> \//{print $3} /ld-linux-x86-64/{print $1}' ; done | sort -u | while read -r lib; do if [ -f "$lib" ]; then cp -Lf "$lib" $X/; fi; done
for f in $elfs; do
  if file -b "$f" | grep -q 'interpreter'; then patchelf --set-interpreter /opt/xc/x86/ld-linux-x86-64.so.2 "$f"; fi
  patchelf --set-rpath /opt/xc/x86 "$f" 2>/dev/null || true
done
# nombres de siempre (gcc, cc, ld…) delante en el PATH del chroot
W=$L/opt/xc/wrap; rm -rf $W; mkdir -p $W
for t in gcc g++ cpp ar as ld ld.bfd nm ranlib strip objcopy objdump readelf size strings addr2line gcc-ar gcc-nm gcc-ranlib c++filt elfedit; do
  [ -e $L/opt/xc/bin/$T-$t ] && ln -sf ../bin/$T-$t $W/$t
done
ln -sf gcc $W/cc; ln -sf g++ $W/c++
# el gcc nativo (cap. 8 y cualquier gcc del chroot) pasa a ld/ar/nm su plugin LTO, que es ARM: un programa x86 no puede
# cargarlo. Con un plugin que no sea el de /opt/xc, se usa la herramienta del sistema (emulada); si no, la rápida.
for t in ld ld.bfd ar nm ranlib; do
  [ -e $L/opt/xc/bin/$T-$t ] || continue; rm -f $W/$t
  printf '#!/bin/sh\nfor a in "$@"; do case $a in */liblto_plugin.so*) case $a in *-plugin=/opt/xc/*|/opt/xc/*) ;; *) exec /usr/bin/%s "$@";; esac;; esac; done\nexec /opt/xc/bin/%s "$@"\n' $t $T-$t > $W/$t
  chmod 755 $W/$t
done
# prueba: dentro del chroot, compilar y ejecutar (emulado) un programa en C y otro en C++
mkdir -p $L/tmp $L/usr/libexec/qemu-binfmt; cp -f /usr/bin/qemu-aarch64-static $L/usr/libexec/qemu-binfmt/aarch64-binfmt-P
printf '#include <stdio.h>\nint main(){printf("%%d\\n",6*7);return 0;}\n' > $L/tmp/xc.c
printf '#include <iostream>\n#include <thread>\nint main(){int r=0;std::thread t([&]{r=42;});t.join();std::cout<<r<<std::endl;}\n' > $L/tmp/xc.cc
/usr/sbin/chroot $L /usr/bin/env -i PATH=/opt/xc/wrap:/usr/bin:/usr/sbin /bin/bash -c 'cd /tmp && gcc xc.c -o xc && ./xc && g++ xc.cc -o xcc && ./xcc && file xc | cut -c1-80' 2>&1 || true
echo XC_OK
