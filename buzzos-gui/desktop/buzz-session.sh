# /etc/profile.d/buzz-session.sh — escritorio automático en tty1 (otras consolas siguen en texto)
# con buzz-dm la sesión ya la abre él (BUZZ_DM); esto queda para inicios de sesión en consola
if [ -z "$BUZZ_DM" ] && [ "$(tty)" = /dev/tty1 ] && [ -z "$WAYLAND_DISPLAY" ] && ls /dev/dri/card* >/dev/null 2>&1 && [ ! -e "$HOME/.no-desktop" ] \
   && [ -x /usr/bin/buzz-session ]; then
  if [ "$(id -u)" != 0 ] && ! id -nG | tr ' ' '\n' | grep -qx video; then
    echo "No se puede abrir el escritorio: tu usuario ($(id -un)) no está en el grupo «video»."
    echo "Arréglalo como root con:  usermod -aG video,input,audio $(id -un)   y vuelve a entrar."
  else
  echo "Iniciando el escritorio BuzzOS… (crea ~/.no-desktop para quedarte en la consola)"
  buzz-session || { echo "El escritorio no pudo iniciarse; mira \$XDG_RUNTIME_DIR/buzz-shell.log"; sleep 3; }
  fi
fi
