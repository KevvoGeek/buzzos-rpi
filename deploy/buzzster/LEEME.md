# Servidor de la cuenta de Buzzster y web de BuzzOS

Contenido: `buzzster-server` (Go), `minio` (almacén S3, solo escucha en 127.0.0.1), la web (`web.tar.gz`), servicios de systemd,
configuración para Caddy, `copia-seguridad.sh` e `install.sh`. No lleva ninguna clave: las genera `install.sh` en el servidor.

## Antes de empezar
- Un servidor Debian 12/13 o Ubuntu 22.04/24.04 con acceso root.
- Dos nombres de DNS apuntando a él, por ejemplo `cuenta.buzzster.xyz` (cuenta) y `buzzster.xyz` (web).
- Caddy ya instalado y en marcha, con los puertos 80 y 443 abiertos. El instalador no instala ni nginx ni Caddy:
  solo escribe `/etc/caddy/buzzster.caddy` y añade `import /etc/caddy/buzzster.caddy` al final de `/etc/caddy/Caddyfile`
  (guarda tu Caddyfile anterior en `Caddyfile.antes-buzzster`). Si Caddy no acepta la configuración, deja la tuya como estaba.

## Instalar
```
tar xzf buzzster-deploy.tar.gz && cd buzzster-deploy
sudo ./install.sh --account cuenta.buzzster.xyz --web buzzster.xyz
```
Instala PostgreSQL, crea la base de datos y las claves, arranca los servicios y recarga Caddy, que pide solo los certificados HTTPS.
Si tu Caddyfile está en otro sitio: `--caddyfile /ruta/Caddyfile`.
Repetirlo es seguro: conserva las claves y la base de datos.

## Después
1. Correo para verificar cuentas: rellena `BUZZSTER_SMTP*` y `BUZZSTER_FROM` en `/etc/buzzster/server.env` y ejecuta `sudo systemctl restart buzzster-server`.
2. Copia la ISO a `/srv/buzzos-web/descargas/` con el nombre que muestra la web.
3. Panel de tiendas y estadísticas: `https://cuenta.buzzster.xyz/panel` (la contraseña está en `/etc/buzzster/server.env`, `BUZZSTER_ADMIN`).
4. Copias de seguridad: se hacen solas cada noche (`/etc/cron.d/buzzster-copia`); para hacer una ya, `sudo buzzster-copia`. Quedan en `/var/backups/buzzster`: llévatelas, junto con `/etc/buzzster`, fuera del servidor.

## Comprobar
`curl https://cuenta.buzzster.xyz/v1/health` → `ok`

## Aviso sobre MinIO
El proyecto MinIO original está archivado desde 2026 y ya no recibe arreglos de seguridad. Aquí solo escucha en 127.0.0.1,
pero puedes usar otro almacén S3 con `--s3 URL` (por ejemplo, el de tu proveedor o la continuación de la comunidad, pgsty/minio).
