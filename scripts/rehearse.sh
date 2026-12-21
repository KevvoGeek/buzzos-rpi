#!/bin/bash
# Ensayo completo de lo que se va a publicar: actualizar un equipo con la versión publicada y pasarle todas las pruebas. Deja el resultado en logs/rehearse.out
cd /root/lfs-pi5; export BUZZ_MEM=3072; P=$PWD/iso/test-par; w=$P/release; mkdir -p $w $P/limpiar; rm -f $w/disk.qcow2 $w/*.png $P/actualizado.qcow2 $P/limpiar/disk.qcow2
qemu-img create -q -f qcow2 -F qcow2 -b $PWD/iso/test/disk.qcow2 $w/disk.qcow2
BUZZ_W=$w timeout 600 python3 scripts/test-qemu.py release > logs/test-release.out 2>&1 || { tail -1 logs/test-release.out; echo REHEARSE_FAIL; exit 1; }
tail -1 logs/test-release.out
mv $w/disk.qcow2 $P/actualizado.qcow2; ln $P/actualizado.qcow2 $P/limpiar/disk.qcow2
BUZZ_W=$P/limpiar timeout 200 python3 scripts/test-qemu.py limpiar | tail -1
BUZZ_PREV=$P/publicado.qcow2 BUZZ_BASE=$P/actualizado.qcow2 BUZZ_JOBS=4 scripts/test-all.sh seguridad cortafuegos undo:bios undo:uefi ventanas extras:wordcraft,gridcraft,deckcraft,filezilla,gparted inicio papelera rdp files extras:photocraft,pdfcraft,filmcraft,lightcraft,fontcraft extras:vectorcraft,effectcraft,cadcraft,figcraft \
  extras:designcraft,soundcraft,texturecraft,anicraft,materialcraft medios videos escritorio notify editor menus taskbar terminal shortcuts sound features dm archive actions boot-uefi boot-bios packages brave superkey ctxmenu upgrade
# el último ensayo bueno pasa a ser «publicado» a mano, después de publicar: mv actualizado.qcow2 publicado.qcow2
echo REHEARSE_DONE
