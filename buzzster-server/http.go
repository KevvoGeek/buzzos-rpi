package main

import (
	"crypto/hmac"
	"crypto/rand"
	"crypto/sha256"
	"crypto/subtle"
	"database/sql"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"math/big"
	"net"
	"net/http"
	"net/mail"
	"regexp"
	"strconv"
	"strings"
	"sync"
	"time"
	"unicode"
	"unicode/utf8"
)

// fail es un error que se le cuenta al usuario
type fail struct {
	code int
	id   string
	msg  string
}

func (f fail) Error() string { return f.msg }

var (
	errAuth   = fail{401, "login", "El correo o la contraseña no son correctos"}
	errToken  = fail{401, "token", "La sesión ha caducado o se ha cerrado desde otro equipo"}
	errFast   = fail{429, "wait", "Demasiados intentos. Espera unos minutos"}
	errBad    = fail{400, "bad", "Petición no válida"}
	errVerify = fail{403, "verify", "Antes tienes que confirmar tu correo"}
	errFull   = fail{507, "full", "No queda espacio en tu cuenta"}
	errGone   = fail{404, "none", "No existe"}
)

type who struct {
	user, device string
	verified     bool
}
type handler func(http.ResponseWriter, *http.Request) (any, error)
type authed func(http.ResponseWriter, *http.Request, who) (any, error)

func (s *server) wrap(h handler) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Cache-Control", "no-store")
		w.Header().Set("X-Content-Type-Options", "nosniff")
		v, err := h(w, r)
		if err != nil {
			var f fail
			if !errors.As(err, &f) {
				// al registro va la ruta y el fallo, nunca lo enviado
				log.Printf("%s %s: %v", r.Method, r.Pattern, err)
				f = fail{500, "server", "Fallo del servidor"}
			}
			reply(w, f.code, map[string]string{"error": f.id, "message": f.msg})
			return
		}
		if v != nil {
			reply(w, 200, v)
		}
	}
}

func reply(w http.ResponseWriter, code int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(code)
	json.NewEncoder(w).Encode(v)
}

func (s *server) auth(verified bool, h authed) http.HandlerFunc {
	return s.wrap(func(w http.ResponseWriter, r *http.Request) (any, error) {
		t, ok := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
		raw, err := hex.DecodeString(t)
		if !ok || err != nil || len(raw) != 32 {
			return nil, errToken
		}
		var u who
		var seen int64
		err = s.db.QueryRow(`SELECT d.uid,d.id,d.seen,u.verified FROM devices d JOIN users u ON u.id=d.uid WHERE d.token=$1`, hash(raw)).Scan(&u.user, &u.device, &seen, &u.verified)
		if missing(err) {
			return nil, errToken
		}
		if err != nil {
			return nil, err
		}
		if now := time.Now().Unix(); now-seen > 300 {
			s.db.Exec(`UPDATE devices SET seen=$1 WHERE id=$2`, now, u.device)
		}
		if verified && !u.verified {
			return nil, errVerify
		}
		return h(w, r, u)
	})
}

func (s *server) routes() http.Handler {
	m := http.NewServeMux()
	m.HandleFunc("GET /v1/info", s.wrap(func(http.ResponseWriter, *http.Request) (any, error) {
		return map[string]any{"name": "Buzzster", "register": s.cfg.register == "open", "mail": s.mail != nil}, nil
	}))
	m.HandleFunc("POST /v1/prelogin", s.wrap(s.prelogin))
	m.HandleFunc("POST /v1/register", s.wrap(s.register))
	m.HandleFunc("POST /v1/login", s.wrap(s.login))
	m.HandleFunc("POST /v1/recover", s.wrap(s.recover))
	m.HandleFunc("PUT /v1/recover", s.wrap(s.recoverSet))
	m.HandleFunc("POST /v1/reports", s.wrap(s.report))
	m.HandleFunc("GET /v1/me", s.auth(false, s.me))
	m.HandleFunc("DELETE /v1/me", s.auth(false, s.deleteMe))
	m.HandleFunc("POST /v1/verify", s.auth(false, s.verify))
	m.HandleFunc("POST /v1/verify/send", s.auth(false, s.verifySend))
	m.HandleFunc("PUT /v1/password", s.auth(false, s.password))
	m.HandleFunc("GET /v1/devices", s.auth(false, s.devices))
	m.HandleFunc("DELETE /v1/devices/{id}", s.auth(false, s.deviceDel))
	m.HandleFunc("POST /v1/devices/{id}/signal", s.auth(true, s.signal))
	m.HandleFunc("GET /v1/events", s.auth(true, s.events))
	m.HandleFunc("GET /v1/relay/{room}", s.auth(true, s.relayOpen))
	m.HandleFunc("GET /v1/items/{col}", s.auth(true, s.itemsGet))
	m.HandleFunc("PUT /v1/items/{col}/{id}", s.auth(true, s.itemPut))
	m.HandleFunc("DELETE /v1/items/{col}/{id}", s.auth(true, s.itemPut))
	m.HandleFunc("GET /v1/health", s.wrap(func(http.ResponseWriter, *http.Request) (any, error) {
		return map[string]bool{"ok": true}, s.db.Ping()
	}))
	m.HandleFunc("GET /v1/shops/{code}", s.wrap(s.shopGet))
	m.HandleFunc("POST /v1/installs", s.wrap(s.install))
	m.HandleFunc("GET /panel", s.admins(s.panel))
	m.HandleFunc("POST /panel", s.admins(s.panelPost))
	m.HandleFunc("GET /panel/instalaciones.csv", s.admins(s.panelCSV))
	m.HandleFunc("GET /v1/blobs", s.auth(true, s.blobList))
	m.HandleFunc("PUT /v1/blobs/{id}", s.auth(true, s.blobPut))
	m.HandleFunc("GET /v1/blobs/{id}", s.auth(true, s.blobGet))
	m.HandleFunc("DELETE /v1/blobs/{id}", s.auth(true, s.blobDel))
	return m
}

// ---------------------------------------------------------------- ayudas

func hash(b []byte) []byte      { h := sha256.Sum256(b); return h[:] }
func same(a, b []byte) bool     { return subtle.ConstantTimeCompare(a, b) == 1 }
func newID() string             { b := make([]byte, 16); rand.Read(b); return hex.EncodeToString(b) }
func normEmail(e string) string { return strings.ToLower(strings.TrimSpace(e)) }

func okEmail(e string) bool {
	a, err := mail.ParseAddress(e)
	return err == nil && a.Address == e && len(e) <= 254 && !strings.ContainsFunc(e, func(r rune) bool { return unicode.IsControl(r) || unicode.IsSpace(r) })
}

// Nombres visibles: sin saltos ni caracteres que den la vuelta al texto
func okName(n string, max int) bool {
	return n != "" && utf8.ValidString(n) && utf8.RuneCountInString(n) <= max && !strings.ContainsFunc(n, func(r rune) bool { return unicode.IsControl(r) || unicode.Is(unicode.Cf, r) })
}

var idRe = regexp.MustCompile(`^[0-9a-f]{32}$`)
var colRe = regexp.MustCompile(`^[a-z]{1,24}$`)

func read(w http.ResponseWriter, r *http.Request, max int64, v any) error {
	http.NewResponseController(w).SetReadDeadline(time.Now().Add(time.Minute))
	d := json.NewDecoder(http.MaxBytesReader(w, r.Body, max))
	if d.Decode(v) != nil {
		return errBad
	}
	if _, err := d.Token(); err != io.EOF {
		return errBad
	}
	return nil
}

// Detrás de Caddy la dirección real llega en X-Real-IP; si la conexión no es local, esa cabecera no vale nada
func ip(r *http.Request) string {
	h, _, _ := net.SplitHostPort(r.RemoteAddr)
	a := net.ParseIP(h)
	if a != nil && a.IsLoopback() {
		if x := net.ParseIP(r.Header.Get("X-Real-IP")); x != nil {
			a = x
		}
	}
	if a == nil {
		return h
	}
	// en IPv6 cada casa tiene una red entera
	if a.To4() == nil {
		return a.Mask(net.CIDRMask(64, 128)).String()
	}
	return a.String()
}

// limiter cuenta sucesos por clave en una ventana de tiempo
type limiter struct {
	sync.Mutex
	m map[string]*bucket
}
type bucket struct {
	n     int
	until time.Time
}

func newLimiter() *limiter { return &limiter{m: map[string]*bucket{}} }
func (l *limiter) allow(key string, max int, win time.Duration) bool {
	l.Lock()
	defer l.Unlock()
	now := time.Now()
	if len(l.m) > 50000 {
		for k, b := range l.m {
			if now.After(b.until) {
				delete(l.m, k)
			}
		}
	}
	b := l.m[key]
	if b == nil || now.After(b.until) {
		b = &bucket{until: now.Add(win)}
		l.m[key] = b
	}
	b.n++
	return b.n <= max
}
func (l *limiter) clear(key string) { l.Lock(); delete(l.m, key); l.Unlock() }

// ---------------------------------------------------------------- cuentas

type kdf struct {
	M int `json:"m"`
	T int `json:"t"`
	P int `json:"p"`
}
type keys struct {
	Salt    []byte `json:"salt"`
	Kdf     kdf    `json:"kdf"`
	Auth    []byte `json:"auth"`
	Wrapped []byte `json:"wrapped"`
}

// Las cuentas nuevas no pueden usar una derivación más floja que la normal
var stdKdf = kdf{65536, 3, 1}

func (k keys) ok() bool {
	return len(k.Salt) == 16 && len(k.Auth) == 32 && len(k.Wrapped) == 72 && k.Kdf.M >= stdKdf.M && k.Kdf.M <= 1<<20 && k.Kdf.T >= stdKdf.T && k.Kdf.T <= 20 && k.Kdf.P >= 1 && k.Kdf.P <= 8
}
func (k keys) kdfJSON() string { b, _ := json.Marshal(k.Kdf); return string(b) }

func (s *server) prelogin(w http.ResponseWriter, r *http.Request) (any, error) {
	var q struct{ Email string }
	if err := read(w, r, 4096, &q); err != nil {
		return nil, err
	}
	if !s.lim.allow("pre|"+ip(r), 60, 15*time.Minute) {
		return nil, errFast
	}
	e := normEmail(q.Email)
	var salt []byte
	var k string
	err := s.db.QueryRow(`SELECT salt,kdf FROM users WHERE email=$1`, e).Scan(&salt, &k)
	if missing(err) {
		// a un correo sin cuenta se le contesta igual, siempre con la misma sal inventada
		h := hmac.New(sha256.New, s.secret)
		h.Write([]byte(e))
		return map[string]any{"salt": h.Sum(nil)[:16], "kdf": stdKdf}, nil
	}
	if err != nil {
		return nil, err
	}
	return map[string]any{"salt": salt, "kdf": json.RawMessage(k)}, nil
}

func (s *server) register(w http.ResponseWriter, r *http.Request) (any, error) {
	var q struct {
		keys
		Email      string `json:"email"`
		Name       string `json:"name"`
		Device     string `json:"device"`
		RecAuth    []byte `json:"rec_auth"`
		RecWrapped []byte `json:"rec_wrapped"`
	}
	if err := read(w, r, 8192, &q); err != nil {
		return nil, err
	}
	if s.cfg.register != "open" {
		return nil, fail{403, "closed", "Ahora mismo no se pueden crear cuentas nuevas"}
	}
	e := normEmail(q.Email)
	q.Name = strings.TrimSpace(q.Name)
	if !okEmail(e) {
		return nil, fail{400, "email", "Ese correo no es válido"}
	}
	if !okName(q.Name, 60) {
		return nil, fail{400, "name", "Ese nombre no es válido"}
	}
	if !q.ok() || len(q.RecAuth) != 32 || len(q.RecWrapped) != 72 || !okName(q.Device, 60) {
		return nil, errBad
	}
	if !s.lim.allow("reg|"+ip(r), 10, time.Hour) {
		return nil, errFast
	}
	id, now := newID(), time.Now().Unix()
	var d map[string]any
	err := s.tx(func(t *sql.Tx) error {
		var n int
		if err := t.QueryRow(`SELECT COUNT(*) FROM users WHERE email=$1`, e).Scan(&n); err != nil {
			return err
		}
		if n > 0 {
			return fail{409, "taken", "Ya hay una cuenta con ese correo"}
		}
		_, err := t.Exec(`INSERT INTO users(id,email,name,created,verified,salt,kdf,auth,wrapped,rec_auth,rec_wrapped,quota) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)`,
			id, e, q.Name, now, s.mail == nil, q.Salt, q.kdfJSON(), hash(q.Auth), q.Wrapped, hash(q.RecAuth), q.RecWrapped, s.cfg.quota)
		if repeated(err) {
			return fail{409, "taken", "Ya hay una cuenta con ese correo"}
		}
		if err != nil {
			return err
		}
		d, err = newDevice(t, id, q.Device)
		return err
	})
	if err != nil {
		return nil, err
	}
	if s.mail != nil {
		if err := s.sendCode(id, e); err != nil {
			log.Printf("correo de verificación: %v", err)
		}
	}
	d["name"], d["verified"] = q.Name, s.mail == nil
	return d, nil
}

func newDevice(t *sql.Tx, user, name string) (map[string]any, error) {
	tok := make([]byte, 32)
	rand.Read(tok)
	id, now := newID(), time.Now().Unix()
	// como mucho 50 equipos: sale el que lleva más sin usarse
	if _, err := t.Exec(`DELETE FROM devices WHERE uid=$1 AND id NOT IN (SELECT id FROM devices WHERE uid=$1 ORDER BY seen DESC LIMIT 49)`, user); err != nil {
		return nil, err
	}
	_, err := t.Exec(`INSERT INTO devices(id,uid,token,name,created,seen) VALUES($1,$2,$3,$4,$5,$6)`, id, user, hash(tok), name, now, now)
	return map[string]any{"token": hex.EncodeToString(tok), "device": id, "user": user}, err
}

// check comprueba una clave de acceso con límite de intentos
func (s *server) check(r *http.Request, email, col string, auth []byte) (id string, err error) {
	k := ip(r) + "|" + email
	if !s.lim.allow("login|"+k, 10, 15*time.Minute) || !s.lim.allow("login|"+ip(r), 60, 15*time.Minute) || !s.lim.allow("login|"+email, 200, time.Hour) {
		return "", errFast
	}
	var h []byte
	err = s.db.QueryRow(`SELECT id,`+col+` FROM users WHERE email=$1`, email).Scan(&id, &h)
	if err != nil && !missing(err) {
		return "", err
	}
	if !same(h, hash(auth)) || err != nil {
		return "", errAuth
	}
	s.lim.clear("login|" + k)
	return id, nil
}

func (s *server) login(w http.ResponseWriter, r *http.Request) (any, error) {
	var q struct {
		Email, Device string
		Auth          []byte
	}
	if err := read(w, r, 4096, &q); err != nil {
		return nil, err
	}
	if !okName(q.Device, 60) {
		return nil, errBad
	}
	id, err := s.check(r, normEmail(q.Email), "auth", q.Auth)
	if err != nil {
		return nil, err
	}
	return s.enter(id, q.Device)
}

func (s *server) enter(id, device string) (any, error) {
	var d map[string]any
	err := s.tx(func(t *sql.Tx) (err error) {
		if d, err = newDevice(t, id, device); err != nil {
			return
		}
		var wr []byte
		var n string
		var v bool
		err = t.QueryRow(`SELECT wrapped,name,verified FROM users WHERE id=$1`, id).Scan(&wr, &n, &v)
		d["wrapped"], d["name"], d["verified"] = wr, n, v
		return
	})
	return d, err
}

type recq struct {
	keys
	Email   string `json:"email"`
	Device  string `json:"device"`
	RecAuth []byte `json:"rec_auth"`
}

// Con el código de recuperación se obtiene la clave maestra cifrada con él…
func (s *server) recover(w http.ResponseWriter, r *http.Request) (any, error) {
	var q recq
	if err := read(w, r, 4096, &q); err != nil {
		return nil, err
	}
	id, err := s.check(r, normEmail(q.Email), "rec_auth", q.RecAuth)
	if err == errAuth {
		err = fail{401, "recovery", "El correo o el código de recuperación no son correctos"}
	}
	if err != nil {
		return nil, err
	}
	var b []byte
	err = s.db.QueryRow(`SELECT rec_wrapped FROM users WHERE id=$1`, id).Scan(&b)
	return map[string]any{"rec_wrapped": b}, err
}

// …y se pone una contraseña nueva. Las sesiones abiertas se cierran
func (s *server) recoverSet(w http.ResponseWriter, r *http.Request) (any, error) {
	var q recq
	if err := read(w, r, 8192, &q); err != nil {
		return nil, err
	}
	if !q.ok() || !okName(q.Device, 60) {
		return nil, errBad
	}
	id, err := s.check(r, normEmail(q.Email), "rec_auth", q.RecAuth)
	if err != nil {
		return nil, err
	}
	if err = s.setKeys(id, "", q.keys); err != nil {
		return nil, err
	}
	return s.enter(id, q.Device)
}

func (s *server) setKeys(id, keep string, k keys) error {
	err := s.tx(func(t *sql.Tx) error {
		if _, err := t.Exec(`UPDATE users SET salt=$1,kdf=$2,auth=$3,wrapped=$4 WHERE id=$5`, k.Salt, k.kdfJSON(), hash(k.Auth), k.Wrapped, id); err != nil {
			return err
		}
		_, err := t.Exec(`DELETE FROM devices WHERE uid=$1 AND id<>$2`, id, keep)
		return err
	})
	if err == nil {
		s.hub.drop(id, func(d string) bool { return d != keep })
		s.relay.drop(id)
	}
	return err
}

func (s *server) password(w http.ResponseWriter, r *http.Request, u who) (any, error) {
	var q struct {
		keys
		Old []byte `json:"old"`
	}
	if err := read(w, r, 8192, &q); err != nil {
		return nil, err
	}
	if !q.ok() {
		return nil, errBad
	}
	if err := s.confirm(r, u, q.Old); err != nil {
		return nil, err
	}
	return map[string]bool{"ok": true}, s.setKeys(u.user, u.device, q.keys)
}

// confirm: lo delicado pide la contraseña otra vez aunque haya sesión
func (s *server) confirm(r *http.Request, u who, auth []byte) error {
	var e string
	if err := s.db.QueryRow(`SELECT email FROM users WHERE id=$1`, u.user).Scan(&e); err != nil {
		return err
	}
	_, err := s.check(r, e, "auth", auth)
	if err == errAuth {
		return fail{403, "password", "La contraseña no es correcta"}
	}
	return err
}

func (s *server) me(_ http.ResponseWriter, _ *http.Request, u who) (any, error) {
	var e, n string
	var c, q, used int64
	if err := s.db.QueryRow(`SELECT email,name,created,quota,used FROM users WHERE id=$1`, u.user).Scan(&e, &n, &c, &q, &used); err != nil {
		return nil, err
	}
	return map[string]any{"email": e, "name": n, "created": c, "verified": u.verified, "quota": q, "used": used, "device": u.device}, nil
}

func (s *server) deleteMe(w http.ResponseWriter, r *http.Request, u who) (any, error) {
	var q struct{ Auth []byte }
	if err := read(w, r, 4096, &q); err != nil {
		return nil, err
	}
	if err := s.confirm(r, u, q.Auth); err != nil {
		return nil, err
	}
	// la cuenta desaparece ya; si S3 no contesta, sus trozos se quitan en la siguiente pasada
	err := s.tx(func(t *sql.Tx) error {
		if _, err := t.Exec(`INSERT INTO wipes(uid,at) VALUES($1,$2) ON CONFLICT DO NOTHING`, u.user, time.Now().Unix()); err != nil {
			return err
		}
		_, err := t.Exec(`DELETE FROM users WHERE id=$1`, u.user)
		return err
	})
	if err != nil {
		return nil, err
	}
	s.hub.drop(u.user, func(string) bool { return true })
	s.relay.drop(u.user)
	s.wipes(r.Context(), 0)
	return map[string]bool{"ok": true}, nil
}

// ---------------------------------------------------------------- correo

func (s *server) sendCode(id, email string) error {
	n, err := rand.Int(rand.Reader, big.NewInt(1000000))
	if err != nil {
		return err
	}
	code := fmt.Sprintf("%06d", n)
	now := time.Now().Unix()
	if _, err = s.db.Exec(`UPDATE users SET code=$1,code_until=$2,code_tries=0,code_sent=$3 WHERE id=$4`, hash([]byte(id+code)), now+1800, now, id); err != nil {
		return err
	}
	return s.mail(email, "Tu código de Buzzster: "+code, "Escribe este código para confirmar tu correo:\r\n\r\n    "+code+"\r\n\r\nCaduca en 30 minutos. Si no has creado una cuenta de Buzzster, no hagas nada.\r\n")
}

func (s *server) verifySend(_ http.ResponseWriter, _ *http.Request, u who) (any, error) {
	if u.verified || s.mail == nil {
		return map[string]bool{"ok": true}, nil
	}
	var e string
	var sent int64
	if err := s.db.QueryRow(`SELECT email,code_sent FROM users WHERE id=$1`, u.user).Scan(&e, &sent); err != nil {
		return nil, err
	}
	if time.Now().Unix()-sent < 60 || !s.lim.allow("code|"+u.user, 5, time.Hour) {
		return nil, errFast
	}
	if err := s.sendCode(u.user, e); err != nil {
		log.Printf("correo de verificación: %v", err)
		return nil, fail{502, "mail", "No se ha podido enviar el correo"}
	}
	return map[string]bool{"ok": true}, nil
}

func (s *server) verify(w http.ResponseWriter, r *http.Request, u who) (any, error) {
	var q struct{ Code string }
	if err := read(w, r, 4096, &q); err != nil {
		return nil, err
	}
	bad := fail{400, "code", "El código no es correcto o ha caducado"}
	ok := false
	err := s.tx(func(t *sql.Tx) error {
		// el intento se cuenta antes de mirar, y queda apuntado aunque falle
		if _, err := t.Exec(`UPDATE users SET code_tries=code_tries+1 WHERE id=$1`, u.user); err != nil {
			return err
		}
		var c []byte
		var until, tries int64
		if err := t.QueryRow(`SELECT COALESCE(code,''::bytea),code_until,code_tries FROM users WHERE id=$1`, u.user).Scan(&c, &until, &tries); err != nil {
			return err
		}
		if ok = len(c) == 32 && tries <= 6 && time.Now().Unix() < until && same(c, hash([]byte(u.user+strings.TrimSpace(q.Code)))); !ok {
			return nil
		}
		_, err := t.Exec(`UPDATE users SET verified=true,code=NULL WHERE id=$1`, u.user)
		return err
	})
	if err == nil && !ok && !u.verified {
		err = bad
	}
	return map[string]bool{"ok": true}, err
}

// ---------------------------------------------------------------- equipos

func (s *server) devices(_ http.ResponseWriter, _ *http.Request, u who) (any, error) {
	r, err := s.db.Query(`SELECT id,name,created,seen FROM devices WHERE uid=$1 ORDER BY seen DESC`, u.user)
	if err != nil {
		return nil, err
	}
	defer r.Close()
	out := []map[string]any{}
	for r.Next() {
		var id, n string
		var c, l int64
		if err := r.Scan(&id, &n, &c, &l); err != nil {
			return nil, err
		}
		out = append(out, map[string]any{"id": id, "name": n, "created": c, "seen": l, "online": s.hub.online(u.user, id), "this": id == u.device})
	}
	return out, r.Err()
}

func (s *server) deviceDel(_ http.ResponseWriter, r *http.Request, u who) (any, error) {
	id := r.PathValue("id")
	res, err := s.db.Exec(`DELETE FROM devices WHERE uid=$1 AND id=$2`, u.user, id)
	if err != nil {
		return nil, err
	}
	if n, _ := res.RowsAffected(); n == 0 {
		return nil, errGone
	}
	s.hub.drop(u.user, func(d string) bool { return d == id })
	s.relay.dropDevice(u.user, id)
	return map[string]bool{"ok": true}, nil
}

// ---------------------------------------------------------------- informes de fallos (sin cuenta)

func (s *server) report(w http.ResponseWriter, r *http.Request) (any, error) {
	var q struct{ App, Version, Body string }
	if err := read(w, r, 128<<10, &q); err != nil {
		return nil, err
	}
	if !okName(q.App, 60) || !okName(q.Version, 60) || q.Body == "" || !utf8.ValidString(q.Body) || strings.ContainsRune(q.Body, 0) {
		return nil, errBad
	}
	// en total, 2000 al día: nadie puede llenar el disco con informes
	if !s.lim.allow("rep|"+ip(r), 20, time.Hour) || !s.lim.allow("rep", 2000, 24*time.Hour) {
		return nil, errFast
	}
	_, err := s.db.Exec(`INSERT INTO reports(at,app,version,body) VALUES($1,$2,$3,$4)`, time.Now().Unix(), q.App, q.Version, q.Body)
	return map[string]bool{"ok": true}, err
}

func num(v string, d int64) int64 {
	n, err := strconv.ParseInt(v, 10, 64)
	if err != nil || n < 0 {
		return d
	}
	return n
}
