#!/bin/bash
# install-server.sh — instala bpm-server en un servidor Linux con systemd (Debian, Ubuntu, Fedora, Rocky/Alma…)
#
#   sudo ./install-server.sh --domain paquetes.ejemplo.org --email tu@correo.org      (HTTPS con Let's Encrypt)
#   sudo ./install-server.sh --domain paquetes.ejemplo.org --no-tls                   (solo HTTP, p. ej. para probar)
#
# Se ejecuta EN EL SERVIDOR, desde la carpeta del paquete de despliegue (make-bundle.sh), que trae:
#   bpm-server (binario estático), buzzos.pub (clave PÚBLICA), bpm-server.service, nginx-bpm.conf
# La clave privada de firma no viaja nunca: los índices llegan ya firmados con «bpm publish --repo-dir».
# Se puede volver a ejecutar sin miedo (actualiza el binario y la configuración, conserva token y paquetes).
set -euo pipefail

DOMAIN="" EMAIL="" TLS=1 REPOS="core"
while [ $# -gt 0 ]; do
  case "$1" in
    --domain) DOMAIN="$2"; shift 2 ;;
    --email) EMAIL="$2"; shift 2 ;;
    --no-tls) TLS=0; shift ;;
    --repos) REPOS="$2"; shift 2 ;;
    -h|--help) sed -n '2,10p' "$0"; exit 0 ;;
    *) echo "opción desconocida: $1" >&2; exit 2 ;;
  esac
done
say() { printf '\033[1;32m::\033[0m %s\n' "$*"; }
die() { printf '\033[1;31merror:\033[0m %s\n' "$*" >&2; exit 1; }

[ "$(id -u)" = 0 ] || die "ejecútalo como root (sudo)"
[ -n "$DOMAIN" ] || die "falta --domain (el nombre DNS que apunta a este servidor)"
[[ "$DOMAIN" =~ ^[A-Za-z0-9.-]+$ ]] || die "dominio no válido: $DOMAIN"
[[ "$REPOS" =~ ^[A-Za-z0-9._,+-]+$ ]] || die "nombres de repositorio no válidos: $REPOS"
[ "$TLS" = 0 ] || [ -n "$EMAIL" ] || die "falta --email (Let's Encrypt avisa ahí si el certificado va a caducar), o usa --no-tls"
command -v systemctl >/dev/null || die "hace falta systemd"
cd "$(dirname "$0")"
for f in bpm-server buzzos.pub bpm-server.service nginx-bpm.conf; do [ -f "$f" ] || die "falta $f junto a este script"; done
# por si acaso: aquí no debe haber ninguna clave privada
if ls ./*.key >/dev/null 2>&1; then die "hay un archivo .key en el paquete: la clave privada NO debe estar en el servidor"; fi

say "paquetes del sistema (nginx y, con HTTPS, certbot)"
if command -v apt-get >/dev/null; then
  export DEBIAN_FRONTEND=noninteractive
  apt-get update -qq
  apt-get install -y -qq nginx curl >/dev/null
  if [ "$TLS" = 1 ]; then apt-get install -y -qq certbot python3-certbot-nginx >/dev/null; fi
  SITES=/etc/nginx/sites-available; ENABLED=/etc/nginx/sites-enabled
elif command -v dnf >/dev/null; then
  dnf install -y -q nginx curl
  if [ "$TLS" = 1 ]; then dnf install -y -q certbot python3-certbot-nginx; fi
  SITES=/etc/nginx/conf.d; ENABLED=""
else
  die "gestor de paquetes no soportado: instala nginx (y certbot) a mano y vuelve a ejecutar"
fi

say "usuario y carpetas"
id bpm >/dev/null 2>&1 || useradd --system --home-dir /srv/bpm --shell /usr/sbin/nologin bpm
install -d -o bpm -g bpm -m 755 /srv/bpm
IFS=, read -ra RS <<< "$REPOS"
for r in "${RS[@]}"; do install -d -o bpm -g bpm -m 755 "/srv/bpm/$r"; done
install -d -o root -g bpm -m 750 /etc/bpm-server
install -d -o root -g root -m 755 /etc/bpm-server/keys
install -o root -g root -m 644 buzzos.pub /etc/bpm-server/keys/buzzos.pub

if [ ! -s /etc/bpm-server/token ]; then
  say "token de publicación nuevo"
  umask 077; head -c 32 /dev/urandom | base64 | tr -d '/+=' | head -c 40 > /etc/bpm-server/token; umask 022
  chown root:bpm /etc/bpm-server/token; chmod 640 /etc/bpm-server/token
  NEW_TOKEN=1
fi
[ -f /etc/bpm-server/bpm-server.env ] || printf '# opciones extra de bpm-server (p. ej. --max-upload-mib 4096)\nBPM_SERVER_EXTRA="--repos %s"\n' "$REPOS" > /etc/bpm-server/bpm-server.env

say "bpm-server y servicio"
install -o root -g root -m 755 bpm-server /usr/local/bin/bpm-server
install -o root -g root -m 644 bpm-server.service /etc/systemd/system/bpm-server.service
systemctl daemon-reload
systemctl enable bpm-server >/dev/null 2>&1
systemctl restart bpm-server
sleep 1
systemctl is-active --quiet bpm-server || { journalctl -u bpm-server -n 20 --no-pager; die "bpm-server no arrancó"; }

say "nginx para $DOMAIN"
sed "s/@DOMINIO@/$DOMAIN/g" nginx-bpm.conf > "$SITES/bpm.conf"
if [ -n "$ENABLED" ]; then
  ln -sfn "$SITES/bpm.conf" "$ENABLED/bpm.conf"
  # el sitio por defecto de Debian/Ubuntu también escucha en :80 como default_server; no estorba, pero lo quitamos si es el de fábrica
  [ -L "$ENABLED/default" ] && grep -q "Welcome to nginx\|default_server" /etc/nginx/sites-available/default 2>/dev/null && rm -f "$ENABLED/default"
fi
# nginx (www-data / nginx) tiene que poder leer /srv/bpm
nginx -t
systemctl enable nginx >/dev/null 2>&1
systemctl reload nginx 2>/dev/null || systemctl restart nginx

if command -v ufw >/dev/null && ufw status | grep -q "Status: active"; then ufw allow 'Nginx Full' >/dev/null; fi
if command -v firewall-cmd >/dev/null && firewall-cmd --state >/dev/null 2>&1; then
  firewall-cmd -q --permanent --add-service=http --add-service=https; firewall-cmd -q --reload
fi
# SELinux (Fedora/RHEL): nginx necesita poder conectar con 127.0.0.1:8080 y leer /srv/bpm
if command -v setsebool >/dev/null && [ "$(getenforce 2>/dev/null)" = Enforcing ]; then
  setsebool -P httpd_can_network_connect 1
  command -v semanage >/dev/null && { semanage fcontext -a -t httpd_sys_content_t '/srv/bpm(/.*)?' 2>/dev/null || true; restorecon -R /srv/bpm; }
fi

SCHEME=http
if [ "$TLS" = 1 ]; then
  say "certificado HTTPS (Let's Encrypt)"
  certbot --nginx --non-interactive --agree-tos -m "$EMAIL" -d "$DOMAIN" --redirect
  SCHEME=https
fi

say "comprobación"
curl -fsS -o /dev/null "http://127.0.0.1:8080/" && echo "   bpm-server responde en 127.0.0.1:8080"
curl -fsS -o /dev/null -H "Host: $DOMAIN" "http://127.0.0.1/" && echo "   nginx responde para $DOMAIN"

echo
say "listo: $SCHEME://$DOMAIN/"
if [ "${NEW_TOKEN:-0}" = 1 ]; then
  echo
  echo "   Token de publicación (cópialo a la máquina de compilación, p. ej. en ~/.config/bpm/token, permisos 600):"
  echo
  echo "       $(cat /etc/bpm-server/token)"
  echo
  echo "   Se guarda en /etc/bpm-server/token; no se volverá a mostrar."
fi
echo "   Publicar desde la máquina de compilación:   deploy/publish.sh $SCHEME://$DOMAIN"
echo "   Registro del servicio:                       journalctl -u bpm-server -f"
