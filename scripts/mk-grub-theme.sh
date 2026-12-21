#!/bin/bash
# Tema de GRUB de BuzzOS (arranque BIOS): mismo aspecto que buzzboot. Se genera en el anfitrión
# (necesita grub-mkfont e ImageMagick) en /root/lfs-pi5/buzzboot/grub-theme.
set -e
OUT=${1:-/root/lfs-pi5/buzzboot/grub-theme}
FONTS=/root/lfs-pi5/buzzos-gui/assets/fonts
SPLASH=/root/lfs-pi5/buzzos-shell/target/release/buzz-splash
rm -rf $OUT; mkdir -p $OUT/icons
# fuentes (Inter, licencia OFL)
for sz in 14 20 32; do grub-mkfont -n Inter -s $sz -o $OUT/inter-$sz.pf2 $FONTS/Inter-Regular.ttf; done
# fondo: degradado azul de buzzboot (GRUB lo escala a la resolución de la pantalla)
convert -size 1920x1080 gradient:'#0d3b6e'-'#082a52' -depth 8 PNG24:$OUT/background.png
# selección: fondo blanco translúcido con borde blanco, en nueve piezas (bordes de 6 px)
convert -size 48x48 xc:none -fill 'rgba(255,255,255,0.14)' -stroke white -strokewidth 2 \
        -draw 'roundrectangle 1,1 46,46 4,4' $OUT/sel.png
crop() { convert $OUT/sel.png -crop $1 +repage PNG32:$OUT/select_$2.png; }
crop 6x6+0+0 nw; crop 36x6+6+0 n; crop 6x6+42+0 ne
crop 6x36+0+6 w; crop 36x36+6+6 c; crop 6x36+42+6 e
crop 6x6+0+42 sw; crop 36x6+6+42 s; crop 6x6+42+42 se
rm $OUT/sel.png
# icono de las entradas: el logo sobre una baldosa redondeada (como en buzzboot)
$SPLASH --logo $OUT/logo.png 34
convert -size 46x46 xc:none -fill 'rgba(255,255,255,0.12)' -draw 'roundrectangle 0,0 45,45 5,5' \
        $OUT/logo.png -gravity center -composite PNG32:$OUT/icons/buzzos.png
convert -size 46x46 xc:none -fill 'rgba(255,255,255,0.12)' -draw 'roundrectangle 0,0 45,45 5,5' \
        -stroke white -strokewidth 2.5 -fill none -draw 'path "M 23,13 L 23,23"' -draw 'arc 13,15 33,35 -60,240' \
        PNG32:$OUT/icons/power.png
cp $OUT/icons/buzzos.png $OUT/icons/recovery.png
rm $OUT/logo.png
cat > $OUT/theme.txt <<'EOT'
# Tema de GRUB de BuzzOS: mismo aspecto que buzzboot (el gestor de arranque UEFI)
title-text: ""
desktop-image: "background.png"
desktop-color: "#0b3361"
terminal-font: "Inter Regular 14"
terminal-box: "select_*.png"

+ label {
    left = 9% top = 9% width = 80% height = 48
    text = "Elegir un sistema operativo"
    font = "Inter Regular 32" color = "#ffffff"
}
+ boot_menu {
    left = 8% top = 20% width = 84% height = 62%
    item_font = "Inter Regular 20" item_color = "#ffffff"
    selected_item_font = "Inter Regular 20" selected_item_color = "#ffffff"
    icon_width = 46 icon_height = 46 item_icon_space = 22
    item_height = 62 item_padding = 8 item_spacing = 12
    selected_item_pixmap_style = "select_*.png"
    scrollbar = false
}
+ label {
    id = "__timeout__"
    left = 9% top = 86% width = 70% height = 22
    text = "BuzzOS se iniciará automáticamente en %d s"
    font = "Inter Regular 14" color = "#b4c6dc"
}
+ label {
    left = 9% top = 92% width = 84% height = 22
    text = "↑↓ para elegir · Intro para continuar · e para editar · c para la consola"
    font = "Inter Regular 14" color = "#8fa6c4"
}
EOT
ls $OUT $OUT/icons
