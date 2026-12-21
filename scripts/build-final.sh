#!/bin/bash
# Tras build-rest.sh: escritorio (stage 5) y regeneración de la ISO
set -e
S=/root/lfs-pi5/scripts
grep -q BUILD_ALL_OK /root/lfs-pi5/logs/build-rest.out || { echo "build-rest.sh no terminó"; exit 1; }
echo "=== STAGE 5 (escritorio) $(date +%T)"; $S/stage5-desktop.sh
echo "=== ISO $(date +%T)"; $S/build-iso.sh
echo "BUILD_FINAL_OK $(date +%T)"
