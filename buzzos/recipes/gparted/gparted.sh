#!/bin/bash
# GParted necesita ser administrador: el escritorio pregunta «Sí» o «No» (buzz-admin)
if [ "$(id -u)" != 0 ]; then
  if [ "$1" != --terminal ]; then
    buzz-admin "$0" "$@"; rc=$?
    case $rc in 3|127) ;; *) exit $rc ;; esac
    # sin un escritorio que pueda preguntar (p. ej. recién actualizado y sin reiniciar), se pide con sudo:
    # en la terminal desde la que se abrió o, si no la hay, en una pequeña
    case "$(tty)" in /dev/pts/*) ;; *) exec foot --app-id=gparted --title=GParted -W 70x8 "$0" --terminal "$@" ;; esac
  else shift; fi
  echo; echo "  GParted puede modificar los discos y necesita permisos de administrador."; echo
  case "$WAYLAND_DISPLAY" in /*) w=$WAYLAND_DISPLAY;; *) w=$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY;; esac
  sudo env WAYLAND_DISPLAY="$w" LANG="$LANG" "$0" "$@"; rc=$?
  [ $rc = 0 ] || read -rp "  Pulsa Intro para cerrar."
  exit $rc
fi
install -d -m700 /run/gparted
export XDG_RUNTIME_DIR=/run/gparted NO_AT_BRIDGE=1 GDK_BACKEND=wayland
exec /usr/sbin/gparted-root "$@"
