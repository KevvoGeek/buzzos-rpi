# /etc/profile.d/buzz-firstboot.sh — primer arranque de la Raspberry Pi sin pantalla gráfica (o por el puerto serie):
# el asistente en texto. Con pantalla, el asistente gráfico lo abre buzz-session.
if [ -e /etc/buzzos-firstboot ] && [ "$(id -u)" = 0 ] && { ! ls /dev/dri/card* >/dev/null 2>&1 || [ "$(tty)" != /dev/tty1 ]; }; then
  binstall --firstboot
fi
