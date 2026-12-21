#!/bin/bash
# BuzzOS para Raspberry Pi 5 sobre la base ARM64 (tras pi-build-rest.sh): herramientas propias, kernel de la Pi, pila
# gráfica sin LLVM (Mesa v3d/vc4), escritorio, modo TV y asistente del primer arranque. Después: mk-pi-img.sh
# Los paquetes son aarch64 (BPM_ARCH=aarch64 para el bpm del PC). Las recetas se compilan en el chroot ARM (emulado,
# con el compilador rápido /opt/xc); las apps Rust se compilan en el PC con --target aarch64.
set -e
LFS=/mnt/lfs-pi5; S=/root/lfs-pi5/scripts; REPO=/var/lib/bpm/repo/core
G=/root/lfs-pi5/buzzos-gui; SH=/root/lfs-pi5/buzzos-shell; WS=/root/lfs-pi5/buzzos
BPM=$WS/target/x86_64-unknown-linux-musl/release/bpm
A=aarch64-unknown-linux-musl; AG=aarch64-unknown-linux-gnu
export BPM_ARCH=aarch64
REL=$(date +%y%m%d%H%M)
KEY=/root/lfs/keys/buzzos.key      # la clave oficial no sale de esta máquina; aquí solo se firma el índice local
. ~/.cargo/env
grep -q PI_BASE_OK /root/lfs-pi5/logs/pi-build-rest.out || { echo "la base (pi-build-rest.sh) no terminó"; exit 1; }
mkdir -p $LFS/var/cache/bpm/sources $LFS/logs/bpm $LFS$REPO
# fuentes ya descargadas para x86 (son las mismas)
for f in /mnt/lfs/var/cache/bpm/sources/*; do [ -e $LFS/var/cache/bpm/sources/${f##*/} ] || ln $f $LFS/var/cache/bpm/sources/ 2>/dev/null || cp $f $LFS/var/cache/bpm/sources/; done

echo ">>> herramientas Rust de BuzzOS para aarch64 (revisión $REL)"
(cd $WS && cargo build --release && cargo build --release --target $A)
declare -A DESC=([bpm]="BuzzOS Package Manager" [bsh]="La shell de BuzzOS" [bedit]="Editor de texto de terminal"
  [bsvc]="Gestor de servicios SysV" [sysfetch]="Información del sistema con el logo de BuzzOS" [binstall]="Instalador y asistente del primer arranque de BuzzOS"
  [badmin]="Ayudante de Ajustes para cambios del sistema (solo administradores)"
  [bpower]="Apagar y reiniciar desde el escritorio sin ser root"
  [bcec]="HDMI-CEC del modo TV: el mando de la tele, y encenderla y apagarla"
  [btime]="Hora por internet (SNTP)" [bfw]="Cortafuegos de BuzzOS (nftables)"
  [bpm-server]="Servidor de repositorios de bpm: sirve, firma y recibe paquetes")
declare -A DEPS=([badmin]=btime,bfw,unbound [bfw]=nftables) KEEP=([btime]=etc/btime/btime.conf [bfw]=etc/bfw/bfw.conf [bcec]=etc/bcec/bcec.conf)
VER=$(grep -m1 '^version' $WS/Cargo.toml | cut -d'"' -f2)
for app in "${!DESC[@]}"; do
  d=$(mktemp -d); install -Dm755 $WS/target/$A/release/$app $d/usr/bin/$app
  [ -f $WS/$app/files/$app.init ] && install -Dm755 $WS/$app/files/$app.init $d/etc/rc.d/init.d/$app
  [ -f $WS/$app/files/$app.conf ] && install -Dm644 $WS/$app/files/$app.conf $d/etc/$app/$app.conf
  SCRIPT=(); [ -f $WS/$app/$app.install ] && SCRIPT=(--script $WS/$app/$app.install)
  $BPM pack $d --name $app --version $VER-$REL --description "${DESC[$app]}" --depends "${DEPS[$app]:-}" --backup "${KEEP[$app]:-}" "${SCRIPT[@]}" -o $LFS$REPO >/dev/null; rm -rf $d
done
mkdir -p $LFS/usr/share/bpm; rm -rf $LFS/usr/share/bpm/recipes; cp -r $WS/recipes $LFS/usr/share/bpm/
install -Dm644 ${KEY%.key}.pub $LFS/etc/bpm/keys/buzzos.pub
cat > $LFS/etc/bpm.conf <<'EOT'
# repositorio local, solo durante la compilación (al final lo cambia image-bpm-conf.sh)
[[repo]]
name = "core"
url = "file:///var/lib/bpm/repo/core"
EOT
for d in Escritorio Descargas Documentos Imágenes Música Vídeos Plantillas Público; do install -d -m755 "$LFS/etc/skel/$d" "$LFS/root/$d"; done
install -d -m755 $LFS/etc/skel/.config $LFS/root/.config
cat > $LFS/etc/skel/.config/user-dirs.dirs <<'EOT'
XDG_DESKTOP_DIR="$HOME/Escritorio"
XDG_DOWNLOAD_DIR="$HOME/Descargas"
XDG_DOCUMENTS_DIR="$HOME/Documentos"
XDG_PICTURES_DIR="$HOME/Imágenes"
XDG_MUSIC_DIR="$HOME/Música"
XDG_VIDEOS_DIR="$HOME/Vídeos"
XDG_TEMPLATES_DIR="$HOME/Plantillas"
XDG_PUBLICSHARE_DIR="$HOME/Público"
EOT
echo es_ES > $LFS/etc/skel/.config/user-dirs.locale
cp $LFS/etc/skel/.config/user-dirs.{dirs,locale} $LFS/root/.config/

if [ ! -d $LFS/var/lib/bpm/local/buzzos-base ]; then
  echo ">>> registrando el sistema base en la base de datos de bpm"
  ( cd $LFS && find . -xdev \( -path ./sources -o -path ./buildsys -o -path ./logs -o -path ./proc -o -path ./sys -o -path ./opt/xc \
      -o -path ./dev -o -path ./run -o -path ./tmp -o -path ./var/lib/bpm -o -path ./var/cache/bpm -o -path ./var/tmp -o -path ./root -o -path ./home \
      -o -path ./etc/bpm.conf -o -path ./etc/bpm -o -path ./usr/share/bpm -o -path ./etc/skel \) -prune -o -print \
    | sed 's#^\./##' | grep -v '^\.$' | while read -r f; do [ -d "$f" ] && [ ! -L "$f" ] && echo "$f/" || echo "$f"; done ) > /tmp/pi-base.files
  PROV=$(grep '^chapter08/' /root/lfs-pi5/book/pages.txt | sed 's#chapter08/##;s#\.html##' \
         | grep -vE '^(introduction|pkgmgt|aboutdebug|stripping|cleanup)$' | tr 'A-Z' 'a-z' | paste -sd,)
  $BPM --root $LFS adopt buzzos-base 0.1-1 --files-from /tmp/pi-base.files \
       --description "Sistema base BuzzOS para Raspberry Pi 5 (Linux From Scratch r13.1-49)" --provides "$PROV,lfs-bootscripts"
fi

echo ">>> kernel de la Raspberry Pi"
ls $LFS$REPO/linux-rpi-*.bpk >/dev/null 2>&1 || $S/build-kernel-pi.sh 1
$BPM repo-index $LFS$REPO --name core --sign $KEY >/dev/null
$BPM --root $LFS update >/dev/null

cp /etc/resolv.conf $LFS/etc/resolv.conf.build
$S/chroot-mount.sh
trap '$S/chroot-umount.sh; rm -f $LFS/etc/resolv.conf.build' EXIT
# badmin y bfw dependen de nftables y unbound: se instalan cuando ya están compilados
$BPM --root $LFS install -y $(printf '%s\n' "${!DESC[@]}" | grep -vxE 'bpm-server|badmin|bfw') linux-rpi
$S/build-recipes.sh openssl libmnl libnftnl nftables unbound dhcpcd
$BPM --root $LFS update >/dev/null; $BPM --root $LFS install -y bfw badmin
# pila gráfica (sin LLVM ni drivers de Intel/AMD), paquetes populares y dispositivos; dbus y lo que usa Archivos
# solo modo TV: sin Weston, terminal, impresión ni utilidades de escritorio (android-file-transfer: fotos y vídeos del móvil)
$S/build-recipes.sh $(grep -vxE 'weston|tllist|fcft|foot|tela-circle-icon-theme' $WS/recipes/graphics-order.txt) \
  $(grep -vxE 'nasm|git|wget|rsync|libevent|tmux|tree|oniguruma|jq' $WS/recipes/popular-order.txt) dbus fuse3 libusb android-file-transfer sbc bluez bluez-alsa v4l-utils dvb-firmware
REPO_ONLY="python-glad2 xorgproto xcb-proto xtrans"
inst=$(chroot $LFS /usr/bin/bpm list | sed 's/\x1b\[[0-9;]*m//g' | awk '{print $1}')
rm_list=$(for p in $REPO_ONLY; do echo "$inst" | grep -qx "$p" && echo $p; done)
[ -n "$rm_list" ] && chroot $LFS /usr/bin/bpm remove $rm_list >/dev/null

echo ">>> apps GPUI para aarch64 (solo Wayland)"
(cd $G && cargo build --release --target $AG --no-default-features --target-dir target-pi --bin buzz-tv --bin buzz-tv-radio --bin buzz-tv-tiempo --bin buzz-tv-setup --bin buzz-tv-player --bin buzz-tv-twitch)
REL_G=$G/target-pi/$AG/release
d=$(mktemp -d)
for b in buzz-tv buzz-tv-player; do install -Dm755 $REL_G/$b $d/usr/bin/$b; done
install -Dm644 -t $d/usr/share/buzzos/icons $G/assets/tv-icons/*.svg   # también los de las apps de la tienda sin instalar
$BPM pack $d --name buzz-apps --version 0.1.0-$REL --description "BuzzOS TV: inicio, TDT, vídeos, música, fotos, Tienda TV y ajustes" \
     --depends alsa-lib,libarchive,libxkbcommon,mesa,mpv,papirus-icon-theme,badmin,android-file-transfer,bluez-alsa,v4l-utils,dvb-firmware -o $LFS$REPO; rm -rf $d

# buzz-tv-youtube no se empaqueta: YouTube solo entrega el principio de los vídeos (403) a quien no demuestra ser su app
# apps de la Tienda TV: un paquete «tv-*» por app (se instalan desde la tienda del modo TV)
for t in radio:"Radio por internet para el modo TV (emisoras de radio-browser.info)" tiempo:"El tiempo para el modo TV (Open-Meteo)" \
         twitch:"Directos de Twitch para el modo TV (app no oficial, sin cuenta)"; do
  n=${t%%:*}; d=$(mktemp -d)
  install -Dm755 $REL_G/buzz-tv-$n $d/usr/bin/buzz-tv-$n
  install -Dm644 $G/desktop/applications/buzz-tv-$n.desktop $d/usr/share/applications/buzz-tv-$n.desktop
  $BPM pack $d --name tv-$n --version 0.1.0-$REL --description "${t#*:}" --depends buzz-apps -o $LFS$REPO; rm -rf $d
done

d=$(mktemp -d)
install -Dm755 $REL_G/buzz-tv-setup $d/usr/bin/buzz-tv-setup
$BPM pack $d --name buzz-installer --version 0.1.0-$REL --description "Primer arranque de BuzzOS TV: empareja el mando y configura la tele con él" \
     --depends binstall,bluez,libxkbcommon,mesa,papirus-icon-theme -o $LFS$REPO; rm -rf $d

echo ">>> buzz-shell"
(cd $SH && cargo build --release --target $AG)
d=$(mktemp -d)
install -Dm755 $SH/target/$AG/release/buzz-shell $d/usr/bin/buzz-shell
install -Dm755 $SH/target/$AG/release/buzz-dm $d/usr/sbin/buzz-dm
install -Dm755 $SH/target/$AG/release/buzz-splash $d/usr/bin/buzz-splash
install -Dm755 $SH/target/$AG/release/notify-send $d/usr/bin/notify-send
install -Dm755 $SH/target/$AG/release/buzz-admin $d/usr/bin/buzz-admin
install -o root -g root -Dm4755 $SH/target/$AG/release/buzz-unlock $d/usr/bin/buzz-unlock
$BPM pack $d --name buzz-shell --version 0.1.0-$REL --description "Escritorio de BuzzOS (estilo Fluent): compositor Wayland, barra de tareas, menú Inicio, modo TV y pantalla de inicio de sesión buzz-dm (Rust/Smithay)" \
     --depends libinput,libxkbcommon,libdrm,mesa,seatd,wayland,xkeyboard-config,papirus-icon-theme -o $LFS$REPO; rm -rf $d

echo ">>> buzz-desktop"
d=$(mktemp -d)
install -Dm755 $G/desktop/buzz-session $d/usr/bin/buzz-session
install -Dm755 $G/desktop/xdg-open $d/usr/bin/xdg-open
install -Dm644 $G/desktop/buzz-session.sh $d/etc/profile.d/buzz-session.sh
install -Dm754 $G/desktop/rc/splash $d/etc/rc.d/init.d/splash
install -Dm644 -t $d/usr/share/applications $G/desktop/applications/buzz-tv.desktop
install -Dm644 -t $d/etc/buzz-shell $G/desktop/etc/dock $G/desktop/etc/icon-theme
install -Dm644 -t $d/usr/share/buzzos/icons $G/desktop/icons/*.png
install -Dm644 $G/desktop/icons/buzzos.svg $d/usr/share/icons/hicolor/scalable/apps/buzzos.svg
install -Dm644 $G/desktop/icons/buzzos.svg $d/usr/share/pixmaps/buzzos.svg
install -Dm644 -t $d/usr/share/fonts/dejavu $G/assets/fonts/*.ttf
install -Dm644 $G/assets/fonts/LICENSE-DejaVu $d/usr/share/licenses/dejavu/LICENSE
install -Dm644 $G/assets/fonts/LICENSE-Inter $d/usr/share/licenses/inter/LICENSE
$BPM pack $d --name buzz-desktop --version 0.1.0-$REL --description "Sesión gráfica de BuzzOS TV (buzz-shell, fuentes e iconos)" \
     --depends buzz-shell,buzz-apps,bpower,dbus,fontconfig,seatd,papirus-icon-theme,fluent-icon-theme --script $G/desktop/buzz-desktop.install -o $LFS$REPO; rm -rf $d

echo ">>> buzzos-pi (arranque de la Raspberry Pi y primer arranque)"
d=$(mktemp -d); P=/root/lfs-pi5/pi
install -Dm644 $P/boot/config.txt $d/boot/config.txt
install -Dm754 $P/rc/pi-firstboot $d/etc/rc.d/init.d/pi-firstboot
install -Dm644 $P/profile/buzz-firstboot.sh $d/etc/profile.d/buzz-firstboot.sh
echo "Raspberry Pi 5" > $d/etc/buzzos-pi
# firmware del Bluetooth de la placa (RPi-Distro/bluez-firmware), sin modificar y con su licencia
install -Dm644 $P/firmware/BCM4345C0.hcd $d/usr/lib/firmware/brcm/BCM4345C0.hcd
install -Dm644 $P/firmware/LICENSE.cypress $d/usr/share/licenses/buzzos-pi/LICENSE.cypress
$BPM pack $d --name buzzos-pi --version 0.1.0-$REL --description "BuzzOS para Raspberry Pi 5: config.txt, primer arranque (agrandar la raíz y asistente)" \
     --depends linux-rpi --backup boot/config.txt -o $LFS$REPO; rm -rf $d

$BPM repo-index $LFS$REPO --name core --sign $KEY
$S/chroot-run.sh 'set -e; bpm update; bpm upgrade -y
  for p in buzzos-pi linux-firmware-wifi buzz-shell buzz-apps buzz-desktop fluent-icon-theme alsa-utils wpa_supplicant iw buzz-installer tv-radio tv-tiempo tv-twitch; do bpm list | grep -q "^$p " || bpm install -y $p; done
  fc-cache -f; bpm list | wc -l'
$S/chroot-run.sh "bpm check" | tail -3
# servicios imprescindibles: red, hora por internet (la Pi no trae pila de reloj), cortafuegos y sesión gráfica
$S/chroot-run.sh 'for s in btime dhcpcd bcec; do bsvc enable $s; done
  for s in sysklogd bfw network dhcpcd seatd dbus bluetooth bluealsa badmin btime bcec; do ls /etc/rc.d/rc3.d/S*$s >/dev/null 2>&1 || { echo "!!! servicio sin activar: $s"; exit 1; }; done; echo "servicios activados"'
echo PI_STAGE5_OK
