# controladores Vulkan y OpenGL de Intel con el chip simulado (hsw = el del HP)
R=/root/lfs-pi5/build-mesa/mesaroot; cp "$(dirname "$0")"/{prueba-vulkan.c,prueba.comp,prueba-gles.c} $R/b/
unshare -m sh -c "mount -t proc proc $R/proc; mount -t tmpfs tmpfs $R/dev; mknod -m666 $R/dev/null c 1 3; mknod -m666 $R/dev/zero c 1 5; mknod -m666 $R/dev/urandom c 1 9; exec chroot $R /usr/bin/env -i PATH=/usr/bin:/usr/sbin /bin/bash -c '
rm -rf /newmesa; mkdir /newmesa; tar --zstd -xpf /out/mesa-*.bpk -C /newmesa; L=/newmesa/usr/lib; cd /b
gcc -I/newmesa/usr/include -o t prueba-gles.c -L\$L -lEGL -lGLESv2 -lgbm; gcc -o tv prueba-vulkan.c -lvulkan; glslangValidator -V prueba.comp -o p.spv >/dev/null
for i in /newmesa/usr/share/vulkan/icd.d/*; do sed -i \"s#/usr/lib/#/newmesa/usr/lib/#\" \$i; done; export LD_LIBRARY_PATH=\$L GBM_BACKENDS_PATH=\$L/gbm VK_DRIVER_FILES=\$(ls /newmesa/usr/share/vulkan/icd.d/intel* | paste -sd:)
for p in hsw bdw skl tgl; do echo \"== \$p\"; export INTEL_STUB_GPU_PLATFORM=\$p; LD_PRELOAD=\$(find /b/o-shim -name libintel_noop_drm_shim.so) timeout 20 ./t 2>&1 | tail -2; LD_PRELOAD=\$(find /b/o-shim -name libintel_noop_drm_shim.so) timeout 20 ./tv p.spv 2>&1 | tail -3; done'"
