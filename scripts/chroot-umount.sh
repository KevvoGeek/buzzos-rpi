#!/bin/bash
LFS=/mnt/lfs-pi5
mountpoint -q $LFS/dev/shm && umount $LFS/dev/shm
for m in dev/pts sys proc run dev; do mountpoint -q $LFS/$m && umount $LFS/$m; done; true
