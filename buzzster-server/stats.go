package main

import (
	"crypto/hmac"
	"crypto/rand"
	"crypto/sha256"
	"crypto/subtle"
	"database/sql"
	"encoding/csv"
	"fmt"
	"html/template"
	"net"
	"net/http"
	"regexp"
	"strings"
	"time"
)

// Instalaciones y tiendas. Del equipo solo llega un resumen (SHA-256) de su hardware, y aquí se guarda otro hecho con la clave del
// servidor: con la base de datos en la mano no se puede saber de qué equipo es cada fila. La dirección de red se guarda igual.
const statsSchema = `
CREATE TABLE IF NOT EXISTS shops(
  code TEXT PRIMARY KEY, name TEXT NOT NULL, contact TEXT NOT NULL DEFAULT '', created BIGINT NOT NULL, active BOOLEAN NOT NULL DEFAULT true, cents BIGINT NOT NULL);
CREATE TABLE IF NOT EXISTS installs(
  id TEXT PRIMARY KEY, shop TEXT REFERENCES shops(code), version TEXT NOT NULL, virtual BOOLEAN NOT NULL, first BIGINT NOT NULL, last BIGINT NOT NULL,
  days INTEGER NOT NULL DEFAULT 1, net_first TEXT NOT NULL, net_last TEXT NOT NULL, paid BIGINT, cents BIGINT);
CREATE INDEX IF NOT EXISTS installs_shop ON installs(shop);
CREATE TABLE IF NOT EXISTS activity(day BIGINT PRIMARY KEY, seen BIGINT NOT NULL);
`

// condiciones para pagar: días desde la instalación y días distintos con uso
const (
	payAfter = 14
	payDays  = 3
)

var (
	shopRe = regexp.MustCompile(`^[A-HJ-NP-Z2-9]{4}-[A-HJ-NP-Z2-9]{4}$`)
	errNo  = fail{404, "shop", "Ese código de tienda no existe"}
)

func normShop(c string) string {
	c = strings.ToUpper(strings.Map(func(r rune) rune {
		if r == ' ' || r == '-' {
			return -1
		}
		return r
	}, c))
	if len(c) == 8 {
		c = c[:4] + "-" + c[4:]
	}
	return c
}
func newShop() string {
	const abc = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789" // 32 letras: sin sesgo al recortar
	b := make([]byte, 8)
	rand.Read(b)
	for i := range b {
		b[i] = abc[b[i]%32]
	}
	return string(b[:4]) + "-" + string(b[4:])
}

func (s *server) mark(kind string, b []byte) string {
	h := hmac.New(sha256.New, s.secret)
	h.Write([]byte(kind + "|"))
	h.Write(b)
	return fmt.Sprintf("%x", h.Sum(nil)[:16])
}

// la red, no el equipo: /24 en IPv4 y /48 en IPv6
func subnet(a string) []byte {
	p := net.ParseIP(a)
	if v := p.To4(); v != nil {
		return v[:3]
	}
	if len(p) == 16 {
		return p[:6]
	}
	return nil
}

func (s *server) shopGet(_ http.ResponseWriter, r *http.Request) (any, error) {
	if !s.lim.allow("shop|"+ip(r), 30, time.Hour) {
		return nil, errFast
	}
	c := normShop(r.PathValue("code"))
	var n string
	if !shopRe.MatchString(c) {
		return nil, errNo
	}
	if err := s.db.QueryRow(`SELECT name FROM shops WHERE code=$1 AND active`, c).Scan(&n); missing(err) {
		return nil, errNo
	} else if err != nil {
		return nil, err
	}
	return map[string]string{"code": c, "name": n}, nil
}

// install apunta una instalación o que sigue en uso. El equipo lo envía como mucho una vez al día
func (s *server) install(w http.ResponseWriter, r *http.Request) (any, error) {
	var q struct {
		HW            []byte
		Shop, Version string
		Virtual       bool
	}
	if err := read(w, r, 4096, &q); err != nil {
		return nil, err
	}
	if len(q.HW) != 32 || !okName(q.Version, 40) {
		return nil, errBad
	}
	if !s.lim.allow("inst|"+ip(r), 300, 24*time.Hour) {
		return nil, errFast
	}
	var shop *string
	if q.Shop != "" {
		c := normShop(q.Shop)
		var n int
		if !shopRe.MatchString(c) {
			return nil, errNo
		}
		if err := s.db.QueryRow(`SELECT COUNT(*) FROM shops WHERE code=$1 AND active`, c).Scan(&n); err != nil {
			return nil, err
		}
		if n == 0 {
			return nil, errNo
		}
		shop = &c
	}
	id, nt, now := s.mark("equipo", q.HW), s.mark("red", subnet(ip(r))), time.Now().Unix()
	// un equipo es de la primera tienda que lo instaló: reinstalar ni cambia de tienda ni vuelve a contar. Que fue virtual no se olvida
	_, err := s.db.Exec(`INSERT INTO installs(id,shop,version,virtual,first,last,net_first,net_last) VALUES($1,$2,$3,$4,$5,$5,$6,$6)
		ON CONFLICT(id) DO UPDATE SET version=excluded.version, virtual=installs.virtual OR excluded.virtual, net_last=excluded.net_last,
		days=installs.days+CASE WHEN excluded.last/86400>installs.last/86400 THEN 1 ELSE 0 END, last=GREATEST(installs.last,excluded.last)`, id, shop, q.Version, q.Virtual, now, nt)
	return map[string]bool{"ok": true}, err
}

// count guarda cuántos equipos se han usado en las últimas 24 horas, una cifra por día
func (s *server) count() error {
	now := time.Now().Unix()
	_, err := s.db.Exec(`INSERT INTO activity(day,seen) SELECT $1/86400,COUNT(*) FROM installs WHERE last/86400=$1/86400 AND NOT virtual ON CONFLICT(day) DO UPDATE SET seen=GREATEST(activity.seen,excluded.seen)`, now)
	return err
}

type shopRow struct {
	Code, Name, Contact                    string
	Active                                 bool
	Cents                                  int64
	Total, Virtual, Wait, Ready, Odd, Paid int64
	Due, Given                             int64
}

func euros(c int64) string { return fmt.Sprintf("%d,%02d €", c/100, c%100) }

// pagable: equipo de verdad, con tiempo y uso suficientes, sin pagar
const ready = `NOT i.virtual AND i.paid IS NULL AND i.last-i.first>=14*86400 AND i.days>=3` // payAfter y payDays

func (s *server) shops() ([]shopRow, error) {
	rows, err := s.db.Query(`SELECT s.code,s.name,s.contact,s.active,s.cents,COUNT(i.id),COUNT(i.id) FILTER(WHERE i.virtual),
		COUNT(i.id) FILTER(WHERE ` + ready + `),
		COUNT(i.id) FILTER(WHERE ` + ready + ` AND i.net_first=i.net_last),
		COUNT(i.id) FILTER(WHERE i.paid IS NOT NULL),COALESCE(SUM(i.cents) FILTER(WHERE i.paid IS NOT NULL),0)
		FROM shops s LEFT JOIN installs i ON i.shop=s.code GROUP BY s.code ORDER BY s.created`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []shopRow
	for rows.Next() {
		var r shopRow
		var given int64
		if err := rows.Scan(&r.Code, &r.Name, &r.Contact, &r.Active, &r.Cents, &r.Total, &r.Virtual, &r.Ready, &r.Odd, &r.Paid, &given); err != nil {
			return nil, err
		}
		r.Wait, r.Due, r.Given = r.Total-r.Virtual-r.Ready-r.Paid, r.Ready*r.Cents, given
		out = append(out, r)
	}
	return out, rows.Err()
}

func (s *server) addShop(name, contact string, cents int64) (string, error) {
	if !okName(name, 80) || contact != "" && !okName(contact, 120) || cents < 0 || cents > 100000 {
		return "", errBad
	}
	c := newShop()
	_, err := s.db.Exec(`INSERT INTO shops(code,name,contact,created,cents) VALUES($1,$2,$3,$4,$5)`, c, name, contact, time.Now().Unix(), cents)
	return c, err
}

// pay apunta como pagadas exactamente las que se vieron en pantalla: si mientras tanto ha entrado otra, no se marca ninguna
func (s *server) pay(code string, want int64) error {
	return s.tx(func(t *sql.Tx) error {
		var cents int64
		if err := t.QueryRow(`SELECT cents FROM shops WHERE code=$1 FOR UPDATE`, code).Scan(&cents); missing(err) {
			return errNo
		} else if err != nil {
			return err
		}
		r, err := t.Exec(`UPDATE installs i SET paid=$2,cents=$3 WHERE i.shop=$1 AND `+ready, code, time.Now().Unix(), cents)
		if err != nil {
			return err
		}
		if n, _ := r.RowsAffected(); n != want || n == 0 {
			return fail{409, "changed", "Las cifras han cambiado. Recarga el panel y vuelve a mirarlo"}
		}
		return nil
	})
}

// ---------------------------------------------------------------- panel

type bar struct {
	Label string
	N     int64
	H     int64
}

func (s *server) bars(q string, args ...any) ([]bar, error) {
	rows, err := s.db.Query(q, args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []bar
	var top int64 = 1
	for rows.Next() {
		var b bar
		if err := rows.Scan(&b.Label, &b.N); err != nil {
			return nil, err
		}
		top = max(top, b.N)
		out = append(out, b)
	}
	for i := range out {
		out[i].H = out[i].N * 100 / top
	}
	return out, rows.Err()
}

// admin pide la clave del panel. Sin BUZZSTER_ADMIN el panel no existe
func (s *server) admins(h handler) http.HandlerFunc {
	return s.wrap(func(w http.ResponseWriter, r *http.Request) (any, error) {
		if s.cfg.admin == "" {
			return nil, errGone
		}
		_, p, ok := r.BasicAuth()
		a, b := sha256.Sum256([]byte(p)), sha256.Sum256([]byte(s.cfg.admin))
		if !ok || subtle.ConstantTimeCompare(a[:], b[:]) != 1 {
			if ok && !s.lim.allow("admin|"+ip(r), 10, time.Hour) {
				return nil, errFast
			}
			w.Header().Set("WWW-Authenticate", `Basic realm="Buzzster", charset="UTF-8"`)
			return nil, errAuth
		}
		// otra web no puede pulsar los botones por ti
		if r.Method != "GET" && r.Header.Get("Sec-Fetch-Site") != "same-origin" {
			return nil, errBad
		}
		w.Header().Set("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; frame-ancestors 'none'")
		w.Header().Set("Referrer-Policy", "no-referrer")
		return h(w, r)
	})
}

func (s *server) panel(w http.ResponseWriter, _ *http.Request) (any, error) {
	if err := s.count(); err != nil {
		return nil, err
	}
	var d struct {
		Total, Active7, Active30, Virtual, Users, Due, Given int64
		Shops                                                []shopRow
		Days, Versions, Months                               []bar
		After, Use                                           int
	}
	d.After, d.Use = payAfter, payDays
	now := time.Now().Unix()
	err := s.db.QueryRow(`SELECT COUNT(*) FILTER(WHERE NOT virtual),COUNT(*) FILTER(WHERE NOT virtual AND last>$1),COUNT(*) FILTER(WHERE NOT virtual AND last>$2),COUNT(*) FILTER(WHERE virtual),(SELECT COUNT(*) FROM users) FROM installs`, now-7*86400, now-30*86400).Scan(&d.Total, &d.Active7, &d.Active30, &d.Virtual, &d.Users)
	if err != nil {
		return nil, err
	}
	if d.Shops, err = s.shops(); err != nil {
		return nil, err
	}
	for _, x := range d.Shops {
		d.Due, d.Given = d.Due+x.Due, d.Given+x.Given
	}
	if d.Days, err = s.bars(`SELECT to_char(to_timestamp(g.d*86400) AT TIME ZONE 'UTC','DD/MM'),COALESCE(a.seen,0) FROM generate_series($1::bigint-29,$1::bigint) g(d) LEFT JOIN activity a ON a.day=g.d ORDER BY g.d`, now/86400); err != nil {
		return nil, err
	}
	if d.Versions, err = s.bars(`SELECT version,COUNT(*) FROM installs WHERE NOT virtual AND last>$1 GROUP BY version ORDER BY 2 DESC LIMIT 10`, now-30*86400); err != nil {
		return nil, err
	}
	if d.Months, err = s.bars(`SELECT * FROM (SELECT to_char(to_timestamp(first) AT TIME ZONE 'UTC','YYYY-MM') m,COUNT(*) FROM installs WHERE NOT virtual GROUP BY 1 ORDER BY 1 DESC LIMIT 12) x ORDER BY m`); err != nil {
		return nil, err
	}
	w.Header().Set("Content-Type", "text/html; charset=utf-8")
	return nil, panelPage.Execute(w, d)
}

func (s *server) panelPost(w http.ResponseWriter, r *http.Request) (any, error) {
	r.Body = http.MaxBytesReader(w, r.Body, 8192)
	if r.ParseForm() != nil {
		return nil, errBad
	}
	var err error
	code := normShop(r.PostFormValue("code"))
	switch r.PostFormValue("do") {
	case "add":
		var e float64
		if _, x := fmt.Sscan(strings.Replace(r.PostFormValue("euros"), ",", ".", 1), &e); x != nil || !(e >= 0 && e <= 1000) {
			return nil, errBad
		}
		_, err = s.addShop(strings.TrimSpace(r.PostFormValue("name")), strings.TrimSpace(r.PostFormValue("contact")), int64(e*100+0.5))
	case "pay":
		err = s.pay(code, num(r.PostFormValue("n"), -1))
	case "toggle":
		_, err = s.db.Exec(`UPDATE shops SET active=NOT active WHERE code=$1`, code)
	default:
		err = errBad
	}
	if err != nil {
		return nil, err
	}
	http.Redirect(w, r, "/panel", http.StatusSeeOther)
	return nil, nil
}

// panelCSV: una línea por instalación de tienda, para cuadrar los pagos
func (s *server) panelCSV(w http.ResponseWriter, _ *http.Request) (any, error) {
	rows, err := s.db.Query(`SELECT s.name,s.code,i.id,i.version,i.virtual,i.first,i.last,i.days,i.net_first=i.net_last,COALESCE(i.paid,0),COALESCE(i.cents,0),` + ready + ` FROM installs i JOIN shops s ON s.code=i.shop ORDER BY s.name,i.first`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	w.Header().Set("Content-Type", "text/csv; charset=utf-8")
	w.Header().Set("Content-Disposition", `attachment; filename="instalaciones.csv"`)
	c := csv.NewWriter(w)
	c.Write([]string{"tienda", "código", "equipo", "versión", "instalado", "último uso", "días con uso", "estado", "misma red que al instalar", "pagado el", "importe"})
	day := func(t int64) string {
		if t == 0 {
			return ""
		}
		return time.Unix(t, 0).Format("2006-01-02")
	}
	for rows.Next() {
		var n, code, id, v string
		var virt, same, ok bool
		var first, last, days, paid, cents int64
		if err := rows.Scan(&n, &code, &id, &v, &virt, &first, &last, &days, &same, &paid, &cents, &ok); err != nil {
			return nil, err
		}
		st, red, imp := "en espera", "no", ""
		switch {
		case virt:
			st = "máquina virtual"
		case paid > 0:
			st, imp = "pagado", euros(cents)
		case ok:
			st = "pagable"
		}
		if same {
			red = "sí"
		}
		// una hoja de cálculo no debe tomar el texto por una fórmula
		safe := func(t string) string {
			if t != "" && strings.ContainsRune("=+-@\t", rune(t[0])) {
				return "'" + t
			}
			return t
		}
		c.Write([]string{safe(n), code, id, safe(v), day(first), day(last), fmt.Sprint(days), st, red, day(paid), imp})
	}
	c.Flush()
	return nil, rows.Err()
}

var panelPage = template.Must(template.New("p").Funcs(template.FuncMap{"euros": euros}).Parse(`<!doctype html><html lang="es"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Panel de Buzzster</title>
<style>body{font:15px system-ui,sans-serif;background:#202020;color:#fff;margin:0 auto;padding:24px;max-width:1100px}h1{font-size:24px}h2{font-size:17px;margin-top:32px}.k{display:grid;grid-template-columns:repeat(auto-fit,minmax(150px,1fr));gap:8px}.c{background:#2b2b2b;border:1px solid #3a3a3a;border-radius:8px;padding:14px}.c b{display:block;font-size:26px;font-weight:600}.m,small{color:#c5c5c5}.b{display:flex;align-items:flex-end;gap:3px;height:130px}.b div{flex:1;background:#4cc2ff;min-height:1px;border-radius:2px 2px 0 0}.x{display:flex;justify-content:space-between;font-size:12px;color:#c5c5c5}.t{overflow-x:auto}table{border-collapse:collapse;width:100%}td,th{text-align:left;padding:8px;border-bottom:1px solid #3a3a3a;vertical-align:top}.n{text-align:right;font-variant-numeric:tabular-nums}form{display:inline}button,input{font:inherit;padding:6px 12px;border-radius:4px;border:1px solid #4a4a4a;background:#2d2d2d;color:#fff}button.p{background:#4cc2ff;color:#000;border:0}code{font-size:15px}a{color:#4cc2ff}.w{color:#f2c811}.off{opacity:.5}</style>
<h1>BuzzOS en números</h1><div class="k"><div class="c"><b>{{.Total}}</b>equipos instalados</div><div class="c"><b>{{.Active7}}</b>usados en 7 días</div><div class="c"><b>{{.Active30}}</b>usados en 30 días</div><div class="c"><b>{{.Users}}</b>cuentas de Buzzster</div><div class="c"><b>{{euros .Due}}</b>pendiente de pagar</div><div class="c"><b>{{euros .Given}}</b>ya pagado</div></div>
<p class="m">Solo cuentan los equipos de tiendas y los que han aceptado enviar estadísticas. {{.Virtual}} máquinas virtuales no se cuentan.</p>
<h2>Equipos usados cada día</h2><div class="c"><div class="b">{{range .Days}}<div style="height:{{.H}}%" title="{{.Label}}: {{.N}}"></div>{{end}}</div><div class="x"><span>{{(index .Days 0).Label}}</span><span>hoy</span></div></div>
<h2>Tiendas</h2><div class="t"><table><tr><th>Tienda<th>Código<th class="n">Por equipo<th class="n">Instalados<th class="n">En espera<th class="n">Pagables<th class="n">Pagados<th></tr>
{{range .Shops}}<tr{{if not .Active}} class="off"{{end}}><td>{{.Name}}<br><small>{{.Contact}}</small><td><code>{{.Code}}</code><td class="n">{{euros .Cents}}<td class="n">{{.Total}}{{if .Virtual}}<br><small>{{.Virtual}} virtuales</small>{{end}}<td class="n">{{.Wait}}<td class="n">{{.Ready}}{{if .Odd}}<br><small class="w">{{.Odd}} a revisar</small>{{end}}<td class="n">{{.Paid}}<br><small>{{euros .Given}}</small><td>{{if .Ready}}<form method="post"><input type="hidden" name="do" value="pay"><input type="hidden" name="code" value="{{.Code}}"><input type="hidden" name="n" value="{{.Ready}}"><button class="p">Marcar {{euros .Due}} como pagado</button></form> {{end}}<form method="post"><input type="hidden" name="do" value="toggle"><input type="hidden" name="code" value="{{.Code}}"><button>{{if .Active}}Desactivar{{else}}Activar{{end}}</button></form>{{else}}<tr><td colspan="8" class="m">Todavía no hay tiendas.{{end}}</table></div>
<p class="m">Un equipo es pagable a los {{.After}} días de instalarse si se ha usado al menos {{.Use}} días distintos. «A revisar»: sigue en la misma red en la que se instaló, quizá no ha salido de la tienda. El panel solo lleva la cuenta; los pagos los haces tú.</p>
<form method="post"><input type="hidden" name="do" value="add"><input name="name" placeholder="Nombre de la tienda" required maxlength="80"> <input name="contact" placeholder="Contacto" maxlength="120"> <input name="euros" value="10" size="5" aria-label="Euros por equipo"> € <button class="p">Añadir tienda</button></form> · <a href="/panel/instalaciones.csv">Descargar CSV</a>
<h2>Instalaciones por mes</h2><table>{{range .Months}}<tr><td>{{.Label}}<td class="n">{{.N}}{{else}}<tr><td class="m">Sin datos todavía.{{end}}</table><h2>Versiones en uso</h2><table>{{range .Versions}}<tr><td>{{.Label}}<td class="n">{{.N}}{{else}}<tr><td class="m">Sin datos todavía.{{end}}</table></html>`))
