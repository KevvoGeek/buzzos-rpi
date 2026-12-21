# Plan: paquetes populares (consola + multimedia) — pendiente

Decisión del usuario: «Consola + multimedia»; básicos preinstalados en la ISO
(git, curl, wget, nano, htop, sudo, openssh, wpa_supplicant/iw, zip/unzip, ca-certificates);
el resto solo en el repo (tmux, rsync, jq, tree, ffmpeg, mpv…).

## Hallazgos
- No hay certificados raíz (/etc/ssl/certs vacío): HTTPS falla (python, futuros curl/git, bpm https).
  → paquete `ca-certificates` con https://curl.se/ca/cacert.pem en /etc/ssl/certs/ca-certificates.crt
    + enlace /etc/ssl/cert.pem (+ `openssl rehash` en post_install).
- Ya en la base: vim, python3 (+jinja2, markupsafe), perl, pcre2, expat, readline, ncursesw, openssl, iproute2 (/usr/sbin/ip).
- No hay PAM ni dbus: sudo sin PAM (sudoers.d: %wheel ALL=(ALL) ALL); wpa_supplicant sin CONFIG_CTRL_IFACE_DBUS*.
- WiFi: el kernel no tiene drivers (falta CONFIG_IWLWIFI/IWLMVM, rtw88/89, mt76, ath) ni firmware
  → añadir módulos a scripts/kernel-buzzos.config + paquete de firmware (subconjunto de linux-firmware).
- unzip: no está en BLFS svn → libarchive (bsdunzip, `ln -s bsdunzip /usr/bin/unzip`).
- curl/wget: --without-libpsl para evitar libpsl/libidn2/libunistring.
- sshd y wpa necesitan scripts SysV propios para bsvc (no activados por defecto).
- mpv: BLFS pide PulseAudio; usar solo ALSA (-Dpulse=disabled, -Dx11=disabled, wayland+egl).
  libplacebo necesita Glad-2.0.8 (módulo python) ; -Dvulkan=disabled si no hay glslang/vulkan.
- harfbuzz: -Dglib=disabled -Dgraphite2=disabled. ffmpeg: solo libs que construyamos
  (mp3lame, opus, vorbis, vpx, x264, dav1d, freetype, libass, openssl) + parche chromium_method.

## Fuentes (BLFS svn, diciembre 2026)
- curl                 https://curl.se/download/curl-8.24.0.tar.xz
- iw                   https://www.kernel.org/pub/software/network/iw/iw-6.17.tar.xz
- libevent             https://github.com/libevent/libevent/releases/download/release-2.1.13-stable/libevent-2.1.13-stable.tar.gz
- libnl                https://github.com/thom311/libnl/releases/download/libnl3_12_0/libnl-3.12.0.tar.gz
- libpsl               https://github.com/rockdaboot/libpsl/releases/download/0.23.3/libpsl-0.23.3.tar.gz
- rsync                https://www.samba.org/ftp/rsync/src/rsync-3.5.2.tar.gz
- wget                 https://ftpmirror.gnu.org/wget/wget-1.25.0.tar.gz
- wpa_supplicant       https://w1.fi/releases/wpa_supplicant-2.12.2.tar.gz
- fribidi              https://github.com/fribidi/fribidi/releases/download/v1.0.18/fribidi-1.0.18.tar.xz
- git                  https://www.kernel.org/pub/software/scm/git/git-2.56.1.tar.xz
- harfbuzz             https://github.com/harfbuzz/harfbuzz/releases/download/15.2.0/harfbuzz-15.2.0.tar.xz
- libarchive           https://github.com/libarchive/libarchive/releases/download/v3.8.11/libarchive-3.8.11.tar.xz
- libidn2              https://ftpmirror.gnu.org/libidn/libidn2-2.3.8.tar.gz
- libunistring         https://ftpmirror.gnu.org/libunistring/libunistring-1.5.tar.xz
- nasm                 https://www.nasm.us/pub/nasm/releasebuilds/3.02/nasm-3.02.tar.xz
- tree                 https://gitlab.com/OldManProgrammer/unix-tree/-/archive/2.3.2/unix-tree-2.3.2.tar.bz2
- zip                  https://downloads.sourceforge.net/infozip/zip30.tar.gz
- alsa-lib             https://www.alsa-project.org/files/pub/lib/alsa-lib-1.2.16.1.tar.bz2
- alsa-utils           https://www.alsa-project.org/files/pub/utils/alsa-utils-1.2.16.tar.bz2
- dav1d                https://code.videolan.org/videolan/dav1d/-/archive/1.5.5/dav1d-1.5.5.tar.gz
- ffmpeg               https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz
- lame                 https://downloads.sourceforge.net/lame/lame-3.100.tar.gz
- libass               https://github.com/libass/libass/releases/download/0.17.5/libass-0.17.5.tar.xz
- libogg               https://downloads.xiph.org/releases/ogg/libogg-1.3.6.tar.xz
- libplacebo           https://github.com/haasn/libplacebo/archive/v7.387.0/libplacebo-7.387.0.tar.gz
- libvorbis            https://downloads.xiph.org/releases/vorbis/libvorbis-1.3.7.tar.xz
- libvpx               https://github.com/webmproject/libvpx/archive/v1.17.0/libvpx-1.17.0.tar.gz
- mpv                  https://github.com/mpv-player/mpv/archive/v0.42.0/mpv-0.42.0.tar.gz
- opus                 https://downloads.xiph.org/releases/opus/opus-1.6.1.tar.gz
- x264                 https://anduin.linuxfromscratch.org/BLFS/x264/x264-20250815.tar.xz
- nano                 https://www.nano-editor.org/dist/v9/nano-9.3.tar.xz
- openssh              https://ftp.openbsd.org/pub/OpenBSD/OpenSSH/portable/openssh-10.6p2.tar.gz
- sudo                 https://www.sudo.ws/dist/sudo-1.9.17p2.tar.gz
- tmux https://github.com/tmux/tmux/releases/download/3.8a/tmux-3.8a.tar.gz (dep libevent)
- htop https://github.com/htop-dev/htop/releases/download/3.5.3/htop-3.5.3.tar.xz
- jq   https://github.com/jqlang/jq/releases/download/jq-1.8.2/jq-1.8.2.tar.gz
- extra: alsa-ucm-conf-1.2.16.1, ffmpeg-9.1-chromium_method-1.patch, glad 2.0.8

## Pasos que faltan
1. Descargar fuentes a blfs/sources (sha256.txt, urls.txt) y generar recetas (tools/gen-graphics-recipes.py
   o un gen-popular-recipes.py) + añadirlas a graphics-order.txt en orden de dependencias.
2. Kernel con WiFi + paquete de firmware. 3. Preinstalar los básicos en stage5.
4. Categorías/iconos en la Tienda. 5. Reconstruir ISO y probar (install, boot, curl https, git clone, mpv).
