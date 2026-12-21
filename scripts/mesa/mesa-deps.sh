# clang, libclc, SPIRV-* y mesa_clc en una raíz aislada: solo herramientas de compilación, nada de esto va en la ISO
set -e
S=/root/lfs-pi5/build-mesa; R=$S/mesaroot; mkdir -p $R
if [ ! -f $R/.copiado ]; then
  tar -C /mnt/lfs-pi5 --one-file-system --exclude=./build-nv --exclude=./sources --exclude=./var/lib/bpm/repo --exclude=./logs --exclude=./boot --exclude=./buildsys --exclude='./usr/lib/modules' --exclude='./dev/*' --exclude='./proc/*' --exclude='./sys/*' --exclude='./run/*' -cf - . | tar -C $R -xpf -
  mkdir -p $R/b; touch $R/.copiado
fi
cp -al $S/llvm-src $R/b/llvm-src 2>/dev/null || true; cp -al $S/mesa-src $R/b/mesa-src 2>/dev/null || true
for f in $S/mesadeps/*.tar.gz; do n=$(basename $f .tar.gz); [ -d $R/b/$n ] || { mkdir $R/b/$n; tar -xf $f -C $R/b/$n --strip-components=1; }; done
cat > $R/b/run.sh <<'EOS'
set -e
export PATH=/usr/bin:/usr/sbin HOME=/root LC_ALL=C.UTF-8; J=${J:-6}
do_() { [ -f /b/$1.ok ] && return; echo ">>> $1 $(date +%T)"; ( set -e; $1 ) > /b/$1.log 2>&1 || { echo "!!! $1"; grep -n 'error\|Error' /b/$1.log | head; tail -15 /b/$1.log; exit 1; }; touch /b/$1.ok; }
cm() { cmake -G Ninja -D CMAKE_BUILD_TYPE=Release -D CMAKE_INSTALL_PREFIX=/usr -D CMAKE_INSTALL_LIBDIR=lib "$@"; }
hdr() { cm -S /b/SPIRV-Headers -B /b/o-hdr; ninja -C /b/o-hdr install; }
tools() { cm -S /b/SPIRV-Tools -B /b/o-tools -D SPIRV-Headers_SOURCE_DIR=/b/SPIRV-Headers -D SPIRV_SKIP_TESTS=ON -D SPIRV_WERROR=OFF -D BUILD_SHARED_LIBS=ON; ninja -j$J -C /b/o-tools install; }
trans() { cm -S /b/SPIRV-LLVM-Translator -B /b/o-trans -D BUILD_SHARED_LIBS=ON -D LLVM_EXTERNAL_SPIRV_HEADERS_SOURCE_DIR=/b/SPIRV-Headers -D LLVM_INCLUDE_TESTS=OFF; ninja -j$J -C /b/o-trans install; }
clang_() { cm -S /b/llvm-src/clang -B /b/o-clang -D LLVM_INCLUDE_TESTS=OFF -D CLANG_INCLUDE_TESTS=OFF -D CLANG_INCLUDE_DOCS=OFF -D LLVM_ENABLE_RTTI=ON -D LLVM_LINK_LLVM_DYLIB=ON -D CLANG_LINK_CLANG_DYLIB=ON -D CLANG_ENABLE_STATIC_ANALYZER=OFF -D LLVM_PARALLEL_LINK_JOBS=2; ninja -j$J -C /b/o-clang install; }
glsl() { cm -S /b/glslang -B /b/o-glsl -D ENABLE_OPT=OFF -D GLSLANG_TESTS=OFF; ninja -j$J -C /b/o-glsl install; }
do_ hdr; do_ tools; do_ glsl; do_ trans; do_ clang_
clang --version | head -1; pkg-config --modversion SPIRV-Tools LLVMSPIRVLib; echo DEPS_OK $(date +%T)
EOS
unshare -m sh -c "mount -t proc proc $R/proc; mount --bind /dev $R/dev; mount -t tmpfs tmpfs $R/run; exec nice -n 15 chroot $R /usr/bin/env -i J=${J:-6} /bin/bash /b/run.sh"
