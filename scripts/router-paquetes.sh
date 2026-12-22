#!/bin/bash
# Compila brouter y hace los paquetes del router: brouter y los complementos rt-*. uso: router-paquetes.sh [carpeta]
# ARCH=x86_64: para el BuzzOS Router de PC (por defecto, router/repo-x86); si no, aarch64 (el repositorio de la Pi)
set -e; . ~/.cargo/env; A=${ARCH:-aarch64}; [ $A = aarch64 ] && O=${1:-/mnt/lfs-pi5/var/lib/bpm/repo/core} || O=${1:-/root/lfs-pi5/router/repo-x86}; mkdir -p $O; W=/root/lfs-pi5/buzzos; REL=$(date +%y%m%d%H%M); BPM=$W/target/x86_64-unknown-linux-musl/release/bpm; export BPM_ARCH=$A
(cd $W; cargo build --release -p brouter --target $A-unknown-linux-musl 2>&1 | tail -1)
d=$(mktemp -d); install -Dm755 $W/target/$A-unknown-linux-musl/release/brouter $d/usr/bin/brouter; install -d -m700 $d/etc/brouter; install -d $d/usr/share/brouter/complementos
$BPM pack $d --name brouter --version 0.1.0-$REL --description "BuzzOS Router: la web de administración y el cerebro del router" \
  --depends linux-firmware-red,dnsmasq,unbound,dhcpcd,hostapd,ppp,nftables,iw,wireless-regdb,wireguard-tools,openvpn,bird2,bgpq4,pathvector,openssl,ca-certificates,btime,curl -o $O >/dev/null
for n in rt-velocidad:brouter,iperf3 rt-tor:brouter,tor rt-portal:brouter; do p=${n%%:*}; R=$W/recipes/$p; d=$(mktemp -d); export RECIPE=$R PKG=$d; bash -ec "$(python3 -I -c 'import tomllib,sys; print(tomllib.load(open(sys.argv[1],"rb"))["build"])' $R/BUILD.toml)"
  v=$(sed -n 's/^version = "\(.*\)"/\1/p' $R/BUILD.toml); de=$(sed -n 's/^description = "\(.*\)"/\1/p' $R/BUILD.toml)
  # con la misma versión el servidor exige el mismo archivo: no se rehace. Si cambia la receta, hay que subirle la versión
  if [ -e $O/$p-$v-1-$A.bpk ]; then [ $R/BUILD.toml -ot $O/$p-$v-1-$A.bpk ] || echo "ojo: la receta de $p es más nueva que su paquete $v: súbele la versión"; continue; fi
  $BPM pack $d --name $p --version $v-1 --description "$de" --depends ${n#*:} -o $O >/dev/null; done
ls $O | grep -E "^(brouter-.*$REL|rt-)"
