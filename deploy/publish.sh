#!/bin/bash
# publish.sh URL [REPO] — firma AQUÍ el índice del repositorio local y lo publica en un bpm-server con firma externa.
#
#   deploy/publish.sh https://paquetes.ejemplo.org
#
# Solo salen de esta máquina los .bpk que falten en el servidor, index.toml e index.toml.sig.
# La clave privada (keys/buzzos.key) no sale nunca. El token se lee de ~/.config/bpm/token (o BPM_TOKEN).
set -euo pipefail
URL="${1:?uso: publish.sh URL [REPO]}"; REPO="${2:-core}"
LFS_ROOT=$(cd "$(dirname "$0")/.." && pwd)
SRC="${BPM_REPO_DIR:-/mnt/lfs/var/lib/bpm/repo/$REPO}"
KEY="$LFS_ROOT/keys/buzzos.key"
BPM="$LFS_ROOT/buzzos/target/x86_64-unknown-linux-musl/release/bpm"
TOKEN_FILE="${BPM_TOKEN_FILE:-$HOME/.config/bpm/token}"
[ -x "$BPM" ] || (cd "$LFS_ROOT/buzzos" && cargo build --release -p bpm --target x86_64-unknown-linux-musl)
[ -f "$KEY" ] || { echo "falta $KEY" >&2; exit 1; }
[ -d "$SRC" ] || { echo "no existe el repositorio local $SRC" >&2; exit 1; }
[ -n "${BPM_TOKEN:-}" ] || [ -f "$TOKEN_FILE" ] || { echo "falta el token: guárdalo en $TOKEN_FILE (chmod 600) o exporta BPM_TOKEN" >&2; exit 1; }

# un directorio de preparación con la última versión de cada paquete (el repo local guarda revisiones viejas)
STAGE=$(mktemp -d); trap 'rm -rf "$STAGE"' EXIT
ln -s "$SRC"/*.bpk "$STAGE"/ 2>/dev/null || { echo "no hay paquetes en $SRC" >&2; exit 1; }
"$BPM" repo-index "$STAGE" --name "$REPO" --sign "$KEY"
for f in "$STAGE"/*.bpk; do grep -q "\"$(basename "$f")\"" "$STAGE/index.toml" || rm -f "$f"; done
echo ":: $(ls "$STAGE"/*.bpk | wc -l) paquetes en el índice firmado; publicando en $URL ($REPO)…"
if [ -n "${BPM_TOKEN:-}" ]; then "$BPM" publish --server "$URL" --repo "$REPO" --repo-dir "$STAGE"
else "$BPM" publish --server "$URL" --repo "$REPO" --token-file "$TOKEN_FILE" --repo-dir "$STAGE"; fi
echo ":: comprobación: $(curl -fsS "$URL/$REPO/index.toml" | grep -c '^\[\[package\]\]') paquetes en $URL/$REPO/index.toml"
