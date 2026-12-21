#!/bin/bash
# Prueba rápida de escritorio sin rehacer la ISO: mete los binarios recién compilados en una copia del disco de pruebas
# y lanza las pruebas indicadas en paralelo. uso: dev-ui.sh [taskbar terminal …]
cd /root/lfs-pi5; T=("$@"); [ $# = 0 ] && T=(taskbar terminal files shortcuts notify editor)
B="buzz-calc buzz-wine buzz-backup buzz-firewall buzz-terminal buzz-settings buzz-files buzz-edit buzz-store buzz-photos buzz-music buzz-video"
(cd buzzos-shell && cargo build --release 2>&1 | grep -E '^error|Finished' -A9) &
# sin las optimizaciones finales (LTO): solo para probar, se compila mucho antes
(cd buzzos-gui && CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 cargo build --release $(printf -- '--bin %s ' $B) --target x86_64-unknown-linux-gnu --no-default-features --target-dir target-dev 2>&1 | grep -E '^error|Finished' -A9) & wait
P=$PWD/iso/test-par/ui; mkdir -p $P; rm -f $P/disk.qcow2
qemu-img create -q -f qcow2 -F qcow2 -b $PWD/iso/test/disk.qcow2 $P/disk.qcow2
R=buzzos-gui/target-dev/x86_64-unknown-linux-gnu/release; I=buzzos-shell/target/release/buzz-shell:/usr/bin/buzz-shell,buzzos-shell/target/release/buzz-unlock:/usr/bin/buzz-unlock,buzzos-shell/target/release/buzz-dm:/usr/sbin/buzz-dm,buzzos-shell/target/release/notify-send:/usr/bin/notify-send,buzzos-shell/target/release/buzz-admin:/usr/bin/buzz-admin,buzzos-gui/desktop/applications/buzz-trash.desktop:/usr/share/applications/buzz-trash.desktop,buzzos-gui/desktop/buzz-session:/usr/bin/buzz-session
for b in $B; do I+=,$R/$b:/usr/bin/$b; done
I+=,buzzos-gui/desktop/applications/buzz-terminal.desktop:/usr/share/applications/buzz-terminal.desktop,buzzos-gui/desktop/applications/buzz-edit.desktop:/usr/share/applications/buzz-edit.desktop,buzzos-gui/desktop/applications/bedit.desktop:/usr/share/applications/bedit.desktop,buzzos-gui/desktop/applications/buzz-photos.desktop:/usr/share/applications/buzz-photos.desktop,buzzos-gui/desktop/applications/buzz-music.desktop:/usr/share/applications/buzz-music.desktop,buzzos-gui/desktop/applications/buzz-video.desktop:/usr/share/applications/buzz-video.desktop,buzzos-gui/desktop/xdg-open:/usr/bin/xdg-open
M=buzzos/target/x86_64-unknown-linux-musl/release; (cd buzzos && cargo build --release -p badmin -p bpm 2>&1 | grep -E '^error' -A9)
I+=,$M/badmin:/usr/bin/badmin,$M/bpm:/usr/bin/bpm
BUZZ_INJECT=$I BUZZ_W=$P python3 scripts/test-qemu.py inject || exit 1
for t in "${T[@]}"; do
  ( w=$PWD/iso/test-par/ui-$t; mkdir -p $w; rm -f $w/*.png $w/disk.qcow2; qemu-img create -q -f qcow2 -F qcow2 -b $P/disk.qcow2 $w/disk.qcow2
    # el motor de vídeo, que en el sistema real llega como dependencia
    if [ $t = videos ]; then rm -rf $w/pk; mkdir $w/pk; for n in libogg libvorbis opus lame x264 dav1d libvpx libass fribidi harfbuzz ffmpeg libplacebo mpv; do cp "$(ls -v /mnt/lfs-pi5/var/lib/bpm/repo/core/$n-[0-9]*.bpk | tail -1)" $w/pk/; done; export BUZZ_PKGS="$(ls $w/pk)"; fi
    BUZZ_DEV=1 BUZZ_MEM=3072 BUZZ_W=$w timeout 420 python3 scripts/test-qemu.py $t > logs/ui-$t.out 2>&1; echo "$t rc=$? $(tail -1 logs/ui-$t.out)"; rm -f $w/disk.qcow2 $w/*.ppm ) &
done; wait
