#!/bin/bash
# Lanzador de Brave en BuzzOS (Wayland, sin D-Bus de sesión ni llavero)
if [ "$(id -u)" = 0 ]; then
  # Chromium no se ejecuta como root con el aislamiento activo, y quitarlo sería inseguro
  msg="Brave no se puede abrir como root. Inicia sesión con un usuario normal."
  [ -t 1 ] && { echo "$msg" >&2; exit 1; }
  exec foot sh -c "echo; echo '  $msg'; echo; echo '  Pulsa Intro para cerrar.'; read x"
fi
export NO_AT_BRIDGE=1 DBUS_SESSION_BUS_ADDRESS=${DBUS_SESSION_BUS_ADDRESS:-disabled:}
# opciones propias, una por línea (las que empiezan por # no cuentan)
F=(); [ ! -r ~/.config/brave-flags.conf ] || mapfile -t F < <(grep -E '^--' ~/.config/brave-flags.conf)
exec /opt/brave.com/brave/brave-browser --ozone-platform=wayland --password-store=basic --no-default-browser-check "${F[@]}" "$@"
