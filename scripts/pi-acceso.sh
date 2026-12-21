#!/bin/bash
# Da acceso temporal a esta máquina (clave ~/.ssh/pi_buzztv) a una BuzzOS TV, para diagnosticar. Pide la contraseña del usuario.
# uso: pi-acceso.sh USUARIO [IP]          quitarlo: pi-acceso.sh USUARIO IP quitar
set -e
U=${1:?usuario de la tele}; IP=${2:-$(cat "$(dirname "$0")/../.tv-ip" 2>/dev/null)}; : "${IP:?falta la IP de la tele}"; K=$(cat ~/.ssh/pi_buzztv.pub)
[[ $U =~ ^[a-z][a-z0-9_-]*$ ]] || { echo "usuario no válido"; exit 1; }
ssh-keygen -R "$IP" >/dev/null 2>&1 || true      # al reinstalar, la tele tiene otra identidad
if [ "$3" = quitar ]; then R="sudo rm -f /etc/sudoers.d/diagnostico; grep -vF '$K' ~/.ssh/authorized_keys > ~/.ssh/n; mv ~/.ssh/n ~/.ssh/authorized_keys; echo 'Acceso retirado'"
else R="umask 077; mkdir -p ~/.ssh; grep -qsF '$K' ~/.ssh/authorized_keys || echo '$K' >> ~/.ssh/authorized_keys; echo '$U ALL=(ALL) NOPASSWD: ALL' | sudo tee /etc/sudoers.d/diagnostico >/dev/null && sudo chmod 440 /etc/sudoers.d/diagnostico && sudo visudo -cq && cat /etc/buzzos-pi && echo 'Acceso concedido'"; fi
exec ssh -t -o StrictHostKeyChecking=accept-new "$U@$IP" "$R"
