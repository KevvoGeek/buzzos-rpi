#!/bin/bash
# Desarrollo: prueba del escritorio remoto con los binarios recién compilados (sin rehacer la ISO)
G=/root/lfs-pi5/buzzos-gui; R=/root/lfs-pi5/buzzos-rdp/target/x86_64-unknown-linux-gnu/release; A=$G/desktop/applications
exec /root/lfs-pi5/scripts/dev-test.sh rdp $R/buzz-rdp:/usr/bin/buzz-rdp $R/buzz-rdpd:/usr/bin/buzz-rdpd $R/buzz-rdp-session:/usr/bin/buzz-rdp-session \
  /root/lfs-pi5/buzzos-shell/target/release/buzz-shell:/usr/bin/buzz-shell $G/target-buzzos/x86_64-unknown-linux-gnu/release/buzz-settings:/usr/bin/buzz-settings \
  $G/desktop/buzz-session:/usr/bin/buzz-session $A/buzz-rdp.desktop:/usr/share/applications/buzz-rdp.desktop $A/buzz-rdp-session.desktop:/usr/share/applications/buzz-rdp-session.desktop
