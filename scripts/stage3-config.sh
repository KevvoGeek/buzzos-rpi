#!/bin/bash
# Capítulos 9-11 adaptados a BuzzOS (dentro del chroot)
set -e
LOGS=/logs; SRC=/sources
step() { local s=$1; shift; [ -f $LOGS/$s.done ] && { echo "skip $s"; return; }
  echo ">>> $s $(date +%T)"
  # la subshell NO puede ir en una lista con «||»: ahí bash desactiva set -e y un fallo (p. ej. compilar el kernel) pasaría inadvertido
  local rc=0; set +e; ( set -ex; "$@" ) > $LOGS/$s.log 2>&1; rc=$?; set -e
  [ $rc = 0 ] || { echo "!!! FALLÓ $s (ver $LOGS/$s.log)"; exit 1; }; touch $LOGS/$s.done; }

bootscripts() { # 9.2
  cd $SRC; rm -rf lfs-bootscripts-20250827; tar -xf lfs-bootscripts-20250827.tar.xz
  cd lfs-bootscripts-20250827; make install; cd ..; rm -rf lfs-bootscripts-20250827
}

sysconfig() { # 9.4 - 9.9 y 11.1
  sed -e '/^AlternativeNamesPolicy/s/=.*$/=/' /usr/lib/udev/network/99-default.link > /etc/udev/network/99-default.link

  cat > /etc/inittab << "EOT"
# Begin /etc/inittab (BuzzOS)
id:3:initdefault:
si::sysinit:/etc/rc.d/init.d/rc S
l0:0:wait:/etc/rc.d/init.d/rc 0
l1:S1:wait:/etc/rc.d/init.d/rc 1
l2:2:wait:/etc/rc.d/init.d/rc 2
l3:3:wait:/etc/rc.d/init.d/rc 3
l4:4:wait:/etc/rc.d/init.d/rc 4
l5:5:wait:/etc/rc.d/init.d/rc 5
l6:6:wait:/etc/rc.d/init.d/rc 6
ca:12345:ctrlaltdel:/sbin/shutdown -t1 -a -r now
su:S06:once:/sbin/sulogin
s1:1:respawn:/sbin/sulogin
1:2345:respawn:/sbin/agetty --noclear tty1 9600
2:2345:respawn:/sbin/agetty tty2 9600
3:2345:respawn:/sbin/agetty tty3 9600
4:2345:respawn:/sbin/agetty tty4 9600
5:2345:respawn:/sbin/agetty tty5 9600
6:2345:respawn:/sbin/agetty tty6 9600
S0:2345:respawn:/sbin/agetty -L 115200 ttyS0 vt100
# End /etc/inittab
EOT
  cat > /etc/sysconfig/clock << "EOT"
UTC=1
CLOCKPARAMS=
EOT
  cat > /etc/sysconfig/console << "EOT"
UNICODE="1"
KEYMAP="es"
EOT
  # red: DHCP en todas las interfaces cableadas (el servicio dhcpcd lo provee el paquete bpm)
  cat > /etc/resolv.conf << "EOT"
# lo gestiona dhcpcd
nameserver 1.1.1.1
nameserver 9.9.9.9
EOT
  echo buzzos > /etc/hostname
  cat > /etc/hosts << "EOT"
127.0.0.1 localhost.localdomain localhost
127.0.1.1 buzzos.localdomain buzzos
::1       localhost ip6-localhost ip6-loopback
ff02::1   ip6-allnodes
ff02::2   ip6-allrouters
EOT
  # 9.7 locale + perfil BuzzOS
  echo "LANG=es_ES.UTF-8" > /etc/locale.conf
  cat > /etc/profile << "EOT"
# /etc/profile — BuzzOS
for i in $(locale); do unset ${i%=*}; done
[ -r /etc/locale.conf ] && . /etc/locale.conf
if [[ "$TERM" = linux ]] && [[ "$LANG" != *UTF-8* ]]; then LANG=C.UTF-8; fi
export LANG
export PATH=/usr/local/bin:/usr/bin:/usr/local/sbin:/usr/sbin
export EDITOR=bedit PAGER=less
for f in /etc/profile.d/*.sh; do [ -r "$f" ] && . "$f"; done; unset f
EOT
  mkdir -p /etc/profile.d
  cat > /etc/profile.d/buzzos.sh << "EOT"
if [ -n "$BASH_VERSION" ]; then
  PS1='\[\e[1;33m\]\u@\h\[\e[0m\]:\[\e[1;34m\]\w\[\e[0m\]\$ '
  alias ls='ls --color=auto' ll='ls -lh --color=auto' grep='grep --color=auto'
fi
EOT
  cat > /etc/bashrc << "EOT"
[ -r /etc/profile.d/buzzos.sh ] && . /etc/profile.d/buzzos.sh
EOT
  mkdir -p /etc/skel
  echo '[ -r /etc/bashrc ] && . /etc/bashrc' > /etc/skel/.bashrc
  echo '[ -r ~/.bashrc ] && . ~/.bashrc' > /etc/skel/.bash_profile
  cp /etc/skel/.bash{rc,_profile} /root/
  cat > /etc/bshrc << "EOT"
alias ll='ls -lh --color=auto'
alias ls='ls --color=auto'
EOT
  bash /buildsys/cmds/chapter09/inputrc.sh
  cat > /etc/shells << "EOT"
/bin/sh
/bin/bash
/usr/bin/bash
/usr/bin/bsh
EOT
  # 10.2 fstab genérico (binstall lo reescribe con los UUID reales)
  cat > /etc/fstab << "EOT"
# file system  mount-point    type     options             dump  fsck
proc           /proc          proc     nosuid,noexec,nodev 0     0
sysfs          /sys           sysfs    nosuid,noexec,nodev 0     0
devpts         /dev/pts       devpts   gid=5,mode=620      0     0
tmpfs          /run           tmpfs    defaults            0     0
devtmpfs       /dev           devtmpfs mode=0755,nosuid    0     0
tmpfs          /dev/shm       tmpfs    nosuid,nodev        0     0
cgroup2        /sys/fs/cgroup cgroup2  nosuid,noexec,nodev 0     0
EOT
  # 11.1 identidad de la distribución
  echo "BuzzOS 0.1 (LFS r13.1-49)" > /etc/buzzos-release
  echo r13.1-49 > /etc/lfs-release
  cat > /etc/lsb-release << "EOT"
DISTRIB_ID="BuzzOS"
DISTRIB_RELEASE="0.1"
DISTRIB_CODENAME="colmena"
DISTRIB_DESCRIPTION="BuzzOS 0.1"
EOT
  cat > /etc/os-release << "EOT"
NAME="BuzzOS"
VERSION="0.1 (colmena)"
ID=buzzos
ID_LIKE=lfs
PRETTY_NAME="BuzzOS 0.1 (colmena) para Raspberry Pi 5"
VARIANT="Raspberry Pi 5"
VARIANT_ID=rpi5
VERSION_CODENAME="colmena"
ANSI_COLOR="1;33"
BUILD_ID="lfs-r13.1-49"
EOT
  cat > /etc/issue << "EOT"

  \e[1;33m▄▄▄ BuzzOS 0.1\e[0m  (\l)  \n

EOT
}

kernel() { # 10.3 en la Raspberry Pi el kernel es el paquete linux-rpi (scripts/build-kernel-pi.sh, compilado en el PC)
  install -v -m755 -d /etc/modprobe.d
}

step ch9-bootscripts bootscripts
step ch9-sysconfig sysconfig
step ch10-kernel kernel
echo STAGE3_OK
