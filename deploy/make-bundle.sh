#!/bin/bash
# make-bundle.sh — prepara dist/bpm-server-deploy.tar.gz para copiarlo al servidor (scp) y ejecutar install-server.sh.
# Lleva el binario estático (musl), la clave PÚBLICA y la configuración; nunca la privada.
set -euo pipefail
D=$(cd "$(dirname "$0")" && pwd); L=$(dirname "$D")
(cd "$L/buzzos" && cargo build --release -p bpm-server --target x86_64-unknown-linux-musl)
OUT="$L/dist/bpm-server-deploy"; rm -rf "$OUT"; mkdir -p "$OUT"
install -m755 "$L/buzzos/target/x86_64-unknown-linux-musl/release/bpm-server" "$OUT/"
install -m644 "$L/keys/buzzos.pub" "$OUT/"
install -m755 "$D/install-server.sh" "$OUT/"
install -m644 "$D/bpm-server.service" "$D/nginx-bpm.conf" "$D/README.md" "$OUT/"
# la clave privada no puede colarse: comprobar que ningún archivo contiene sus bytes
SECRET=$(tr -d ' \n' < "$L/keys/buzzos.key")
if grep -rqF "$SECRET" "$OUT"; then echo "ERROR: la clave privada aparece en el paquete" >&2; rm -rf "$OUT"; exit 1; fi
tar -C "$L/dist" -czf "$L/dist/bpm-server-deploy.tar.gz" bpm-server-deploy
sha256sum "$L/dist/bpm-server-deploy.tar.gz"
echo "Copia al servidor y ejecuta:"
echo "  scp $L/dist/bpm-server-deploy.tar.gz USUARIO@SERVIDOR:"
echo "  ssh USUARIO@SERVIDOR 'tar xzf bpm-server-deploy.tar.gz && sudo bpm-server-deploy/install-server.sh --domain DOMINIO --email CORREO'"
