#!/bin/bash
# install.sh — cuentas de Buzzster, TwoDrive, panel de tiendas y web de BuzzOS en un servidor Debian o Ubuntu.
#
#   sudo ./install.sh --account cuenta.ejemplo.org --web ejemplo.org
#
# Necesita Caddy ya instalado y en marcha: añade su parte en /etc/caddy/buzzster.caddy y una línea «import» en
# /etc/caddy/Caddyfile. No instala ni nginx ni Caddy, y no toca el resto de tu configuración.
# Opciones: --web DOMINIO        publica también la web (sin ella, solo el servidor de cuentas)
#           --caddyfile RUTA     otro Caddyfile principal (por defecto /etc/caddy/Caddyfile)
#           --no-tls             solo HTTP, para probar
#           --s3 URL             usa un S3 o MinIO que ya tengas (pregunta la clave) en vez de instalar MinIO aquí
# Se puede repetir para actualizar: conserva las claves, la base de datos y los archivos. Convive con bpm-server.
set -euo pipefail
ACC="" WEB="" TLS=1 S3="" CF=/etc/caddy/Caddyfile
while [ $# -gt 0 ]; do case "$1" in --account) ACC="$2"; shift 2;; --web) WEB="$2"; shift 2;; --caddyfile) CF="$2"; shift 2;; --email) shift 2;; --no-tls) TLS=0; shift;; --s3) S3="$2"; shift 2;; -h|--help) sed -n '2,13p' "$0"; exit 0;; *) echo "opción desconocida: $1" >&2; exit 2;; esac; done
say() { printf '\033[1;32m::\033[0m %s\n' "$*"; }; die() { printf '\033[1;31merror:\033[0m %s\n' "$*" >&2; exit 1; }
[ "$(id -u)" = 0 ] || die "ejecútalo con sudo"
[[ "$ACC" =~ ^[A-Za-z0-9.-]+$ ]] || die "falta --account DOMINIO"; [[ "$WEB" =~ ^[A-Za-z0-9.-]*$ ]] || die "dominio no válido: $WEB"
command -v apt-get > /dev/null && command -v systemctl > /dev/null || die "este instalador es para Debian o Ubuntu con systemd"
command -v caddy > /dev/null || die "no encuentro Caddy: instálalo antes (este instalador solo le añade la configuración)"
[ -f "$CF" ] || die "no encuentro $CF: indica tu Caddyfile con --caddyfile RUTA"
cd "$(dirname "$0")"; sha256sum --quiet -c SHA256SUMS || die "el paquete está incompleto o dañado: cópialo otra vez"
clave() { head -c 64 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c "$1"; }

say "paquetes del sistema"
export DEBIAN_FRONTEND=noninteractive; apt-get update -qq; apt-get install -y -qq curl postgresql postgresql-client > /dev/null
systemctl enable --now postgresql > /dev/null 2>&1

install -d -m 700 /etc/buzzster; umask 077
if [ ! -s /etc/buzzster/server.env ]; then
  say "claves nuevas en /etc/buzzster/server.env"
  if [ -n "$S3" ]; then read -rp "Clave de acceso de $S3: " K; read -rsp "Clave secreta: " P; echo; [[ "$K$P" =~ ^[A-Za-z0-9/+=_.-]+$ ]] || die "esas claves llevan caracteres que no admite el archivo de configuración"
  else S3=http://127.0.0.1:9100 K=buzzster P=$(clave 40); printf 'MINIO_ROOT_USER=%s\nMINIO_ROOT_PASSWORD=%s\nMINIO_UPDATE=off\n' "$K" "$P" > /etc/buzzster/minio.env; fi
  cat > /etc/buzzster/server.env.parte <<F
BUZZSTER_LISTEN=127.0.0.1:8090
BUZZSTER_DB=postgres://buzzster:$(clave 40)@127.0.0.1:5432/buzzster
BUZZSTER_S3=$S3
BUZZSTER_S3_BUCKET=buzzster
BUZZSTER_S3_KEY=$K
BUZZSTER_S3_SECRET=$P
# quién puede crear cuentas: open o closed
BUZZSTER_REGISTER=open
# panel de estadísticas y tiendas, en https://$ACC/panel (usuario: el que quieras)
BUZZSTER_ADMIN=$(clave 24)
# correo para confirmar las cuentas. Sin esto, se puede registrar cualquiera con un correo que no es suyo
#BUZZSTER_SMTP=smtp.ejemplo.org:587
#BUZZSTER_FROM=cuenta@ejemplo.org
#BUZZSTER_SMTP_USER=
#BUZZSTER_SMTP_PASS=
F
  mv /etc/buzzster/server.env.parte /etc/buzzster/server.env
fi
val() { sed -n "s/^$1=//p" /etc/buzzster/server.env; }
say "base de datos"
PW=$(val BUZZSTER_DB | sed -n 's#^postgres://buzzster:\([A-Za-z0-9]*\)@127\.0\.0\.1:.*#\1#p')
if [ -n "$PW" ]; then
  (cd /; runuser -u postgres -- psql -tAc "select 1 from pg_roles where rolname='buzzster'" | grep -q 1 || runuser -u postgres -- createuser buzzster
  # por la entrada estándar: en la línea de órdenes se vería
  echo "alter role buzzster password '$PW'" | runuser -u postgres -- psql -q
  runuser -u postgres -- psql -tAc "select 1 from pg_database where datname='buzzster'" | grep -q 1 || runuser -u postgres -- createdb -O buzzster buzzster)
fi
umask 022
for u in buzzster buzzster-s3; do id $u > /dev/null 2>&1 || useradd --system --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin $u; done
if [ -s /etc/buzzster/minio.env ]; then
  say "MinIO, solo en 127.0.0.1"
  install -d -o buzzster-s3 -g buzzster-s3 -m 700 /var/lib/buzzster-s3; install -m 755 minio /usr/local/bin/buzzster-minio; install -m 644 buzzster-minio.service /etc/systemd/system/
  systemctl daemon-reload; systemctl enable buzzster-minio > /dev/null 2>&1; systemctl restart buzzster-minio
fi
say "buzzster-server"
install -m 755 buzzster-server /usr/local/bin/; install -m 644 buzzster-server.service /etc/systemd/system/; install -m 700 copia-seguridad.sh /usr/local/sbin/buzzster-copia
printf '17 4 * * * root /usr/local/sbin/buzzster-copia\n' > /etc/cron.d/buzzster-copia
systemctl daemon-reload; systemctl enable buzzster-server > /dev/null 2>&1; systemctl restart buzzster-server
for i in $(seq 40); do curl -fs -o /dev/null http://127.0.0.1:8090/v1/health && break; sleep 0.5; done
curl -fs -o /dev/null http://127.0.0.1:8090/v1/health || { journalctl -u buzzster-server -u buzzster-minio -n 25 --no-pager; die "buzzster-server no responde"; }

if [ -n "$WEB" ]; then
  say "web"
  V=/srv/buzzos-web/$(date +%Y%m%d%H%M%S); install -d /srv/buzzos-web/descargas "$V"; tar -C "$V" --no-same-owner -xzf web.tar.gz; ln -sfn "$V" /srv/buzzos-web/nueva; mv -T /srv/buzzos-web/nueva /srv/buzzos-web/actual
fi

say "Caddy"
SC=""; [ "$TLS" = 1 ] || SC="http://"
D=$(dirname "$CF"); P=$D/buzzster.caddy; LOG=$(mktemp); trap 'rm -f "$LOG"' EXIT
{ cat caddy-buzzster.caddy; [ -z "$WEB" ] || cat caddy-web.caddy; } | sed "s#@SCHEME@#$SC#g; s#@CUENTA@#$ACC#g; s#@WEB@#$WEB#g" > "$P.nuevo"
cp -p "$CF" "$CF.antes-buzzster"; [ ! -e "$P" ] || cp -p "$P" "$P.antes"
mv "$P.nuevo" "$P"; chmod 644 "$P"
grep -qxF "import $P" "$CF" || printf '\nimport %s\n' "$P" >> "$CF"
if ! caddy validate --config "$CF" --adapter caddyfile > "$LOG" 2>&1; then
  cat "$LOG" >&2; cp -p "$CF.antes-buzzster" "$CF"; if [ -e "$P.antes" ]; then mv "$P.antes" "$P"; else rm -f "$P"; fi
  die "Caddy no acepta la configuración: he dejado la tuya como estaba"
fi
systemctl reload caddy || die "Caddy no se ha podido recargar: mira «journalctl -u caddy -n 30»"
rm -f "$P.antes"

echo; say "listo"; H=https; [ "$TLS" = 1 ] || H=http
echo "   Cuentas: $H://$ACC       Panel: $H://$ACC/panel  (clave: sudo grep BUZZSTER_ADMIN /etc/buzzster/server.env)"
[ -z "$WEB" ] || { echo "   Web:     $H://$WEB"; [ -n "$(ls /srv/buzzos-web/descargas 2> /dev/null)" ] || echo "   Falta la ISO: cópiala a /srv/buzzos-web/descargas/"; }
[ -n "$(val BUZZSTER_SMTP)" ] || echo "   FALTA EL CORREO: rellena BUZZSTER_SMTP en /etc/buzzster/server.env y ejecuta: sudo systemctl restart buzzster-server"
