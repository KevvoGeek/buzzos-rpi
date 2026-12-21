# Desplegar bpm-server en producción

## Cómo encaja

```
máquina de compilación (aquí)                       servidor de producción
──────────────────────────────                       ──────────────────────────────────────────
keys/buzzos.key  (PRIVADA, no sale)                  /etc/bpm-server/keys/buzzos.pub (pública)
/mnt/lfs/var/lib/bpm/repo/core/*.bpk                 /srv/bpm/core/{*.bpk,index.toml,.sig}
        │                                                    ▲
        │  publish.sh: firma index.toml AQUÍ y sube           │ nginx :80/:443 → paquetes e índices directos del disco
        └─ los .bpk que falten + índice + firma ──HTTPS──────►│ /api/* → bpm-server (127.0.0.1:8080), con token
```

* El servidor arranca con **firma externa** (`--trusted-keys`): no guarda ninguna clave privada.
  Solo acepta un `index.toml` si su firma corresponde a `buzzos.pub` **y** todos sus paquetes están subidos
  con el SHA-256 que dice el índice. Con el token se pueden subir `.bpk`, pero no entran al índice sin la firma
  hecha aquí. Si el servidor se ve comprometido, los clientes rechazan cualquier índice que no venga de tu clave.
* Los clientes BuzzOS ya confían en `/etc/bpm/keys/buzzos.pub`.

## 1. Preparar el paquete (aquí)

```sh
deploy/make-bundle.sh          # → dist/bpm-server-deploy.tar.gz (binario estático musl, clave pública, config)
```

## 2. Instalar en el servidor

Requisitos: Linux x86_64 con systemd (Debian 12/13, Ubuntu 22.04+, Fedora, Rocky/Alma 9) y un nombre DNS
(registro A/AAAA) que apunte a él con los puertos 80 y 443 abiertos.

```sh
scp dist/bpm-server-deploy.tar.gz usuario@servidor:
ssh usuario@servidor
tar xzf bpm-server-deploy.tar.gz
sudo bpm-server-deploy/install-server.sh --domain paquetes.tudominio.org --email tu@correo.org
```

El script instala nginx y certbot. Crea el usuario `bpm`, `/srv/bpm/core` y `/etc/bpm-server`, y el servicio systemd
`bpm-server` (endurecido, solo puede escribir en `/srv/bpm`). Configura nginx y pide el certificado HTTPS.
Al final **muestra una sola vez el token de publicación**. Puede volver a ejecutarse para actualizar: conserva el token y los paquetes.

## 3. Publicar (aquí)

```sh
install -Dm600 /dev/stdin ~/.config/bpm/token   # pega el token y pulsa Ctrl+D
deploy/publish.sh https://paquetes.tudominio.org
```

Sube solo lo que falta (compara tamaños), así que repetirlo tras cada compilación es rápido.

## 4. Usarlo en BuzzOS

En un BuzzOS ya instalado, deja así `/etc/bpm.conf`:

```toml
[[repo]]
name = "core"
url = "https://paquetes.tudominio.org/core"
```

La ISO ya lo trae activado con `https://bpk.buzzster.xyz/core`. Para usar otro: `BUZZ_REPO_URL=https://…/core scripts/build-final.sh` (vacío = ninguno).
La ISO no lleva los `.bpk`: **publica antes de repartirla**, o la Tienda ofrecerá versiones que el servidor aún no tiene.

Luego `bpm update` (o BuzzOS Update en Configuración).

## Mantenimiento

| Qué | Cómo |
|---|---|
| Registro | `journalctl -u bpm-server -f` · `/var/log/nginx/bpm.*.log` |
| Cambiar el token | `sudo rm /etc/bpm-server/token && sudo bpm-server-deploy/install-server.sh --domain …` |
| Renovación HTTPS | automática (temporizador de certbot) · prueba: `sudo certbot renew --dry-run` |
| Copias de seguridad | `/srv/bpm` (los paquetes se pueden volver a subir) y `/etc/bpm-server/token` |
| Borrar revisiones viejas | en el servidor, los `.bpk` que no salen en `index.toml` se pueden borrar sin riesgo |
