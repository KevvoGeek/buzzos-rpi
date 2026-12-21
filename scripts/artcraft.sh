#!/bin/bash
# Empaqueta las apps de ArtCraft (binarios oficiales de github.com/storytold, firma comprobada por office/dl.sh).
# WordCraft, GridCraft y DeckCraft van en la ISO (stage5); las demás, solo en el repositorio.
# ArtCraft Studio queda fuera: necesita WebKitGTK. Los «-cli» tampoco se incluyen: doblan el tamaño.
set -e
cd /root/lfs-pi5/office; OUT=${1:-/mnt/lfs-pi5/var/lib/bpm/repo/core}; BPM=/root/lfs-pi5/buzzos/target/x86_64-unknown-linux-musl/release/bpm
export OUT BPM BPM_ARCH=aarch64   # BuzzOS Pi: binarios oficiales linux-aarch64 (office/rel-arm, firma comprobada)
pack() {
  IFS='|' read -r app ver alsa desc <<<"$1"
  ls "$OUT/$app-$ver-"*.bpk >/dev/null 2>&1 && { echo "= $app $ver"; exit 0; }
  src=xa/$app-$ver-linux-aarch64; [ -d $src ] || { [ -f rel-arm/$app-$ver-linux-aarch64.tar.gz ] || { echo "- $app (no descargado)"; exit 0; }; mkdir -p xa; tar xzf rel-arm/$app-$ver-linux-aarch64.tar.gz -C xa --no-same-owner; }
  d=$(mktemp -d); mkdir -p $d/usr; cp -r $src/share $d/usr/; rm -rf $d/usr/share/{fish,zsh,bash-completion}
  install -Dm755 $src/bin/$app $d/usr/bin/$app
  mkdir -p $d/usr/share/licenses/$app; mv $d/usr/share/doc/$app/{LICENSE*,NOTICE*,OFL*,ATTRIBUTION*} $d/usr/share/licenses/$app/ 2>/dev/null || true
  chown -R root:root $d; chmod -R u=rwX,go=rX $d
  $BPM pack $d --name $app --version $ver-1 --description "$desc" --depends libxkbcommon,mesa,wayland,fontconfig$alsa -o $OUT >/dev/null; rm -rf $d; echo "+ $app $ver"
}
export -f pack
cat <<'L' | xargs -d '\n' -P4 -I{} bash -c 'set -e; pack "$1"' _ {}
wordcraft|0.21.0||Procesador de textos en Rust, compatible con Word (ArtCraft)
gridcraft|0.20.0||Hoja de cálculo en Rust, compatible con Excel (ArtCraft)
deckcraft|0.20.0|,alsa-lib|Presentaciones en Rust, compatible con PowerPoint (ArtCraft)
photocraft|0.24.6||Editor de fotos e imágenes en Rust (ArtCraft)
pdfcraft|0.23.2||Lector y editor de PDF en Rust (ArtCraft)
filmcraft|0.21.1|,alsa-lib|Editor de vídeo en Rust (ArtCraft)
lightcraft|0.23.0||Revelado y retoque de fotos no destructivo en Rust (ArtCraft)
vectorcraft|0.26.0||Dibujo vectorial en Rust (ArtCraft)
effectcraft|0.26.0|,alsa-lib|Animación gráfica y composición de vídeo en Rust (ArtCraft)
cadcraft|0.22.1||Diseño asistido (CAD) en Rust (ArtCraft)
figcraft|0.21.0||Diseño de interfaces y prototipos en Rust (ArtCraft)
designcraft|0.22.0||Maquetación de páginas en Rust (ArtCraft)
soundcraft|0.21.0|,alsa-lib|Estudio de audio en Rust (ArtCraft)
texturecraft|0.7.4||Pintura de texturas 3D en Rust (ArtCraft)
anicraft|0.3.0|,alsa-lib|Animación 2D en Rust (ArtCraft)
materialcraft|0.5.0||Materiales por nodos en Rust (ArtCraft)
fontcraft|0.1.0||Gestor de fuentes en Rust (ArtCraft)
L
