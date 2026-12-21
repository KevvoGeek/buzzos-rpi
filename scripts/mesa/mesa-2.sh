# mesa, vulkan-loader y vulkan-tools en la raíz que prepara mesa-deps.sh; los paquetes quedan en build-mesa/mesaroot/out
set -e; cd /root/lfs-pi5; S=$PWD/build-mesa; R=$S/mesaroot
cp scripts/mesa/mesa-run2.sh $R/b/run2.sh; rm -rf $R/b/rec; mkdir -p $R/b/rec $R/out $R/var/cache/bpm/sources; cp -r buzzos/recipes/{mesa,vulkan-loader,vulkan-tools} $R/b/rec/
cp blfs/sources/mesa-26.2.7.tar.xz $R/var/cache/bpm/sources/; cp buzzos/target/x86_64-unknown-linux-musl/release/bpm $R/usr/bin/bpm; cp /etc/resolv.conf $R/etc/resolv.conf
rm -rf $R/xp; mkdir $R/xp; cp $(ls /mnt/lfs-pi5/var/lib/bpm/repo/{core,next}/xorgproto-*.bpk 2>/dev/null | tail -1) $R/xp/
unshare -m sh -c "mount -t proc proc $R/proc; mount --bind /dev $R/dev; mount -t tmpfs tmpfs $R/run; exec nice -n 10 chroot $R /usr/bin/env -i J=${J:-6} /bin/bash /b/run2.sh"
