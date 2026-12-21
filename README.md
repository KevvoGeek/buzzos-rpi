# BuzzOS ⬢

Distribución Linux construida desde cero siguiendo **Linux From Scratch r13.1-49 (SysV)**,
con herramientas propias escritas en Rust y un escritorio Wayland con apps hechas en **GPUI**.

## Estructura

| Ruta | Contenido |
|---|---|
| `book/` | Libro LFS descargado (`html/`) y comandos extraídos (`cmds/`, `*.auto.sh` sin tests) |
| `blfs/` | Páginas BLFS usadas para la pila gráfica y sus fuentes (`sources/`, con `sha256.txt`) |
| `scripts/` | Construcción completa: `stage1`…`stage5`, `build-iso.sh`, `test-qemu.py` |
| `tools/` | Extractor de comandos del libro, filtro de tests, generador de recetas gráficas |
| `buzzos/` | Workspace Rust (binarios estáticos musl): `bpm`, `bsh`, `bedit`, `bsvc`, `sysfetch`, `binstall` |
| `buzzos/recipes/` | Recetas `BUILD.toml` de bpm (dhcpcd, dosfstools y 23 paquetes de la pila gráfica) |
| `buzzos-shell/` | **buzz-shell**: el escritorio (compositor Wayland en Rust con Smithay): barra de tareas, menú Inicio, configuración rápida, calendario (estilo Fluent) |
| `buzzos-gui/` | Apps GPUI con controles Fluent propios (`src/fluent.rs`): instalador, Explorador de archivos, Tienda, Administrador de tareas, Configuración + sesión de escritorio |
| `buzzboot/` | **buzzboot**: gestor de arranque UEFI en Rust (`no_std`, crate `uefi`) y tema de GRUB a juego (`grub-theme/`) |
| `iso/` | `BuzzOS-0.1-x86_64.iso` y su `.sha256` |

## Construir

```sh
# 1. toolchain temporal (cap. 5-6) como usuario lfs
su lfs -s /bin/bash -c 'exec env -i HOME=/home/lfs TERM=$TERM /bin/bash --rcfile /home/lfs/.bashrc -i -c "/mnt/lfs/buildsys/stage1-toolchain.sh"'
# 2. chroot (cap. 7-8), configuración y kernel (9-11), integración BuzzOS e ISO
scripts/build-rest.sh
# 3. escritorio (pila gráfica con bpm + apps GPUI) y ISO final
scripts/build-final.sh
# 4. pruebas en QEMU
scripts/test-qemu.py install && scripts/test-qemu.py boot-bios && scripts/test-qemu.py boot-uefi
scripts/test-qemu.py splash    # capturas de buzzboot + buzz-splash (arranque y apagado) en iso/test/sp-*.png
```
Cada paso deja un `.done` en `/mnt/lfs/logs`, así que se puede relanzar y continúa donde se quedó.

## bpm — gestor de paquetes

```sh
bpm update                    # descarga los índices de /etc/bpm.conf
bpm search editor             # busca
bpm install weston            # instala con dependencias (verifica SHA-256)
bpm remove foo                # se niega si otro paquete depende de él
bpm upgrade                   # actualiza todo
bpm info|files|owns|list|check
bpm build receta/ -o repo/ -i # compila un BUILD.toml, crea el .bpk y lo instala
bpm repo-index repo/          # genera index.toml para publicar un repositorio
```

Formato `.bpk`: tar + zstd con `.BPKG/info.toml` (y script opcional `.BPKG/install` con
`post_install`, `pre_remove`, …). Base de datos en `/var/lib/bpm/local/<paquete>/`.
Los archivos listados en `backup` no se sobrescriben si el usuario los modificó (`.bpknew` / `.bpksave`).

## Instalación

Arranca la ISO → **Probar BuzzOS** o **Instalar BuzzOS** (asistente gráfico).
En modo texto: `binstall` (interactivo) o `binstall --auto --disk /dev/sdX --user ana --password …`.
El disco queda con GPT; en UEFI arranca **buzzboot** y en BIOS **GRUB** con el tema de BuzzOS.

El asistente pregunta el **tipo de instalación**:

| Tipo | Qué queda instalado | `binstall --profile` |
|---|---|---|
| Escritorio (recomendado) | Todo menos el instalador | `desktop` |
| Mínima | Sistema base en consola (bpm, bsh, bedit, bsvc, red); sin pila gráfica | `minimal` |

El instalador (`buzz-installer` y `binstall`) solo existe en la ISO: se quita del disco instalado con
`bpm remove --cascade`, que también retira las dependencias que ya nadie usa
(`bpm remove --cascade --dry-run …` muestra qué se quitaría). Desde una instalación mínima se puede
añadir el escritorio después: `bpm install buzz-desktop`.

## Actualizar el sistema: kernel y base

`bpm upgrade` actualiza también el kernel (paquete `linux`), glibc y OpenSSL.

- **Kernel**: `scripts/build-kernel.sh REVISIÓN` crea `linux-<versión>-<revisión>.bpk`. Cada revisión tiene su propio `uname -r`
  (`7.3.8-buzzos2`), así que hay que subir el número en cada cambio. Al actualizar se conserva el kernel que estaba en marcha y el
  menú de arranque lo ofrece como «kernel anterior»; `buzzboot-update` regenera las entradas de buzzboot (UEFI) y de GRUB (BIOS).
- **Piezas de la base**: todo lo de LFS viene en `buzzos-base`, que no se actualiza entero. Para actualizar una pieza se crea su receta
  con `replaces = ["buzzos-base"]`: `bpm upgrade` la instala sola y pasa a ser la dueña de esos archivos. Hechas: `glibc`, `openssl`.
  Estas piezas no se pueden desinstalar. Todo debe instalarse bajo `/usr` (no en `/sbin` ni `/lib64`).
- **Mesa** (`scripts/build-mesa.sh`): los controladores de Intel `crocus` (4.ª generación y cercanas) e `iris` (Broadwell en adelante)
  necesitan clang al compilar; se hace en una raíz aparte. `scripts/mesa/shimtest.sh` los prueba con chips simulados.
- **Antes de publicar** un cambio de estos: `scripts/test-all.sh upgrade usb` (actualización completa con vuelta al kernel anterior, y
  arranque desde USB; las dos en BIOS y UEFI).

## Arranque: `buzzboot` y `buzz-splash`

**buzzboot** (`buzzboot/`) es el gestor de arranque UEFI de BuzzOS, escrito en Rust, con el aspecto
del administrador de arranque de Windows 11: fondo azul, «Elegir un sistema operativo», cuenta atrás y,
abajo, «Cambiar valores predeterminados o elegir otras opciones» (temporizador de 5 min / 30 s / 5 s /
sin menú, sistema predeterminado, configuración del firmware UEFI, reiniciar, apagar). Las preferencias
se guardan en variables EFI. Carga el kernel directamente (EFI stub), sin GRUB.

- Configuración: `\EFI\BuzzOS\buzzboot.conf` en la partición EFI (`timeout`, `default` y entradas
  `title` / `linux` / `initrd` / `options`, o `efi` para encadenar otro cargador).
- En el disco instalado la genera `buzzboot-update` a partir de `/etc/buzzboot/options` (hay que volver
  a ejecutarlo si cambia el kernel). GRUB queda en `\EFI\BuzzOS\grubx64.efi` como «modo avanzado».
- Con Esc o F8 se muestra el menú aunque esté configurado «sin menú».
- En BIOS (que necesitaría código de 16 bits) sigue GRUB, con un tema idéntico (`scripts/mk-grub-theme.sh`).

**buzz-splash** es la pantalla de arranque (el «Plymouth» de BuzzOS): mantiene el logo que dejó buzzboot
y añade el anillo de progreso giratorio de Windows 11 mientras arrancan los servicios; al apagar o reiniciar muestra
«Apagando» / «Reiniciando». Dibuja directamente en el framebuffer (`/dev/fb0`) y pone la consola en modo
gráfico, así que los mensajes de los servicios no se ven, pero siguen en la consola:

- **Esc** durante el arranque vuelve al texto y muestra los mensajes.
- Se activa con `splash` en la línea del kernel; `nosplash` lo desactiva para un arranque.
- El servicio es `/etc/rc.d/init.d/splash` (paquete `buzz-desktop`): `rcS.d/S01splash`, `rc[2-5].d/S99splash`,
  `rc0.d` / `rc6.d/K01splash`.

## Escritorio: buzz-shell

Compositor Wayland y shell en Rust (Smithay), con un diseño de estilo Fluent / Windows 11
(todos los recursos son libres u originales: ni logos, ni fondos, ni fuentes de Microsoft):

- **Barra de tareas** abajo, centrada: botón **Inicio** (logo de BuzzOS), búsqueda, apps ancladas
  (`/etc/buzz-shell/dock`) y abiertas con su indicador; a la derecha, bandeja (red, batería) →
  **configuración rápida**, reloj → **calendario**, y la esquina para **mostrar el escritorio**.
- **Menú Inicio**: búsqueda al escribir («Mejor coincidencia», Intro abre), **Anclado**
  (`~/.config/buzz-shell/start` o los de la barra y el resto), **Todas las aplicaciones** (alfabético,
  con rueda) y **Recomendado** (archivos recientes de la carpeta personal); usuario, Archivos,
  Configuración y **apagado** (cerrar sesión, reiniciar, apagar; también como usuario normal, ver `bpower`).
- **Configuración rápida**: Red, Modo tableta, **Luz nocturna**, Terminal, Monitor, Configuración, memoria.
- **Material Mica**: los paneles muestran el fondo desenfocado y tintado.
- **Barras de título** como en Windows 11: icono y título a la izquierda; minimizar, maximizar y
  cerrar (rojo) a la derecha; doble clic maximiza; bordes para redimensionar; Super+arrastrar mueve.
- **Fondos** integrados dibujados con el color de énfasis: Haz (por defecto: haces de luz que convergen en
  el logo), Ondas, Aurora, Flor y Panal, o una imagen PNG o JPEG. `buzz-shell --render-wallpaper ESTILO salida.png [ancho alto color]` los exporta.
- **Iconos**: por defecto **Fluent-yellow-dark** (vinceliuice, GPL; carpetas amarillas); también Fluent
  azul, Papirus-Dark y Tela Circle. Los iconos de línea de las apps (`buzzos-gui/assets/glyphs`) son originales.
  **Fuente**: Inter (OFL).
- **Modo tableta**: en pantallas estrechas las ventanas ocupan toda la pantalla.

- **Capturas de pantalla**: Impr Pant congela la pantalla y muestra la barra de recorte (rectángulo, ventana,
  pantalla completa); la captura se guarda en `~/Imágenes/Capturas de pantalla`, se copia al portapapeles y
  aparece un aviso que la abre en **Recortes** (`buzz-snip`). El shell atiende órdenes en
  `$XDG_RUNTIME_DIR/buzz-shell.sock` (`snip`, `clip`, `outputs`, `mode`, `night`).
- **Energía**: la pantalla se apaga tras 10 min sin usar el equipo y, si se configura, se suspende
  (`~/.config/buzz-shell/power`); no ocurre mientras un vídeo lo impida (protocolo *idle-inhibit*).

| Atajo | Acción |
|---|---|
| Tecla Windows · Ctrl+Esc | Menú Inicio |
| Impr Pant · Win+Mayús+S | Recorte de pantalla (Win+Impr: pantalla completa al momento; Alt+Impr: ventana activa) |
| Win+E · Win+I · Win+D | Explorador · Configuración · mostrar el escritorio |
| Ctrl+Mayús+Esc | Administrador de tareas |
| Win+Intro · Win+Q / Alt+F4 · Alt+Tab | Terminal · cerrar · cambiar de ventana |
| Win+↑/↓ | Maximizar / minimizar |
| Teclas de volumen | Subir, bajar, silenciar (ALSA) |
| Ctrl+Alt+F1…F12 · Ctrl+Alt+Retroceso | Consolas · salir |

### Menús contextuales (clic derecho)

Estilo Windows 11 (esquinas redondeadas, iconos, separadores, atajo a la derecha). Se cierran
pulsando fuera, con Escape o al elegir una opción.

| Dónde | Opciones |
|---|---|
| Escritorio | Actualizar · Abrir en Terminal · Explorador de archivos · Configuración de pantalla · Personalizar |
| Barra de tareas (hueco libre) | Administrador de tareas · Configuración de la barra de tareas |
| Botón de la barra | la app (abrir otra ventana) · Anclar/Desanclar de la barra · Cerrar ventana |
| App del menú Inicio | Abrir · Anclar/Desanclar de Inicio · Anclar/Desanclar de la barra (Inicio sigue abierto) |
| Barra de título | Maximizar/Restaurar · Minimizar · Cerrar |
| Explorador: archivo/carpeta | Abrir · Cortar · Copiar · Copiar como ruta de acceso · Cambiar nombre · Eliminar · Propiedades |
| Explorador: fondo | Ver · Ordenar · Actualizar · Pegar · Nueva carpeta · Abrir en Terminal · Mostrar ocultos · Copiar ruta |
| Administrador de tareas | proceso: Finalizar tarea · Forzar cierre · Abrir ubicación · Copiar; servicio: Iniciar · Detener · Reiniciar · Automático · Manual |
| Tienda | Ver detalles · Instalar/Actualizar/Desinstalar · Copiar nombre del paquete |
| Cualquier campo de texto | Cortar · Copiar · Pegar · Borrar todo (en contraseñas no se puede copiar) |

Anclar cambia `~/.config/buzz-shell/dock` y `~/.config/buzz-shell/start`. En las apps GPUI el
menú es `buzz_apps::fluent::context_menu` (reutilizable). `buzz-settings --page taskbar` (y
`system`, `about`, `appearance`, `accounts`, `time`, `keyboard`) abre directamente esa página.

`buzz-session` lo arranca (`--drm`, con libseat/seatd); si falla, usa Weston de reserva.
Para probarlo dentro de otro escritorio: `buzz-shell --winit`.

### Inicio de sesión: `buzz-dm`

Gestor de inicio de sesión propio (como LightDM), en tty1 desde `/etc/inittab`
(`1:2345:respawn:/usr/sbin/buzz-dm`):

- La interfaz es el propio buzz-shell en modo `--greeter`, ejecutado como el usuario sin privilegios
  `buzzdm`: **pantalla de bloqueo** con reloj y fecha sobre el fondo; Intro, clic o una tecla la abre y
  aparece el **inicio de sesión** de estilo Windows 11 (avatar, contraseña, lista de usuarios abajo a la
  izquierda, red y apagado abajo a la derecha).
- El demonio (root) comprueba la contraseña contra `/etc/shadow` con `crypt()` (yescrypt), con
  espera creciente tras cada fallo, y abre la sesión con `setsid`, `initgroups`, `setgid`/`setuid` y
  `/run/user/UID`; al cerrar sesión vuelve a la pantalla de bloqueo.
- `/etc/buzz-dm.conf`: `autologin=usuario` entra solo **una vez por arranque** (cerrar sesión no
  vuelve a entrar solo). Lo cambian el instalador, Configuración → Cuentas y `badmin autologin`.
- Si no hay GPU (`/dev/dri`), buzz-shell o el usuario `buzzdm`, o si la interfaz falla tres veces
  seguidas, vuelve a `agetty` en modo texto. Registro: `/var/log/buzz-dm.log`.
- La instalación mínima no lo usa: al quitar `buzz-desktop` se restaura la línea de `agetty`.

**`bpower`** (`root:video 4750`) permite apagar y reiniciar a los usuarios del escritorio (grupo
`video`) sin ser root: solo acepta `poweroff` y `reboot`. Lo usan el menú Inicio y la pantalla de
inicio de sesión.

## Apps

| App | Diseño | Qué hace |
|---|---|---|
| Explorador de archivos (`buzz-files`) | Explorador de Windows 11 | Barra de dirección con migas, Atrás/Adelante/Arriba, buscador; barra de comandos (nueva carpeta, cortar, copiar, pegar, cambiar nombre, eliminar, ordenar, vista); panel de navegación (Inicio, Escritorio, Descargas…, Este equipo); vista Detalles o Iconos |
| Tienda (`buzz-store`) | Tienda de Windows 11 | Carril lateral (Inicio, Explorar, Biblioteca), buscador centrado, banner, tarjetas por categoría, ficha de cada paquete con Instalar/Desinstalar/Actualizar; Biblioteca con actualizaciones |
| Administrador de tareas (`buzz-monitor`, `buzz-services`) | Administrador de tareas de Windows 11 | Procesos (Aplicaciones / segundo plano, columnas de calor, Finalizar tarea), Rendimiento (gráficas de CPU y memoria), Usuarios y Servicios (iniciar, detener, reiniciar, automático/manual) |
| Configuración (`buzz-settings`) | Configuración de Windows 11 | Ver la tabla siguiente |
| Recortes (`buzz-snip`) | Recortes de Windows 11 | Nuevo recorte (rectángulo, ventana, pantalla) con retraso de 0/3/5/10 s, vista previa, copiar, guardar como, recortes recientes |
| Instalador (`buzz-installer`) | Configuración inicial (OOBE) de Windows 11 | Probar o instalar; teclado, tipo, zona horaria, disco, usuario, resumen |

## Paquetes populares

Además del escritorio, el repositorio `core` trae los programas más usados (recetas en `buzzos/recipes/`,
generadas por `tools/gen-popular-recipes.py` a partir de BLFS):

| Preinstalados | Solo en el repositorio (`bpm install …` o la Tienda) |
|---|---|
| `ca-certificates`, `curl`, `wget`, `git`, `openssh`, `sudo`, `nano`, `htop`, `zip`, `libarchive` (`unzip`, `bsdtar`), `wpa_supplicant`, `iw`, `wireless-regdb`, `linux-firmware-wifi`, `alsa-utils` | `mpv`, `ffmpeg` (+ x264, libvpx, dav1d, opus, vorbis, lame, libass…), `tmux`, `rsync`, `jq`, `tree` |

- **sudo**: los usuarios del grupo `wheel` (el que crea el instalador) pueden usarlo.
- **SSH**: el servidor no arranca solo: `sudo bsvc enable sshd && sudo bsvc start sshd`.
- **WiFi** (Intel, Realtek, MediaTek, Atheros y Broadcom): desde **Configuración › Red e Internet**, o a mano:
  `wpa_passphrase "MiRed" "contraseña" | sudo tee /etc/wpa_supplicant/wpa_supplicant-wlan0.conf`,
  luego `sudo bsvc enable wpa && sudo bsvc start wpa`; dhcpcd obtiene la IP solo.

## Navegador (Brave)

`brave-browser` viene preinstalado con el escritorio y anclado en la barra; está también en el repositorio `core`.
Es el binario oficial para Linux (receta en `buzzos/recipes/brave-browser`, verificada por SHA-256); las bibliotecas que
necesita (GTK 3 solo para Wayland, GLib, NSS, Pango, CUPS cliente, X11 cliente…) se compilan desde fuente.

- **Actualizar Brave**: cambia `BRAVE` y la suma `sha` en `tools/gen-brave-recipes.py`, ejecútalo, compila la ISO y publica.
  Brave no se actualiza solo: las versiones nuevas llegan a los equipos por `bpm upgrade`.
- **Aislamiento**: usa el ayudante setuid `chrome-sandbox`. Nunca se abre con `--no-sandbox`, por eso no arranca como root
  (tampoco en la sesión de prueba de la ISO, que es root).
- HTML, PDF e imágenes se abren en Brave desde Archivos y con `xdg-open`.
- **Quitarlo**: `sudo bpm remove --cascade brave-browser`.

## Archivos comprimidos (`buzz-archive`)

Abre, comprueba y extrae ZIP, 7z, RAR, TAR (gz, xz, bz2, zst), ISO, CAB, DEB, RPM y BPK; crea ZIP (con contraseña si
quieres), 7z y TAR. En el Explorador: doble clic, «Extraer todo…» y «Comprimir…».

- Al extraer nunca sobrescribe, ni sale de la carpeta elegida (`..`, rutas absolutas o enlaces trampa), ni conserva setuid.
- Los RAR y 7z **cifrados** no se pueden abrir (libarchive no los admite); la app lo dice.

## Escritorio remoto (`buzz-rdp`, proyecto `buzzos-rdp/`)

Cliente y servidor RDP en Rust (IronRDP), compatibles con Windows.

- **Conectarse a otro equipo**: «Conexión a Escritorio remoto» (o `buzz-rdp EQUIPO[:PUERTO]`, o un archivo `.rdp`). Windows
  o BuzzOS, pantalla completa, portapapeles de texto y sonido. A pantalla completa todo el teclado va al otro equipo; se sale
  con Ctrl+Alt+Intro o con la barra de arriba. Las contraseñas no se guardan. La primera vez enseña la huella del certificado y, si
  luego cambia, avisa. En Windows hace falta una edición Pro o superior con el Escritorio remoto activado.
- **Dejar que se conecten a este**: Configuración › Sistema › Escritorio remoto. **Viene apagado.** Comparte la sesión abierta
  (puerto 3389) con tu usuario y una contraseña propia de acceso remoto, distinta de la de la cuenta. Exige NLA: nadie ve nada
  ni interrumpe una sesión sin autenticarse. Quien esté delante ve un aviso al conectarse y al desconectarse alguien.
  También por terminal: `buzz-rdpd --enable` (contraseña por la entrada estándar), `--disable`, `--status`.
- La configuración está en `~/.config/buzzos/remote/` (0700; la contraseña de acceso remoto se guarda ahí porque NLA la necesita).
- **Límites del servidor**: solo con la sesión abierta (no en la pantalla de inicio), resolución de la pantalla de este equipo y
  sin sonido. Desde fuera de tu red usa una VPN; no abras el puerto en el router.
- **Prueba**: `scripts/test-all.sh rdp` (dos VMs; con `BUZZ_FRDP=/carpeta` usa además FreeRDP como contraparte independiente).

## Configuración (`buzz-settings`)

Tarjeta de usuario, buscador de configuraciones y siete categorías con filas desplegables
(`buzz-settings --page network|display|sound|power|storage|remote|apps|updates|…` abre una directamente):

| Página | Qué hace | Dónde lo guarda |
|---|---|---|
| Sistema | Nombre del equipo; enlaces a Información, Fecha y hora, Teclado | `/etc/hostname` |
| Sistema › Información | Especificaciones del dispositivo y de BuzzOS | — |
| Sistema › Pantalla | Brillo, luz nocturna y resolución (con «¿Mantener los cambios?» y vuelta atrás a los 15 s) | `/etc/sysconfig/brightness`, `~/.config/buzz-shell/display` |
| Sistema › Sonido | Dispositivo de salida, volumen, silencio, tono de prueba, micrófono | ALSA, `~/.asoundrc` |
| Sistema › Energía | Apagar la pantalla / suspender tras N minutos, modo de energía (eficiencia, equilibrado, rendimiento), batería | `~/.config/buzz-shell/power`, `/etc/sysconfig/power-profile` |
| Sistema › Almacenamiento | Uso de cada disco, reparto del espacio, limpiar archivos temporales y paquetes descargados | — |
| Red e Internet | Estado; Wi-Fi (buscar, conectar con contraseña, olvidar, apagar); Ethernet; propiedades (IP, MAC, puerta de enlace, DNS, tráfico); IP automática o manual y DNS propios | `/etc/wpa_supplicant/`, `/etc/dhcpcd.conf` |
| Personalización | Fondo (miniaturas o PNG propio), colores (8 colores de énfasis) y tema de iconos; todo en caliente | `~/.config/buzz-shell/{accent,wallpaper,icon-theme}` |
| Personalización › Barra de tareas | Apps ancladas (interruptores) | `~/.config/buzz-shell/dock` |
| Cuentas | Usuarios, agregar cuenta (con o sin permisos de administrador), inicio de sesión automático | `useradd`, `/etc/buzz-dm.conf` |
| Hora e idioma | Zona horaria con buscador | `/etc/localtime` |
| Hora e idioma › Teclado | Distribución (consola al momento; escritorio al volver a entrar) | `/etc/sysconfig/console` |
| Aplicaciones | Paquetes instalados con su tamaño, buscador, Desinstalar (los del sistema están protegidos) | bpm |
| BuzzOS Update | Buscar e instalar actualizaciones, lista de las disponibles, repositorios | bpm |

Los cambios de sistema pasan por **`badmin`**: un ayudante `root:wheel 4750` (solo lo ejecutan los
administradores) que únicamente acepta esas acciones, con validación estricta: `timezone`, `keymap`, `hostname`,
`autologin`, `useradd`, `net-ip`, `wifi-scan|connect|forget`, `link`, `brightness`, `power-profile` y
`pkg install|remove|update|upgrade|clean` (también lo usa la Tienda, así que un administrador ya no necesita abrirla como root).

Los usuarios nuevos entran en `audio,video,input,cdrom` (`/etc/default/useradd`), necesarios para el escritorio.

## Repositorios remotos: `bpm-server`

Despliegue en producción paso a paso: **[`deploy/README.md`](deploy/README.md)**. En resumen:

```
deploy/make-bundle.sh                                   # aquí: binario estático + clave PÚBLICA + config
# en el servidor (Debian/Ubuntu/Fedora/Rocky con systemd): nginx + HTTPS (Let's Encrypt) + servicio endurecido
sudo bpm-server-deploy/install-server.sh --domain paquetes.tudominio.org --email tu@correo.org
deploy/publish.sh https://paquetes.tudominio.org       # aquí: firma el índice y sube lo que falte
```

- **Firma externa** (`--trusted-keys`, la que usa el despliegue): el servidor no guarda claves privadas.
  Solo acepta un `index.toml` firmado por una clave de confianza y cuyos paquetes estén todos subidos con el
  SHA-256 correcto (`POST /api/<repo>/index` con `X-Signature`). La clave `keys/buzzos.key` **no sale nunca**
  de la máquina de construcción.
- **Firma en el servidor** (`--key`, para repositorios propios o pruebas): tras cada subida valida el `.bpk`,
  regenera `index.toml` y lo firma (ed25519) con su propia clave; los clientes necesitan su `.pub` en `/etc/bpm/keys/`.
- `GET /` muestra los repositorios y sus paquetes; nginx sirve `.bpk` e índices directamente del disco.
- `bpm update` exige firma válida en repos `http(s)` (opcional en `file://`, configurable con `signed = true/false`);
  el índice lleva el SHA-256 de cada paquete, así que la firma protege también las descargas.
- La ISO usa solo el repositorio en línea (`https://bpk.buzzster.xyz/core`); los `.bpk` no van en la ISO ni se copian al instalar.
  `BUZZ_REPO_URL=…` al compilar usa otro servidor; vacío, mete el repositorio local en la ISO (para equipos sin Internet).
- Si un paquete está en varios repositorios gana la versión más alta; a igualdad, el local.
