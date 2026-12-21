#!/bin/bash
# Capítulos 7 (7.5 en adelante) y 8: se ejecuta DENTRO del chroot
set -e
export SCRIPTS=/buildsys/cmds/ LOGS=/logs SRC=/sources
P=/buildsys/pkg.sh
run() { # pasos sin tarball
  local s=$1 stamp=$LOGS/$(echo $1 | tr / _).done; [ -f $stamp ] && return 0
  echo ">>> $s $(date +%T)"; (cd /tmp; bash ${2:--e} -x $SCRIPTS/$s) > $LOGS/$(echo $s | tr / _).log 2>&1 \
    || { echo "!!! FALLÓ $s"; exit 1; }; touch $stamp; }
if [ ! -f $LOGS/ch7.done ]; then
  run chapter07/creatingdirs.sh
  sed '/^exec /d' $SCRIPTS/chapter07/createfiles.sh > $SCRIPTS/chapter07/createfiles.auto.sh
  run chapter07/createfiles.auto.sh
  for p in gettext bison perl zlib mpdecimal Python texinfo util-linux; do $P $p- chapter07/$p.sh; done
  rm -rf /usr/share/{info,man,doc}/*; find /usr/{lib,libexec} -name \*.la -delete; rm -rf /tools
  touch $LOGS/ch7.done
fi
declare -A TAR=( [tcl]=tcl9.0.4-src [expect]=expect5 [libelf]=elfutils- [udev]=systemd-2 [flit-core]=flit_core
  [sqlite]=sqlite-autoconf [gcc]=gcc-1 [binutils]=binutils-2 [perl]=perl-5 [mpc]=mpc-1 [Python]=Python-3 )
for page in $(grep '^chapter08/' /buildsys/pages.txt | sed 's#chapter08/##;s#\.html##'); do
  case $page in introduction|pkgmgt|aboutdebug) continue;;
    stripping|cleanup) run chapter08/$page.auto.sh +e; continue;; esac
  $P ${TAR[$page]:-$page-} chapter08/$page.auto.sh
done
echo STAGE2_OK
