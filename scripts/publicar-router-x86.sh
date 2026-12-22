#!/bin/bash
# Publica en el repositorio «core» (x86) SOLO los paquetes nuevos del BuzzOS Router para PC, sin tocar los demás:
# el índice nuevo es exactamente el publicado ahora mismo más estos paquetes (no sube nada pendiente de /mnt/lfs/…/core).
# No publica «bpm»: la imagen ya trae el suyo, y en core sigue el del PC.
set -euo pipefail
URL=https://bpk.buzzster.xyz; NUEVOS="linux-router brouter dnsmasq hostapd ppp openvpn tor rt-tor rt-velocidad rt-portal linux-firmware-red"
S=$(mktemp -d); trap 'rm -rf "$S"' EXIT
curl -fsS "$URL/core/index.toml" -o $S/publicado.toml; mkdir $S/repo
# lo publicado está en core o, si es del router, en router/repo-x86
python3 -I - $S/publicado.toml $S/repo /mnt/lfs/var/lib/bpm/repo/core /root/lfs-pi5/router/repo-x86 <<'P'
import tomllib,sys,os
for p in tomllib.load(open(sys.argv[1],'rb'))['package']:
    fs=[os.path.join(d,p['file']) for d in sys.argv[3:]]; f=next((f for f in fs if os.path.isfile(f) and os.path.getsize(f)==p['size']), None)
    assert f, "no encuentro aquí el publicado " + p['file']
    os.symlink(f,os.path.join(sys.argv[2],p['file']))
P
for n in $NUEVOS; do f=$(ls -t /root/lfs-pi5/router/repo-x86/$n-[0-9]*-x86_64.bpk | head -1); [ -e $S/repo/$(basename $f) ] && continue; ln -s $f $S/repo/; echo "+ $(basename $f)"; done
echo ":: $(ls $S/repo | wc -l) paquetes en total"
BPM_REPO_DIR=$S/repo /root/lfs/deploy/publish.sh $URL core
