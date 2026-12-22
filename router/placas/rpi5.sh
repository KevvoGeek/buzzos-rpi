# Raspberry Pi 5: lo que cambia de una placa a otra al hacer la imagen del router (lo lee scripts/mk-router-img.sh)
PLACA_NOMBRE="Raspberry Pi 5"; KERNEL=linux-rpi; PLACA_PAQUETES="linux-rpi buzzos-pi linux-firmware-wifi"
INICIO=4; ARRANQUE=512            # MiB: hueco del principio y partición FAT /boot
# el Wi-Fi de la Pi 5 es un Broadcom (brcmfmac); el resto, para adaptadores USB
arranque() { # raíz, PARTUUID del disco, archivo de la imagen
  sed -i '/^dtoverlay=vc4-kms-v3d/!{/^dtparam=audio/d;/^# audio/d}; s/^# gráficos.*/# pantalla HDMI, para ver cómo entrar/' $1/boot/config.txt
  grep -q '^dtparam=pciex1' $1/boot/config.txt || printf '# PCIe externo (HAT de red o NVMe)\n[all]\ndtparam=pciex1\n' >> $1/boot/config.txt
  echo "console=serial0,115200 console=tty1 root=PARTUUID=$2-02 rootfstype=ext4 rootwait fsck.repair=yes net.ifnames=0 loglevel=3 consoleblank=600" > $1/boot/cmdline.txt
}
