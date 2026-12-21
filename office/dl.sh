#!/bin/bash
cd /root/lfs/office/rel
curl -sfL -o key.asc https://github.com/storytold/wordcraft/releases/download/v0.21.0/release-signing-key.asc
echo "8e6925a173d6a7134118da099948de4d9eeec7c1c0770998aec33c9d3f484740  key.asc" | sha256sum -c --quiet || exit 1
export GNUPGHOME=$PWD/gpg; mkdir -p -m700 gpg; gpg -q --batch --import key.asc 2>/dev/null; gpg --batch --list-keys --with-colons | grep -E '^(fpr|uid)' | head -3
one(){ IFS=$'\t' read -r url sha asc <<<"$1"; f=${url##*/}
  [ -f $f ] && echo "$sha  $f" | sha256sum -c --status || { curl -sfL --retry 4 -o $f "$url" || { echo "FALLO descarga $f"; return; }; }
  echo "$sha  $f" | sha256sum -c --status || { echo "FALLO sha $f"; rm -f $f; return; }
  if [ $asc = True ]; then curl -sfL --retry 4 -o $f.asc "$url.asc"; gpg --batch --verify $f.asc $f 2>&1 | grep -q 'Good signature\|Firma correcta' && echo "OK firma $f" || echo "FALLO firma $f"; else echo "OK sha (sin firma) $f"; fi; }
export -f one
python3 -I -c "
import json
for r,t,n,u,s,a in json.load(open('../rel.json')):
    if r!='craft-launcher' and 'server' not in n and '-cli-' not in n: print(u,s,a,sep='\t')" | xargs -d '\n' -P4 -I{} bash -c 'one "$1"' _ {}
