#!/usr/bin/env python3
# Iconos de BuzzOS TV (originales, sin logotipos de nadie). uso: tv-icons.py DIR
import sys, pathlib
O = pathlib.Path(sys.argv[1])
def g(i, a, b, x2=0, y2=1): return f'<linearGradient id="{i}" x1="0" y1="0" x2="{x2}" y2="{y2}"><stop offset="0" stop-color="{a}"/><stop offset="1" stop-color="{b}"/></linearGradient>'
def put(n, defs, body): (O / f'{n}.svg').write_text(f'<svg xmlns="http://www.w3.org/2000/svg" width="192" height="192" viewBox="0 0 96 96"><defs>{defs}</defs>{body}</svg>\n')
SH = 'fill="#000" fill-opacity=".22"'
# televisión con antena
put('tv-tdt', g('a','#eaf4ff','#a9cbf5')+g('b','#2f8cff','#0b3f9c',1),
 f'<path d="M34 10 48 25 62 10" fill="none" stroke="#d5e7ff" stroke-width="5" stroke-linecap="round" stroke-linejoin="round"/><rect x="10" y="27" width="76" height="56" rx="11" {SH}/><rect x="10" y="24" width="76" height="56" rx="11" fill="url(#a)"/><rect x="17" y="31" width="62" height="42" rx="6" fill="url(#b)"/>'
 '<path d="M41 43v18l16-9z" fill="#fff" stroke="#fff" stroke-width="3" stroke-linejoin="round"/><path d="M30 86h36" stroke="#d5e7ff" stroke-width="5" stroke-linecap="round"/>')
# claqueta
put('tv-videos', g('a','#ffe3ea','#ffb3c5')+g('b','#ff5c86','#b8214e',1),
 f'<rect x="12" y="40" width="72" height="46" rx="9" {SH}/><rect x="12" y="37" width="72" height="46" rx="9" fill="url(#b)"/><g transform="rotate(-11 14 36)"><rect x="12" y="20" width="72" height="15" rx="5" fill="url(#a)"/><path d="M24 20h11l-8 15H16zM46 20h11l-8 15H38zM68 20h11l-8 15H60z" fill="#7d1537"/></g>'
 '<path d="M41 50v20l18-10z" fill="#fff" stroke="#fff" stroke-width="4" stroke-linejoin="round"/>')
# disco y nota
put('tv-musica', g('a','#e4fff4','#8fe5c4')+g('b','#123c33','#06201a'),
 f'<circle cx="42" cy="55" r="32" {SH}/><circle cx="42" cy="52" r="32" fill="url(#b)"/><circle cx="42" cy="52" r="25" fill="none" stroke="#fff" stroke-opacity=".13" stroke-width="2"/><circle cx="42" cy="52" r="19" fill="none" stroke="#fff" stroke-opacity=".13" stroke-width="2"/><circle cx="42" cy="52" r="11" fill="#37c796"/><circle cx="42" cy="52" r="3.5" fill="#06201a"/>'
 '<path d="M62 64V22l24-7v42" fill="none" stroke="url(#a)" stroke-width="6" stroke-linejoin="round"/><path d="M62 24l24-7v10l-24 7z" fill="#c9f7e4"/><ellipse cx="55" cy="66" rx="10" ry="8" fill="url(#a)"/><ellipse cx="79" cy="59" rx="10" ry="8" fill="url(#a)"/>')
# fotos apiladas con paisaje
put('tv-fotos', g('a','#7cc8ff','#e5d1ff')+g('b','#8d5cf0','#5a2fc0'),
 f'<rect x="25" y="13" width="58" height="50" rx="8" fill="#d9c5ff" transform="rotate(9 54 38)"/><rect x="11" y="29" width="66" height="55" rx="9" {SH}/><rect x="11" y="26" width="66" height="55" rx="9" fill="#fff"/><rect x="17" y="32" width="54" height="43" rx="5" fill="url(#a)"/><circle cx="58" cy="43" r="6" fill="#ffd257"/><path d="M17 68l16-19 13 14 7-7 18 17q-1 2-4 2H22q-5 0-5-7z" fill="url(#b)"/>')
# bolsa de la tienda
put('tv-tienda', g('a','#fff3cf','#ffc94d')+g('b','#ff9d2e','#d96a00',1),
 f'<path d="M34 34V26a14 14 0 0 1 28 0v8" fill="none" stroke="#ffe7a8" stroke-width="6" stroke-linecap="round"/><path d="M19 35h58l5 43q1 10-9 10H23q-10 0-9-10z" {SH}/><path d="M19 32h58l5 43q1 10-9 10H23q-10 0-9-10z" fill="url(#a)"/>'
 '<g><rect x="32" y="43" width="14" height="14" rx="4" fill="#2f8cff"/><rect x="50" y="43" width="14" height="14" rx="4" fill="#37c796"/><rect x="32" y="61" width="14" height="14" rx="4" fill="#ff5c86"/><rect x="50" y="61" width="14" height="14" rx="4" fill="url(#b)"/></g>')
# engranaje
import math
def gear(cx, cy, r1, r2, n):
    p = []
    for i in range(n):
        for k, r in ((-.34, r1), (-.2, r2), (.2, r2), (.34, r1)):
            t = 2*math.pi*(i+k)/n; p.append(f'{cx+r*math.sin(t):.2f} {cy-r*math.cos(t):.2f}')
    return 'M' + 'L'.join(p) + 'z'
put('tv-ajustes', g('a','#f6f8fc','#a7b1c4')+g('b','#4cc2ff','#0a72c4',1),
 f'<path d="{gear(48,51,30,39,8)}" {SH} stroke="#000" stroke-opacity=".22" stroke-width="5" stroke-linejoin="round"/><path d="{gear(48,48,30,39,8)}" fill="url(#a)" stroke="url(#a)" stroke-width="5" stroke-linejoin="round"/><circle cx="48" cy="48" r="17" fill="#39414f"/><circle cx="48" cy="48" r="11" fill="url(#b)"/>')
# radio
put('tv-radio', g('a','#ffeefc','#eab4ff')+g('b','#5b2a78','#2d1040'),
 f'<path d="M26 32 68 12" stroke="#f3d3ff" stroke-width="5" stroke-linecap="round"/><circle cx="70" cy="11" r="4" fill="#fff"/><rect x="9" y="34" width="78" height="52" rx="11" {SH}/><rect x="9" y="31" width="78" height="52" rx="11" fill="url(#a)"/><circle cx="33" cy="57" r="17" fill="url(#b)"/><circle cx="33" cy="57" r="10" fill="none" stroke="#c98cff" stroke-width="2.5"/><circle cx="33" cy="57" r="4" fill="#c98cff"/>'
 '<rect x="56" y="41" width="24" height="12" rx="3.5" fill="url(#b)"/><path d="M70 42v10" stroke="#ff6b8a" stroke-width="2.5"/><circle cx="62" cy="67" r="6" fill="#8a3fb8"/><circle cx="76" cy="67" r="6" fill="#8a3fb8"/>')
# sol y nube
rays = ''.join(f'<path d="M36 6v8" transform="rotate({a} 36 36)" stroke="#ffd257" stroke-width="5" stroke-linecap="round"/>' for a in range(0,360,45))
put('tv-tiempo', g('a','#ffe27a','#ffae1f')+g('b','#ffffff','#c5dcf5'),
 rays+f'<circle cx="36" cy="36" r="16" fill="url(#a)"/><path d="M34 86a16 16 0 0 1-1-32 20 20 0 0 1 38-2 17 17 0 0 1 1 34z" {SH}/><path d="M34 83a16 16 0 0 1-1-32 20 20 0 0 1 38-2 17 17 0 0 1 1 34z" fill="url(#b)"/>')
# directo: cámara con ondas y punto rojo (nada del logotipo de Twitch)
put('tv-twitch', g('a','#f1eaff','#bda4f7')+g('b','#5a3fb0','#2c1a66',1),
 f'<path d="M20 20a40 40 0 0 1 56 0" fill="none" stroke="#d9ccff" stroke-width="5" stroke-linecap="round" stroke-opacity=".55"/><path d="M30 29a26 26 0 0 1 36 0" fill="none" stroke="#e8dfff" stroke-width="5" stroke-linecap="round"/><rect x="9" y="43" width="56" height="43" rx="10" {SH}/><path d="M69 58l14-9q5-2 5 3v25q0 5-5 3l-14-9z" fill="#d9ccff"/><rect x="9" y="40" width="56" height="43" rx="10" fill="url(#a)"/><rect x="16" y="47" width="42" height="29" rx="5" fill="url(#b)"/><circle cx="26" cy="57" r="4.5" fill="#ff4d5e"/><path d="M35 57h15M23 67h27" stroke="#cbbcff" stroke-width="3.5" stroke-linecap="round"/>')
# app sin icono propio
put('tv-app', g('a','#e9f3ff','#9fc3ee'), ''.join(f'<rect x="{x}" y="{y+2.5}" width="30" height="30" rx="8" {SH}/><rect x="{x}" y="{y}" width="30" height="30" rx="8" fill="{c}"/>' for x,y,c in ((15,15,'url(#a)'),(51,15,'#4cc2ff'),(15,51,'#4cc2ff'),(51,51,'url(#a)'))))
