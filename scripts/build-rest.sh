#!/bin/bash
# Continúa tras el toolchain: cap. 7.2 → chroot (7, 8) → config (9-11) → BuzzOS → ISO
set -e
LFS=/mnt/lfs-pi5; S=/root/lfs-pi5/scripts
grep -q STAGE1_OK /root/lfs-pi5/logs/stage1.out || { echo "el toolchain (stage1) no terminó"; exit 1; }
cp $S/*.sh $S/kernel-buzzos.config $LFS/buildsys/; cp /root/lfs-pi5/book/pages.txt $LFS/buildsys/
rm -rf $LFS/buildsys/cmds; cp -r /root/lfs-pi5/book/cmds $LFS/buildsys/
if [ ! -f $LFS/logs/ch7-owner.done ]; then   # 7.2
  chown --from lfspi -R root:root $LFS/{usr,var,etc,tools,lib64}
  chown -R root:root $LFS/{sources,buildsys,logs}
  touch $LFS/logs/ch7-owner.done
fi
$S/chroot-mount.sh
trap '$S/chroot-umount.sh' EXIT
echo "=== STAGE 2 (cap. 7-8) $(date +%T)"; $S/chroot-run.sh /buildsys/stage2-chroot.sh
echo "=== STAGE 3 (cap. 9-11) $(date +%T)"; $S/chroot-run.sh /buildsys/stage3-config.sh
echo "=== STAGE 4 (BuzzOS) $(date +%T)"; $S/stage4-buzzos.sh
$S/chroot-umount.sh
echo "=== ISO $(date +%T)"; $S/build-iso.sh
echo "BUILD_ALL_OK $(date +%T)"
