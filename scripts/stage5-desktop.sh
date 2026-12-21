#!/bin/bash
# Escritorio de BuzzOS: pila gráfica e iconos (recetas bpm, en el chroot) + buzz-shell + apps GPUI
set -e
LFS=/mnt/lfs-pi5; S=/root/lfs-pi5/scripts; REPO=/var/lib/bpm/repo/core
G=/root/lfs-pi5/buzzos-gui; SH=/root/lfs-pi5/buzzos-shell; WS=/root/lfs-pi5/buzzos
BPM=$WS/target/x86_64-unknown-linux-musl/release/bpm
REL=$(date +%y%m%d%H%M)        # número de revisión: cada ejecución actualiza los paquetes propios
. ~/.cargo/env
mkdir -p $LFS/var/cache/bpm/sources $LFS/logs/bpm
cp -n /root/lfs-pi5/blfs/sources/*.tar.* /root/lfs-pi5/blfs/sources/*.patch /root/lfs-pi5/blfs/sources/*.pem $LFS/var/cache/bpm/sources/ 2>/dev/null || true

echo ">>> herramientas Rust de BuzzOS (revisión $REL)"
(cd $WS && cargo build --release)
declare -A DESC=([bpm]="BuzzOS Package Manager" [bsh]="La shell de BuzzOS" [bedit]="Editor de texto de terminal"
  [bsvc]="Gestor de servicios SysV" [sysfetch]="Información del sistema con el logo de BuzzOS" [binstall]="Instalador de BuzzOS"
  [badmin]="Ayudante de Ajustes para cambios del sistema (solo administradores)"
  [bpower]="Apagar y reiniciar desde el escritorio sin ser root"
  [btime]="Hora por internet (SNTP)" [bfw]="Cortafuegos de BuzzOS (nftables)"
  [bpm-server]="Servidor de repositorios de bpm: sirve, firma y recibe paquetes")
# badmin arrastra los demás: así llegan también a los sistemas ya instalados
declare -A DEPS=([badmin]=btime,bfw,unbound [bfw]=nftables) KEEP=([btime]=etc/btime/btime.conf [bfw]=etc/bfw/bfw.conf)
KEY=/root/lfs-pi5/keys/buzzos.key   # clave oficial de firma de BuzzOS (la pública va en /etc/bpm/keys)
VER=$(grep -m1 '^version' $WS/Cargo.toml | cut -d'"' -f2)
for app in "${!DESC[@]}"; do
  d=$(mktemp -d); install -Dm755 $WS/target/x86_64-unknown-linux-musl/release/$app $d/usr/bin/$app
  [ -f $WS/$app/files/$app.init ] && install -Dm755 $WS/$app/files/$app.init $d/etc/rc.d/init.d/$app
  [ -f $WS/$app/files/$app.conf ] && install -Dm644 $WS/$app/files/$app.conf $d/etc/$app/$app.conf
  SCRIPT=(); [ -f $WS/$app/$app.install ] && SCRIPT=(--script $WS/$app/$app.install)
  $BPM pack $d --name $app --version $VER-$REL --description "${DESC[$app]}" --depends "${DEPS[$app]:-}" --backup "${KEEP[$app]:-}" "${SCRIPT[@]}" -o $LFS$REPO >/dev/null; rm -rf $d
done
rm -rf $LFS/usr/share/bpm/recipes; cp -r $WS/recipes $LFS/usr/share/bpm/
install -Dm644 ${KEY%.key}.pub $LFS/etc/bpm/keys/buzzos.pub
cat > $LFS/etc/bpm.conf <<'EOT'
# repositorio local, solo durante la compilación (al final lo cambia image-bpm-conf.sh)
[[repo]]
name = "core"
url = "file:///var/lib/bpm/repo/core"
EOT
# carpetas personales (useradd -m copia /etc/skel); user-dirs.dirs es el estándar XDG que leen las apps
for d in Escritorio Descargas Documentos Imágenes Música Vídeos Plantillas Público; do
  install -d -m755 "$LFS/etc/skel/$d" "$LFS/root/$d"
done
install -d -m755 $LFS/etc/skel/.config $LFS/root/.config
cat > $LFS/etc/skel/.config/user-dirs.dirs <<'EOT'
# Carpetas personales (formato XDG): las usan el Explorador, Recortes, los navegadores, mpv…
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
$BPM repo-index $LFS$REPO --name core --sign $KEY >/dev/null
# solo las herramientas propias aquí (el escritorio se actualiza al final, cuando ya están sus dependencias);
# bpm-server se empaqueta pero no se instala por defecto
$BPM --root $LFS update >/dev/null

cp /etc/resolv.conf $LFS/etc/resolv.conf.build
$S/chroot-mount.sh
trap '$S/chroot-umount.sh; rm -f $LFS/etc/resolv.conf.build' EXIT

# piezas de la base que ya son paquetes propios (se pueden actualizar con bpm upgrade)
$S/build-recipes.sh glibc openssl libmnl libnftnl nftables unbound
$BPM --root $LFS install -y $(printf '%s\n' "${!DESC[@]}" | grep -vx bpm-server)
# el kernel lo compila aparte scripts/build-kernel.sh REVISIÓN
ls $LFS$REPO/linux-[0-9]*.bpk >/dev/null 2>&1 || { echo "!!! falta el paquete linux: scripts/build-kernel.sh 1"; exit 1; }
# pila gráfica y paquetes populares (consola + multimedia)
$S/build-recipes.sh $(cat $WS/recipes/graphics-order.txt $WS/recipes/popular-order.txt $WS/recipes/brave-order.txt $WS/recipes/apps-order.txt $WS/recipes/devices-order.txt)
# estos quedan solo en el repositorio (Tienda / bpm install); el resto de populares va preinstalado
# (mpv y lo que necesita se quedan: es el motor de la app Vídeos)
REPO_ONLY="python-glad2 nasm
           jq oniguruma tree tmux libevent rsync
           $(grep -vxE 'fuse3|android-file-transfer|libusb' $WS/recipes/apps-order.txt | tac | tr '\n' ' ')
           xorgproto xcb-proto xtrans"
inst=$(chroot $LFS /usr/bin/bpm list | sed 's/\x1b\[[0-9;]*m//g' | awk '{print $1}')
rm -f $LFS/etc/bird/bird.conf.bpksave; rmdir $LFS/etc/bird 2>/dev/null || true
rm_list=$(for p in $REPO_ONLY; do echo "$inst" | grep -qx "$p" && echo $p; done)
[ -n "$rm_list" ] && chroot $LFS /usr/bin/bpm remove $rm_list >/dev/null


echo ">>> apps GPUI (solo Wayland)"
(cd $G && cargo build --release --target x86_64-unknown-linux-gnu --no-default-features --target-dir target-buzzos)
REL_G=$G/target-buzzos/x86_64-unknown-linux-gnu/release
d=$(mktemp -d)
for b in buzz-files buzz-store buzz-monitor buzz-services buzz-settings buzz-snip buzz-archive buzz-terminal buzz-edit buzz-photos buzz-music buzz-video buzz-backup buzz-firewall buzz-wine buzz-calc buzz-calendar buzz-clock buzz-notes buzz-drop buzz-pass buzz-report buzz-pdf buzz-printers buzz-usb; do install -Dm755 $REL_G/$b $d/usr/bin/$b; done
$BPM pack $d --name buzz-apps --version 0.1.0-$REL --description "Apps gráficas de BuzzOS (GPUI): archivos, tienda, monitor, servicios, ajustes, recortes, archivos comprimidos, fotos, música, vídeos, copias de seguridad, programas de Windows, calculadora, calendario, reloj, notas, Buzz Drop, Buzz Pass, PDF, impresoras y grabar en USB" \
     --depends alsa-lib,libarchive,libxkbcommon,mesa,mpv,papirus-icon-theme,badmin,android-file-transfer,cups,ipp-usb,bluez-alsa,buzzster -o $LFS$REPO; rm -rf $d

# cuenta de Buzzster: nube (TwoDrive), copias, agenda, Buzz Connect y avisos
(cd /root/lfs-pi5/buzzster && cargo build --release --bin buzz-cloud)
d=$(mktemp -d); install -Dm755 /root/lfs-pi5/buzzster/target/release/buzz-cloud $d/usr/bin/buzz-cloud
$BPM pack $d --name buzzster --version 0.1.0-$REL --description "Cuenta de Buzzster: TwoDrive, copias en la nube, Buzz Connect, Buzz Drop y avisos (cifrado de extremo a extremo)" --depends openssl -o $LFS$REPO; rm -rf $d

# el instalador gráfico va aparte: está en la ISO live, pero binstall no lo deja en el sistema instalado
d=$(mktemp -d)
install -Dm755 $REL_G/buzz-installer $d/usr/bin/buzz-installer
install -Dm644 $G/desktop/applications/buzz-installer.desktop $d/usr/share/applications/buzz-installer.desktop
$BPM pack $d --name buzz-installer --version 0.1.0-$REL --description "Instalador gráfico de BuzzOS (solo en la ISO live)" \
     --depends binstall,libxkbcommon,mesa,papirus-icon-theme -o $LFS$REPO; rm -rf $d

echo ">>> buzz-rdp (escritorio remoto: cliente y servidor)"
RD=/root/lfs-pi5/buzzos-rdp
(cd $RD && cargo build --release)
d=$(mktemp -d)
for b in buzz-rdp buzz-rdp-session buzz-rdpd; do install -Dm755 $RD/target/x86_64-unknown-linux-gnu/release/$b $d/usr/bin/$b; done
install -Dm644 -t $d/usr/share/applications $G/desktop/applications/buzz-rdp.desktop $G/desktop/applications/buzz-rdp-session.desktop
$BPM pack $d --name buzz-rdp --version 0.1.0-$REL --description "Escritorio remoto (RDP): conéctate a Windows y a otros BuzzOS, y deja que se conecten a este" \
     --depends alsa-lib,buzz-shell,libxkbcommon,mesa,wayland,papirus-icon-theme -o $LFS$REPO; rm -rf $d

echo ">>> buzz-shell"
(cd $SH && cargo build --release)
d=$(mktemp -d)
install -Dm755 $SH/target/release/buzz-shell $d/usr/bin/buzz-shell
install -Dm755 $SH/target/release/buzz-dm $d/usr/sbin/buzz-dm
install -Dm755 $SH/target/release/buzz-splash $d/usr/bin/buzz-splash
install -Dm755 $SH/target/release/notify-send $d/usr/bin/notify-send
install -Dm755 $SH/target/release/buzz-admin $d/usr/bin/buzz-admin
# pantalla de bloqueo: comprueba la contraseña de quien lo ejecuta, y solo la suya
install -o root -g root -Dm4755 $SH/target/release/buzz-unlock $d/usr/bin/buzz-unlock
$BPM pack $d --name buzz-shell --version 0.1.0-$REL --description "Escritorio de BuzzOS (estilo Fluent): compositor Wayland, barra de tareas, menú Inicio y pantalla de inicio de sesión buzz-dm (Rust/Smithay)" \
     --depends libinput,libxkbcommon,libdrm,mesa,seatd,wayland,xkeyboard-config,papirus-icon-theme -o $LFS$REPO; rm -rf $d

echo ">>> buzz-desktop"
d=$(mktemp -d)
install -Dm755 $G/desktop/buzz-session $d/usr/bin/buzz-session
install -Dm755 $G/desktop/weston-session $d/usr/bin/weston-session
install -Dm755 $G/desktop/xdg-open $d/usr/bin/xdg-open
install -Dm644 $G/desktop/buzz-session.sh $d/etc/profile.d/buzz-session.sh
install -Dm754 $G/desktop/rc/splash $d/etc/rc.d/init.d/splash
install -Dm644 -t $d/usr/share/applications $(ls $G/desktop/applications/*.desktop | grep -vE 'buzz-installer|buzz-rdp')
install -Dm644 -t $d/etc/buzz-shell $G/desktop/etc/dock $G/desktop/etc/icon-theme
install -Dm644 -t $d/usr/share/buzzos/icons $G/desktop/icons/*.png
install -Dm644 $G/desktop/icons/buzzos.svg $d/usr/share/icons/hicolor/scalable/apps/buzzos.svg
install -Dm644 $G/desktop/icons/buzzos.svg $d/usr/share/pixmaps/buzzos.svg
install -Dm644 $G/desktop/share/prueba-impresion.pdf $d/usr/share/buzzos/prueba-impresion.pdf
install -Dm644 -t $d/usr/share/fonts/dejavu $G/assets/fonts/*.ttf
install -Dm644 $G/assets/fonts/LICENSE-DejaVu $d/usr/share/licenses/dejavu/LICENSE
install -Dm644 $G/assets/fonts/LICENSE-Inter $d/usr/share/licenses/inter/LICENSE
$BPM pack $d --name buzz-desktop --version 0.1.0-$REL --description "Sesión de escritorio BuzzOS (buzz-shell, lanzadores, fuentes; Weston de reserva)" \
     --depends buzz-shell,buzz-apps,bpower,dbus,foot,weston,fontconfig,seatd,papirus-icon-theme,fluent-icon-theme --script $G/desktop/buzz-desktop.install -o $LFS$REPO; rm -rf $d

echo ">>> buzzboot (gestor de arranque UEFI) y tema de GRUB"
BB=/root/lfs-pi5/buzzboot
rustup target add x86_64-unknown-uefi >/dev/null 2>&1 || true
(cd $BB && cargo build --release --target x86_64-unknown-uefi)
$S/mk-grub-theme.sh $BB/grub-theme >/dev/null
d=$(mktemp -d)
install -Dm644 $BB/target/x86_64-unknown-uefi/release/buzzboot.efi $d/usr/lib/buzzboot/buzzboot.efi
install -Dm755 $BB/files/buzzboot-update $d/usr/sbin/buzzboot-update
mkdir -p $d/usr/share/buzzboot; cp -r $BB/grub-theme $d/usr/share/buzzboot/grub-theme
install -Dm644 $G/assets/fonts/LICENSE-Inter $d/usr/share/licenses/buzzboot/LICENSE-Inter
$BPM pack $d --name buzzboot --version 0.1.0-$REL --description "Gestor de arranque UEFI de BuzzOS (Rust) y tema de GRUB a juego" \
     --script $BB/files/buzzboot.install -o $LFS$REPO; rm -rf $d

echo ">>> ArtCraft (oficina en la ISO; el resto, en el repositorio)"
$S/artcraft.sh /root/lfs-pi5/office/out
cp -n /root/lfs-pi5/office/out/*.bpk $LFS$REPO/

$BPM repo-index $LFS$REPO --name core --sign $KEY
$S/chroot-run.sh 'set -e; bpm update; bpm upgrade -y
  for p in buzz-shell buzz-apps buzz-desktop buzz-rdp tela-circle-icon-theme fluent-icon-theme foot buzz-installer buzzboot wordcraft gridcraft deckcraft; do bpm list | grep -q "^$p " || bpm install -y $p; done
  fc-cache -f; bpm list | wc -l'
# el kernel que venía dentro de buzzos-base ya no hace falta: en la imagen solo queda el del paquete linux
K=$(sed -n 's#^boot/vmlinuz-##p' $LFS/var/lib/bpm/local/linux/files)
[ -f "$LFS/boot/vmlinuz-$K" ] && [ -f "$LFS/usr/lib/modules/$K/modules.dep" ] || { echo "!!! el paquete linux no quedó instalado"; exit 1; }
for f in $LFS/boot/{vmlinuz,config,System.map}-*; do case $f in *-$K) ;; *) rm -f "$f" ;; esac; done
for d in $LFS/usr/lib/modules/*; do [ "${d##*/}" = "$K" ] || rm -rf "$d"; done
sed -i -E "/^(boot\/(vmlinuz|config|System\.map)-|usr\/lib\/modules\/.)/d" $LFS/var/lib/bpm/local/buzzos-base/files
$S/chroot-run.sh "bpm check" | tail -3
echo STAGE5_OK

# a partir de aquí la imagen usa solo el repositorio en línea. Va lo último a propósito: los «bpm update/install» de esta
# compilación usan el repositorio local
$S/image-bpm-conf.sh
