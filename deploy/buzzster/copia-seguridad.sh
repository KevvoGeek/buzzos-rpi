#!/bin/bash
# /usr/local/sbin/buzzster-copia — copia diaria de la base de datos (14 días). Los archivos de TwoDrive están en /var/lib/buzzster-s3:
# inclúyelo, junto con /var/backups/buzzster y /etc/buzzster, en la copia del servidor que salga a otra máquina
set -euo pipefail
umask 077; D=/var/backups/buzzster; mkdir -p "$D"; set -a; . /etc/buzzster/server.env; set +a
F="$D/buzzster-$(date +%F).dump"; pg_dump -Fc "$BUZZSTER_DB" > "$F.parte"; mv "$F.parte" "$F"
find "$D" -name 'buzzster-*.dump' -mtime +14 -delete
