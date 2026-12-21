set -e
export PATH=/usr/bin:/usr/sbin HOME=/root LC_ALL=C.UTF-8; J=${J:-6}
do_() { [ -f /b/$1.ok ] && return; echo ">>> $1 $(date +%T)"; ( set -e; $1 ) > /b/$1.log 2>&1 || { echo "!!! $1"; grep -n 'error\|ERROR' /b/$1.log | head; tail -15 /b/$1.log; exit 1; }; touch /b/$1.ok; }
clc() { cd /b/mesa-src; rm -rf /b/o-clc; meson setup /b/o-clc --prefix=/usr --buildtype=release -D platforms= -D gallium-drivers=crocus,iris -D vulkan-drivers= -D glx=disabled -D egl=disabled -D gbm=disabled -D opengl=true -D gles1=disabled -D gles2=disabled -D llvm=enabled -D shared-llvm=enabled -D valgrind=disabled -D libunwind=disabled -D video-codecs= -D mesa-clc=enabled -D install-mesa-clc=true -D precomp-compiler=enabled -D install-precomp-compiler=true
  ninja -j$J -C /b/o-clc src/compiler/clc/mesa_clc src/compiler/spirv/vtn_bindgen2; install -m755 /b/o-clc/src/compiler/clc/mesa_clc /b/o-clc/src/compiler/spirv/vtn_bindgen2 /usr/bin/; }
xp() { bpm install -y /xp/*.bpk; }
pk() { cd /b; bpm build /b/rec/$1 -o /out --keep "${@:2}"; }
loader() { pk vulkan-loader --install; }
mesa() { pk mesa; }
vktools() { pk vulkan-tools; }
shim() { W=/var/tmp/bpm-build/mesa/src/mesa-26.2.7; cd $W; rm -rf /b/o-shim; meson setup /b/o-shim --prefix=/shim --buildtype=release -D platforms= -D gallium-drivers=crocus -D vulkan-drivers= -D glx=disabled -D egl=enabled -D gbm=enabled -D gles1=disabled -D llvm=disabled -D valgrind=disabled -D libunwind=disabled -D video-codecs= -D mesa-clc=system -D precomp-compiler=system -D tools=drm-shim,intel
  ninja -j$J -C /b/o-shim; }
do_ xp; do_ loader; do_ vktools; do_ clc; do_ mesa; do_ shim; ls -la /out; find /b/o-shim -name '*shim*.so'; echo MESA_OK $(date +%T)
