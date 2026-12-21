#!/bin/bash
# prepara dist/buzzster-deploy.tar.gz: servidor de cuentas, MinIO y web. Sin ninguna clave dentro
set -euo pipefail
D=$(cd "$(dirname "$0")" && pwd); L=$(dirname "$(dirname "$D")"); OUT=$L/dist/buzzster-deploy; mkdir -p "$OUT"; rm -f "$OUT"/nginx-*.conf
export PATH=$L/tools-go/usr/lib/go/bin:$L/tools-node/node/bin:$PATH GOROOT=$L/tools-go/usr/lib/go GOPATH=$L/tools-go/gopath GOTOOLCHAIN=local CGO_ENABLED=0 NEXT_TELEMETRY_DISABLED=1
(cd "$L/buzzster-server" && go build -trimpath -ldflags '-s -w' -o "$OUT/buzzster-server" .)
(cd "$L/web" && npm run build > /dev/null && tar --owner=0 --group=0 -C out -czf "$OUT/web.tar.gz" .)
install -m 755 "$GOPATH/bin/minio" "$D/install.sh" "$D/copia-seguridad.sh" "$OUT/"; install -m 644 "$D"/*.service "$D"/caddy-*.caddy "$D"/LEEME.md "$OUT/"
(cd "$OUT" && sha256sum buzzster-server minio web.tar.gz copia-seguridad.sh *.service caddy-*.caddy > SHA256SUMS)
K=$(tr -d ' \n' < "$L/keys/buzzos.key"); if grep -rqF "$K" "$OUT"; then echo "ERROR: la clave privada está en el paquete" >&2; exit 1; fi
tar --owner=0 --group=0 -C "$L/dist" -czf "$L/dist/buzzster-deploy.tar.gz" buzzster-deploy; ls -lh "$L/dist/buzzster-deploy.tar.gz"
