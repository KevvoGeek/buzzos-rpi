#!/bin/bash
# Compila nvdriver (módulo de NVIDIA en Rust, PR #897 para la Tesla P4) para el kernel del árbol /mnt/lfs-pi5/sources/kbuild y crea su paquete.
# Hay que repetirlo con cada kernel nuevo. Compila sin red ni privilegios. OUT=carpeta (por defecto, repo/next)
set -e; cd /root/lfs-pi5; L=/mnt/lfs-pi5; K=$(cat $L/sources/kbuild/include/config/kernel.release); V=0.4.0.897.2-${K##*buzzos}; W=$L/build-nv; P=$(mktemp -d); N=buzzos/recipes/nvdriver
echo "10a8f0bc7f5e6d57191c2a25e51a49377eac9b1f9ad0ad0d99c7152a9f59f41c  nvdriver-src/p897.tar.gz" | sha256sum -c --quiet
rm -rf $W/src; mkdir -p $W/src $W/rust; tar -xzf nvdriver-src/p897.tar.gz -C $W/src --strip-components=1 --no-same-owner; chown -R 65534:65534 $W/src
sed "s/7\.3\.8-buzzos[0-9]*/$K/" logs/nv-build.sh > logs/nv-build-k.sh; bash logs/nv-build-k.sh modules > logs/nv-build.log || { grep -E 'error|Error' logs/nv-build.log | head; exit 1; }
install -Dm644 $W/src/kernel-open/nvidia_rs.ko $P/usr/lib/modules/$K/extra/nvidia_rs.ko; strip --strip-debug $P/usr/lib/modules/$K/extra/nvidia_rs.ko
modinfo $P/usr/lib/modules/$K/extra/nvidia_rs.ko | grep -q "^vermagic: *$K " || { echo "el módulo no es para $K"; exit 1; }
# firmware libre de redistribuir (linux-firmware), con sus sumas comprobadas
mkdir -p $P/usr/lib/firmware; sh nvdriver-src/p4/tools/stage_gp104_firmware.sh /lib/firmware/nvidia/gp104 $P/usr/lib/firmware >/dev/null
install -Dm755 $W/src/tools/bind_dev_nodes.sh $P/usr/lib/nvdriver/bind_dev_nodes.sh; install -m644 $W/src/tools/extract_gv100_firmware.py $P/usr/lib/nvdriver/
install -m755 $N/firmware.sh $N/vigila $P/usr/lib/nvdriver/; install -d $P/etc/nvdriver; printf "# Vigilante de temperatura (grados y segundos)\nAVISO=85\nLIMITE=90\nCADA=5\n" > $P/etc/nvdriver/vigila.conf; install -Dm755 $N/nvdriver.init $P/etc/rc.d/init.d/nvdriver
install -d $P/etc/modprobe.d; printf '# nvdriver: sin desbloqueos ni cambios de frecuencia; el análisis de rendimiento, solo para root\nblacklist nouveau\noptions nvidia_rs unpriv_profiling=0 unlock_nvenc_sessions=0 gpu_desktop_boost=0\n' > $P/etc/modprobe.d/nvdriver.conf
install -d $P/usr/share/licenses/nvdriver; cp -r $W/src/LICENSE $W/src/NOTICE.txt $P/usr/share/licenses/nvdriver/
sed "s/7\.3\.8-buzzos5/$K/" $N/nvdriver.install > $W/install; chown -R root:root $P
buzzos/target/x86_64-unknown-linux-musl/release/bpm pack $P --name nvdriver --version $V --description "Driver de NVIDIA en Rust (CUDA; incluye Tesla P4)" --depends buzzos-base --depends nvidia-cuda --backup etc/nvdriver/vigila.conf --script $W/install -o ${OUT:-$L/var/lib/bpm/repo/next}
rm -rf $P; echo NVDRIVER_OK $K
