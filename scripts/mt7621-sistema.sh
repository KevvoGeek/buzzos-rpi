#!/bin/bash
# Sistema base de BuzzOS Router para el MT7621 (Redmi AC2100): mipsel soft-float con musl, con el toolchain de OpenWrt.
# Solo lo que hace falta para usar el router; lo grande (BGP, OpenVPN, Tor) va en paquetes aparte.
# Crea router/repo-mipsel/*.bpk. uso: mt7621-sistema.sh [paquete…]   (sin nada: todos, en orden)
set -e
S=/root/lfs-pi5/src/ac2100; D=/root/lfs-pi5; R=$D/buzzos/recipes; OUT=$D/router/repo-mipsel; DL=$S/dl; SYS=$S/sysroot
BPM=$D/buzzos/target/x86_64-unknown-linux-musl/release/bpm; J=${J:-8}
. $S/env.sh; H=mipsel-openwrt-linux-musl; export BPM_ARCH=mipsel
export CC=$H-gcc CXX=$H-g++ AR=$H-ar RANLIB=$H-ranlib STRIP=$H-strip LD=$H-ld NM=$H-nm OBJDUMP=$H-objdump
export CFLAGS="-Os -pipe -mips32r2 -mtune=24kc -fno-caller-saves" CPPFLAGS="-I$SYS/usr/include" LDFLAGS="-L$SYS/usr/lib -Wl,-rpath-link=$SYS/usr/lib -Wl,-O1 -Wl,--as-needed"
export PKG_CONFIG_LIBDIR=$SYS/usr/lib/pkgconfig PKG_CONFIG_SYSROOT_DIR=$SYS PKG_CONFIG_PATH=
CONF="--host=$H --build=x86_64-pc-linux-gnu --prefix=/usr --sysconfdir=/etc --localstatedir=/var --runstatedir=/run --sbindir=/usr/sbin --disable-static"
mkdir -p $OUT $SYS/usr/{lib,include}
fuente() { local f=$DL/$1; rm -rf $S/b/$2; mkdir -p $S/b; tar -xf $f -C $S/b; cd $S/b/$2; }
# deja en el sysroot lo que necesitan los siguientes (cabeceras, .so, .pc) y empaqueta solo lo que va al router
paquete() { # nombre versión descripción dependencias
  local p=$S/p/$1; cp -a $p/. $SYS/; find $SYS/usr/lib -name '*.la' -delete
  rm -rf $p/usr/include $p/usr/lib/pkgconfig $p/usr/share/{man,doc,info,aclocal} $p/usr/lib/*.a $p/usr/lib/*.la
  find $p -type f -perm /111 -exec sh -c 'file "$1" | grep -q ELF && '$STRIP' --strip-unneeded "$1"' _ {} \;
  find $p -name '*.so*' -type f -exec $STRIP --strip-unneeded {} \;
  rm -f $OUT/$1-$2-mipsel.bpk; $BPM pack $p --name $1 --version $2 --description "$3" ${4:+--depends $4} -o $OUT >/dev/null; echo "  $1 $2: $(du -sh $p | cut -f1)"; }
nuevo() { rm -rf $S/p/$1; mkdir -p $S/p/$1; P=$S/p/$1; }
lic() { install -Dm644 "$2" $P/usr/share/licenses/$1/$(basename $2); }

b_musl() { nuevo musl; install -d $P/usr/lib $P/lib
  cp -a $TC/lib/ld-musl-mipsel-sf.so.1 $TC/lib/libc.so $TC/lib/libgcc_s.so* $TC/lib/libatomic.so* $P/usr/lib/ 2>/dev/null; ln -sf ../usr/lib/ld-musl-mipsel-sf.so.1 $P/lib/ld-musl-mipsel-sf.so.1
  [ -L $P/usr/lib/ld-musl-mipsel-sf.so.1 ] && { rm $P/usr/lib/ld-musl-mipsel-sf.so.1; cp $TC/lib/libc.so $P/usr/lib/ld-musl-mipsel-sf.so.1; }
  lic musl $S/toolchain/LICENSES/MIT 2>/dev/null || lic musl $S/toolchain/COPYING; paquete musl 1.2.5-1 "Biblioteca C (musl) y libgcc del router MT7621" ""; }
b_openssl() { fuente openssl-4.1.1.tar.gz openssl-4.1.1; nuevo openssl
  ./Configure linux-mips32 --prefix=/usr --openssldir=/etc/ssl --libdir=lib --cross-compile-prefix= shared no-tests no-docs no-legacy no-comp no-ssl3 no-weak-ssl-ciphers no-unit-test $CFLAGS -latomic >/dev/null
  make -j$J >/dev/null; make DESTDIR=$P install_sw >/dev/null; rm -rf $P/usr/bin; lic openssl LICENSE.txt; paquete openssl 4.1.1-1 "Cifrado TLS (bibliotecas)" musl; }
b_libmnl() { fuente libmnl-1.0.5.tar.bz2 libmnl-1.0.5; nuevo libmnl; ./configure $CONF >/dev/null; make -j$J >/dev/null; make DESTDIR=$P install >/dev/null; lic libmnl COPYING; paquete libmnl 1.0.5-1 "Netlink (biblioteca)" musl; }
b_libnftnl() { fuente libnftnl-1.3.2.tar.xz libnftnl-1.3.2; nuevo libnftnl; ./configure $CONF >/dev/null; make -j$J >/dev/null; make DESTDIR=$P install >/dev/null; lic libnftnl COPYING; paquete libnftnl 1.3.2-1 "nftables (biblioteca)" libmnl; }
b_nftables() { fuente nftables-1.1.7.tar.xz nftables-1.1.7; nuevo nftables
  ./configure $CONF --disable-man-doc --without-json --without-cli --with-mini-gmp --disable-python >/dev/null; make -j$J >/dev/null; make DESTDIR=$P install >/dev/null
  rm -rf $P/usr/share/nftables $P/etc/nftables $P/usr/share/doc; lic nftables COPYING; paquete nftables 1.1.7-1 "Cortafuegos (nft)" libnftnl; }
b_libnl() { fuente libnl-3.12.0.tar.gz libnl-3.12.0; nuevo libnl; ./configure $CONF --disable-cli --disable-debug >/dev/null; make -j$J >/dev/null; make DESTDIR=$P install >/dev/null
  rm -rf $P/etc/libnl $P/usr/lib/libnl-{nf,xfrm,idiag}-3.so*; lic libnl COPYING; paquete libnl 3.12.0-1 "Netlink (biblioteca para el Wi-Fi)" musl; }
b_iw() { fuente iw-6.17.tar.xz iw-6.17; nuevo iw; make -j$J PKG_CONFIG=pkg-config >/dev/null; install -Dm755 iw $P/usr/sbin/iw; lic iw COPYING; paquete iw 6.17-1 "Herramienta del Wi-Fi" libnl; }
b_hostapd() { fuente hostapd-2.12.2.tar.gz hostapd-2.12.2/hostapd; nuevo hostapd; cp $R/hostapd/hostapd.config .config
  printf 'CONFIG_LIBNL32=y\nCFLAGS += -I%s/usr/include -I%s/usr/include/libnl3\nLIBS += %s\nLIBS_c += %s\n' $SYS $SYS "$LDFLAGS" "$LDFLAGS" >> .config; make -j$J BINDIR=/usr/sbin >/dev/null; install -Dm755 -t $P/usr/sbin hostapd hostapd_cli; lic hostapd ../COPYING
  paquete hostapd 2.12.2-1 "Punto de acceso Wi-Fi" libnl,openssl; }
b_expat() { fuente expat-2.11.0.tar.xz expat-2.11.0; nuevo expat; ./configure $CONF --without-docbook --without-examples --without-tests >/dev/null; make -j$J >/dev/null; make DESTDIR=$P install >/dev/null; rm -rf $P/usr/bin $P/usr/lib/cmake; lic expat COPYING; paquete expat 2.11.0-1 "XML (biblioteca)" musl; }
b_unbound() { fuente unbound-1.26.3.tar.gz unbound-1.26.3; nuevo unbound
  ./configure $CONF --libdir=/usr/lib --with-username=unbound --with-pidfile=/run/unbound.pid --with-rootkey-file=/var/lib/unbound/root.key --with-chroot-dir= --with-run-dir=/var/lib/unbound \
    --with-pthreads --without-pythonmodule --without-pyunbound --with-ssl=$SYS/usr --with-libexpat=$SYS/usr --disable-flto --disable-gost >/dev/null
  make -j$J >/dev/null; make DESTDIR=$P install >/dev/null; rm -f $P/usr/sbin/unbound-{host,checkconf,anchor} $P/usr/lib/libunbound.so*; rm -rf $P/usr/include $P/usr/lib/pkgconfig
  install -Dm644 $R/unbound/unbound.conf $P/etc/unbound/unbound.conf; install -d $P/etc/unbound/conf.d $P/usr/share/unbound
  cp /mnt/lfs-pi5/usr/share/unbound/root.key $P/usr/share/unbound/root.key; grep -q 20326 $P/usr/share/unbound/root.key; lic unbound LICENSE; paquete unbound 1.26.3-1 "Resolvedor DNS" openssl; }
b_dnsmasq() { fuente dnsmasq-2.93.tar.xz dnsmasq-2.93; nuevo dnsmasq; make -j$J CC=$CC PREFIX=/usr COPTS="-DNO_TFTP -DNO_AUTH -DNO_LOOP -DNO_DUMPFILE" CFLAGS="$CFLAGS" LDFLAGS="$LDFLAGS" >/dev/null
  install -Dm755 src/dnsmasq $P/usr/sbin/dnsmasq; lic dnsmasq COPYING; paquete dnsmasq 2.93-1 "Reparte direcciones en la red de casa (DHCP)" musl; }
b_dhcpcd() { fuente dhcpcd-10.5.3.tar.xz dhcpcd-10.5.3; nuevo dhcpcd; ./configure --host=$H --prefix=/usr --sysconfdir=/etc --libexecdir=/usr/lib/dhcpcd --dbdir=/var/lib/dhcpcd --runstatedir=/run --privsepuser=dhcpcd --without-udev >/dev/null
  make -j$J >/dev/null; make DESTDIR=$P install >/dev/null; rm -rf $P/usr/share; lic dhcpcd LICENSE; paquete dhcpcd 10.5.3-1 "Cliente DHCP (internet)" musl; }
b_ppp() { fuente ppp-2.5.5.tar.gz ppp-2.5.5; nuevo ppp; ./configure $CONF --without-pcap --without-pam --without-atm --disable-systemd --without-openssl --disable-microsoft-extensions --disable-eaptls --disable-peap >/dev/null
  make -j$J >/dev/null; make DESTDIR=$P install >/dev/null; rm -rf $P/usr/include $P/usr/lib/pkgconfig $P/etc/ppp/*.example; find $P/usr/lib/pppd -name '*.so' ! -name pppoe.so ! -name 'rp-pppoe.so' -delete 2>/dev/null || true
  lic ppp README; paquete ppp 2.5.5-1 "Conexión PPPoE" musl; }
b_wireguard() { fuente wireguard-tools-1.0.20260223.tar.xz wireguard-tools-1.0.20260223/src; nuevo wireguard-tools; make -j$J >/dev/null; install -Dm755 wg $P/usr/bin/wg; lic wireguard-tools ../COPYING; paquete wireguard-tools 1.0.20260223-1 "VPN WireGuard (wg)" musl; }
b_iproute2() { fuente iproute2-7.3.0.tar.xz iproute2-7.3.0; nuevo iproute2
  printf 'TC_CONFIG_NO_XT:=y\n' > config.include 2>/dev/null || true; ./configure --prefix=/usr >/dev/null 2>&1 || true
  make -j$J CC=$CC HOSTCC=gcc SUBDIRS="lib ip tc" CCOPTS="$CFLAGS" LDFLAGS="$LDFLAGS -Wl,-export-dynamic" >/dev/null; install -Dm755 ip/ip $P/usr/sbin/ip; install -Dm755 tc/tc $P/usr/sbin/tc
  lic iproute2 COPYING; paquete iproute2 7.3.0-2 "Red: ip y tc" libmnl; }
b_curl() { fuente curl-8.24.0.tar.xz curl-8.24.0; nuevo curl
  ./configure $CONF --with-openssl=$SYS/usr --without-libpsl --without-zlib --without-brotli --without-zstd --without-nghttp2 --without-libidn2 --disable-ldap --disable-rtsp --disable-dict --disable-telnet --disable-tftp --disable-pop3 --disable-imap --disable-smtp --disable-gopher --disable-mqtt --disable-smb --disable-manual \
    --with-ca-bundle=/etc/ssl/certs/ca-certificates.crt --with-ca-path=/etc/ssl/certs >/dev/null; make -j$J >/dev/null; make DESTDIR=$P install >/dev/null; rm -f $P/usr/bin/curl-config $P/usr/bin/wcurl
  install -Dm644 /mnt/lfs-pi5/etc/ssl/certs/ca-certificates.crt $P/etc/ssl/certs/ca-certificates.crt; lic curl COPYING; paquete curl 8.24.0-1 "Descargas por HTTPS (curl) y certificados" openssl; }
b_busybox() { fuente busybox-1.38.0.tar.bz2 busybox-1.38.0; nuevo busybox; make defconfig >/dev/null
  # lo que ya hacen otros programas (ip, dhcp, dns, cortafuegos) o no hace falta en un router
  for o in IP IPADDR IPLINK IPROUTE IPTUNNEL IPRULE IPNEIGH UDHCPC UDHCPD UDHCPC6 DHCPRELAY DUMPLEASES DNSD TC FEATURE_IP_RULE INETD HTTPD FTPD FTPGET FTPPUT TFTP TFTPD TELNET TELNETD SENDMAIL POPMAILDIR REFORMIME MAKEMIME \
    VI FEATURE_VI_COLON ED PATCH MAN NANDWRITE NANDDUMP UBIATTACH UBIDETACH UBIMKVOL UBIRMVOL UBIRSVOL UBIUPDATEVOL FLASHCP FLASH_LOCK FLASH_UNLOCK FLASH_ERASEALL LPD LPR LPQ BRCTL SSL_CLIENT WGET TCPSVD UDPSVD \
    FDISK SFDISK MKFS_EXT2 MKFS_VFAT MKFS_MINIX MKFS_REISER FSCK_MINIX MKE2FS TUNE2FS FSCK SWAPON SWAPOFF MKSWAP RUNSV RUNSVDIR SV SVC SVLOGD CHPST ENVDIR ENVUIDGID SETUIDGID SOFTLIMIT CRONTAB CROND CHAT; do
    sed -i "s/^CONFIG_$o=y/# CONFIG_$o is not set/" .config; done
  sed -i 's/^# CONFIG_STATIC is not set/# CONFIG_STATIC is not set/; s|^CONFIG_PREFIX=.*|CONFIG_PREFIX="./_install"|' .config; yes '' | make oldconfig >/dev/null 2>&1
  make -j$J CROSS_COMPILE=$CROSS CFLAGS_EXTRA="$CFLAGS" >/dev/null 2>&1 || make CROSS_COMPILE=$CROSS CFLAGS_EXTRA="$CFLAGS" 2>&1 | tail -20
  install -Dm755 busybox $P/usr/bin/busybox
  # la lista de enlaces: sin ella el sistema no tendría ni init ni sh
  [ -s busybox.links ] || make CROSS_COMPILE=$CROSS busybox.links >/dev/null 2>&1 || true; [ -s busybox.links ] || qemu-mipsel -L $SYS ./busybox --list-full | sed 's#^#/#' > busybox.links
  for x in /sbin/init /bin/sh /bin/mount /sbin/getty /usr/sbin/ntpd; do grep -qx "$x" busybox.links || { echo "busybox sin $x"; exit 1; }; done
  # enlaces en /usr (la raíz tiene /bin, /sbin y /lib enlazados a /usr)
  while read -r l; do t=$(echo "$l" | sed 's#^/bin/#/usr/bin/#; s#^/sbin/#/usr/sbin/#'); [ "$t" = /usr/bin/busybox ] && continue; mkdir -p $P$(dirname $t); ln -sf /usr/bin/busybox $P$t; done < busybox.links
  lic busybox LICENSE; paquete busybox 1.38.0-2 "Herramientas básicas del sistema (sh, init, mount…)" musl; }
b_regdb() { nuevo wireless-regdb; tar -xf $DL/wireless-regdb-2026.09.03.tar.xz -C $S/b; install -Dm644 -t $P/usr/lib/firmware $S/b/wireless-regdb-2026.09.03/regulatory.db{,.p7s}; lic wireless-regdb $S/b/wireless-regdb-2026.09.03/LICENSE
  paquete wireless-regdb 2026.09.03-1 "Normas del Wi-Fi de cada país" ""; }
b_firmware() { nuevo linux-firmware-mt76; local F=$S/b/fw/linux-firmware-20261124 M=$DL/mt76
  install -Dm644 -t $P/usr/lib/firmware/mediatek $F/mediatek/mt7615_{cr4,n9,rom_patch}.bin; install -Dm644 -t $P/usr/lib/firmware $M/mt7603_e1.bin $M/mt7603_e2.bin
  install -Dm644 $F/LICENSES/LICENCE.mediatek $P/usr/share/licenses/linux-firmware-mt76/LICENCE.mediatek; install -Dm644 $M/LICENSE $P/usr/share/licenses/linux-firmware-mt76/LICENSE.mt7603
  paquete linux-firmware-mt76 20261124-1 "Firmware del Wi-Fi MediaTek MT7603 (2,4 GHz) y MT7615 (5 GHz), sin modificar" ""; }
b_ncurses() { fuente ncurses-6.6.tar.gz ncurses-6.6; nuevo ncurses
  ./configure --host=$H --build=x86_64-pc-linux-gnu --prefix=/usr --with-shared --without-normal --without-debug --without-cxx --without-cxx-binding --without-ada --without-manpages --without-progs --without-tests \
    --with-termlib --enable-widec --disable-db-install --with-fallbacks=linux,vt100,xterm,xterm-256color --without-tic-depends --disable-stripping >/dev/null
  make -j$J >/dev/null; make DESTDIR=$P install >/dev/null; rm -rf $P/usr/bin $P/usr/share/terminfo $P/usr/share/tabset; lic ncurses COPYING; paquete ncurses 6.6-1 "Terminales (biblioteca)" musl; }
b_readline() { fuente readline-8.3.tar.gz readline-8.3; nuevo readline; bash_cv_wcwidth_broken=no ./configure $CONF --with-curses --disable-install-examples >/dev/null
  make -j$J SHLIB_LIBS="-ltinfow" >/dev/null; make DESTDIR=$P install >/dev/null; rm -rf $P/usr/bin $P/usr/share/readline; lic readline COPYING; paquete readline 8.3-1 "Línea de órdenes (biblioteca)" ncurses; }
b_bird() { fuente bird-2.20.1.tar.gz bird-2.20.1; nuevo bird2
  ./configure $CONF --sysconfdir=/etc/bird --with-runtimedir=/run/bird --with-protocols=all --disable-libssh LIBS="-ltinfow" >/dev/null; make -j$J >/dev/null; make DESTDIR=$P install >/dev/null
  install -Dm640 $R/bird2/bird.conf $P/etc/bird/bird.conf; rm -rf $P/run $P/var/run; lic bird2 README; paquete bird2 2.20.1-1 "BIRD 2: enrutamiento BGP (lo maneja brouter)" readline; }
b_bgpq4() { fuente bgpq4-1.16.tar.gz bgpq4-1.16; nuevo bgpq4; [ -x configure ] || autoreconf -fi >/dev/null 2>&1; ./configure $CONF >/dev/null; make -j$J >/dev/null; make DESTDIR=$P install >/dev/null; lic bgpq4 COPYRIGHT
  paquete bgpq4 1.16-1 "Filtros BGP desde los registros IRR" musl; }
b_pathvector() { fuente pathvector-6.3.2.tar.gz pathvector-6.3.2; nuevo pathvector; patch -p1 < $D/router/parches/pathvector/32bits.patch >/dev/null; local G=/root/lfs/tools-go/usr/bin/go
  export GOPATH=$S/gopath GOCACHE=$S/gocache GOFLAGS=-mod=mod CGO_ENABLED=0 GOOS=linux GOARCH=mipsle GOMIPS=softfloat
  $G build -trimpath -ldflags "-s -w -X main.version=6.3.2" -o pathvector . >/dev/null; install -Dm755 pathvector $P/usr/bin/pathvector; lic pathvector LICENSE
  paquete pathvector 6.3.2-1 "Enrutamiento BGP declarativo (genera la configuración de BIRD)" bird2,bgpq4,curl; }

ALL="musl openssl libmnl libnftnl nftables libnl iw hostapd expat unbound dnsmasq dhcpcd ppp wireguard iproute2 curl busybox regdb firmware ncurses readline bird bgpq4 pathvector"
# en segundo plano y con wait: así «set -e» corta de verdad dentro de cada paso (con «|| …» bash lo desactiva)
for b in ${@:-$ALL}; do echo ">>> $b $(date +%T)"; ( b_$b ) > $S/log-$b.txt 2>&1 & if ! wait $!; then echo "FALLA $b"; grep -E 'error|Error' $S/log-$b.txt | head -8; exit 1; fi; tail -1 $S/log-$b.txt; done
