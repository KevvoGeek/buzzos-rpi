#!/bin/bash
# Integra BuzzOS sobre el LFS terminado: apps Rust como paquetes bpm, repositorio local, extras
set -e
LFS=/mnt/lfs-pi5
WS=/root/lfs-pi5/buzzos
REL=$WS/target/x86_64-unknown-linux-musl/release
REPO=/var/lib/bpm/repo/core
S=/root/lfs-pi5/scripts
. ~/.cargo/env

echo ">>> compilando apps Rust"
(cd $WS && cargo build --release)
BPM=$REL/bpm

echo ">>> empaquetando apps como .bpk"
mkdir -p $LFS$REPO
declare -A DESC=(
  [bpm]="BuzzOS Package Manager"
  [bsh]="La shell de BuzzOS"
  [bedit]="Editor de texto de terminal"
  [bsvc]="Gestor de servicios SysV"
  [sysfetch]="Información del sistema con el logo de BuzzOS"
  [binstall]="Instalador de BuzzOS"
)
VER=$(grep -m1 '^version' $WS/Cargo.toml | cut -d'"' -f2)
for app in "${!DESC[@]}"; do
  d=$(mktemp -d); install -Dm755 $REL/$app $d/usr/bin/$app
  $BPM pack $d --name $app --version $VER-1 --description "${DESC[$app]}" -o $LFS$REPO >/dev/null
  rm -rf $d
done
mkdir -p $LFS/usr/share/bpm; rm -rf $LFS/usr/share/bpm/recipes; cp -r $WS/recipes $LFS/usr/share/bpm/

cat > $LFS/etc/bpm.conf <<'EOT'
# /etc/bpm.conf — repositorios de bpm (se consultan en orden)
[[repo]]
name = "core"
url = "file:///var/lib/bpm/repo/core"

# Ejemplo de repositorio remoto (HTTP/HTTPS con un index.toml):
# [[repo]]
# name = "extra"
# url = "https://mi-servidor.example/buzzos/extra"
EOT

if [ ! -d $LFS/var/lib/bpm/local/buzzos-base ]; then
  echo ">>> registrando el sistema base LFS en la base de datos de bpm"
  ( cd $LFS && find . -xdev \( -path ./sources -o -path ./buildsys -o -path ./logs -o -path ./proc -o -path ./sys \
      -o -path ./dev -o -path ./run -o -path ./tmp -o -path ./var/lib/bpm -o -path ./var/tmp -o -path ./root -o -path ./home \
      -o -path ./etc/bpm.conf -o -path ./usr/share/bpm \) -prune -o -print \
    | sed 's#^\./##' | grep -v '^\.$' | while read -r f; do [ -d "$f" ] && [ ! -L "$f" ] && echo "$f/" || echo "$f"; done ) > /tmp/base.files
  PROV=$(grep '^chapter08/' $S/../book/pages.txt | sed 's#chapter08/##;s#\.html##' \
         | grep -vE '^(introduction|pkgmgt|aboutdebug|stripping|cleanup)$' | tr 'A-Z' 'a-z' | paste -sd,)
  $BPM --root $LFS adopt buzzos-base 0.1-1 --files-from /tmp/base.files \
       --description "Sistema base BuzzOS (Linux From Scratch r13.1-49)" --provides "$PROV,linux,lfs-bootscripts"
fi

echo ">>> instalando apps en el sistema con bpm"
$BPM repo-index $LFS$REPO --name core
$BPM --root $LFS update
$BPM --root $LFS install -y bpm bsh bedit bsvc sysfetch binstall

echo ">>> construyendo extras con bpm dentro del chroot"
$S/chroot-mount.sh
cp /etc/resolv.conf $LFS/etc/resolv.conf.build
for r in dosfstools dhcpcd; do
  if ! chroot $LFS /usr/bin/bpm list | grep -q "^$r "; then
    $S/chroot-run.sh "cp /etc/resolv.conf /etc/resolv.conf.orig; cp /etc/resolv.conf.build /etc/resolv.conf; \
      cd /tmp && bpm build /usr/share/bpm/recipes/$r -o $REPO --install; rc=\$?; \
      mv /etc/resolv.conf.orig /etc/resolv.conf; exit \$rc"
  fi
done
rm -f $LFS/etc/resolv.conf.build
$S/chroot-run.sh "bpm repo-index $REPO --name core && bpm update && bpm list"
echo STAGE4_OK
