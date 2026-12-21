package main

import (
	"bufio"
	"context"
	"database/sql"
	"encoding/json"
	"io"
	"log"
	"net"
	"net/http"
	"sync"
	"time"

	"github.com/minio/minio-go/v7"
)

const (
	maxItem = 256 << 10
	// un trozo de 8 MiB más lo que añade el cifrado
	maxBlob = 8<<20 + 64
)

// ---------------------------------------------------------------- registros cifrados (contraseñas, notas, índice de archivos…)

type item struct {
	ID      string `json:"id"`
	Rev     int64  `json:"rev"`
	Deleted bool   `json:"deleted,omitempty"`
	Data    []byte `json:"data,omitempty"`
}

func (s *server) itemsGet(_ http.ResponseWriter, r *http.Request, u who) (any, error) {
	col := r.PathValue("col")
	if !colRe.MatchString(col) {
		return nil, errBad
	}
	since, limit := num(r.URL.Query().Get("since"), 0), num(r.URL.Query().Get("limit"), 500)
	rows, err := s.db.Query(`SELECT id,rev,deleted,data FROM items WHERE uid=$1 AND col=$2 AND rev>$3 ORDER BY rev LIMIT $4`, u.user, col, since, min(limit, 500)+1)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	out, more, size := []item{}, false, 0
	for rows.Next() {
		var i item
		if err := rows.Scan(&i.ID, &i.Rev, &i.Deleted, &i.Data); err != nil {
			return nil, err
		}
		if int64(len(out)) == min(limit, 500) || size > 8<<20 {
			more = true
			break
		}
		size += len(i.Data)
		since = i.Rev
		out = append(out, i)
	}
	return map[string]any{"items": out, "rev": since, "more": more}, rows.Err()
}

// itemPut guarda o borra. `rev` es la versión sobre la que se hizo el cambio: si otro equipo guardó antes, se devuelve la suya (409)
func (s *server) itemPut(w http.ResponseWriter, r *http.Request, u who) (any, error) {
	col, id := r.PathValue("col"), r.PathValue("id")
	var q struct {
		Rev  int64
		Data []byte
	}
	if !colRe.MatchString(col) || !idRe.MatchString(id) {
		return nil, errBad
	}
	if err := read(w, r, maxItem*3/2, &q); err != nil {
		return nil, err
	}
	del := r.Method == "DELETE"
	if len(q.Data) > maxItem || !del && len(q.Data) == 0 {
		return nil, errBad
	}
	if del {
		q.Data = []byte{}
	}
	var old item
	var rev int64
	clash := false
	err := s.tx(func(t *sql.Tx) error {
		if err := take(t, u.user, 0, 0); err != nil { // bloquea la cuenta
			return err
		}
		err := t.QueryRow(`SELECT rev,deleted,data FROM items WHERE uid=$1 AND col=$2 AND id=$3`, u.user, col, id).Scan(&old.Rev, &old.Deleted, &old.Data)
		if err != nil && !missing(err) {
			return err
		}
		if old.Rev != q.Rev {
			old.ID, clash = id, true
			return nil
		}
		var more int64
		if missing(err) {
			more = 1
		}
		if err := take(t, u.user, int64(len(q.Data)-len(old.Data)), more); err != nil {
			return err
		}
		if err := t.QueryRow(`UPDATE users SET rev=rev+1 WHERE id=$1 RETURNING rev`, u.user).Scan(&rev); err != nil {
			return err
		}
		_, err = t.Exec(`INSERT INTO items(uid,col,id,rev,deleted,data) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(uid,col,id) DO UPDATE SET rev=excluded.rev,deleted=excluded.deleted,data=excluded.data`, u.user, col, id, rev, del, q.Data)
		return err
	})
	if err != nil {
		return nil, err
	}
	if clash {
		reply(w, 409, map[string]any{"error": "conflict", "message": "Otro equipo lo ha cambiado antes", "item": old})
		return nil, nil
	}
	s.hub.send(u.user, "", u.device, event{Type: "items", Col: col, Rev: rev})
	return map[string]int64{"rev": rev}, nil
}

// ---------------------------------------------------------------- trozos de archivo, ya cifrados

func (s *server) blobPut(w http.ResponseWriter, r *http.Request, u who) (any, error) {
	id := r.PathValue("id")
	n := r.ContentLength
	if !idRe.MatchString(id) || n <= 0 {
		return nil, errBad
	}
	if n > maxBlob {
		return nil, fail{413, "big", "El trozo es demasiado grande"}
	}
	// el hueco se reserva antes de recibir: dos subidas a la vez no pueden pasarse del límite
	err := s.tx(func(t *sql.Tx) error {
		if err := take(t, u.user, 0, 0); err != nil {
			return err
		}
		var k int
		if err := t.QueryRow(`SELECT COUNT(*) FROM blobs WHERE uid=$1 AND id=$2`, u.user, id).Scan(&k); err != nil {
			return err
		}
		if k > 0 {
			return fail{409, "exists", "Ese trozo ya existe"}
		}
		if err := take(t, u.user, n, 0); err != nil {
			return err
		}
		_, err := t.Exec(`INSERT INTO blobs(uid,id,size,created) VALUES($1,$2,$3,$4)`, u.user, id, n, time.Now().Unix())
		return err
	})
	http.NewResponseController(w).SetReadDeadline(time.Now().Add(15 * time.Minute))
	if err != nil {
		// se lee lo que está llegando: si se cortara, el equipo vería un fallo de red y no el motivo
		io.Copy(io.Discard, http.MaxBytesReader(w, r.Body, n))
		return nil, err
	}
	key := u.user + "/" + id
	body := &counted{r: http.MaxBytesReader(w, r.Body, n)}
	if err = s.s3.put(r.Context(), key, body, n); err != nil {
		// aunque el equipo ya no esté al otro lado, hay que deshacer la reserva
		ctx, stop := context.WithTimeout(context.WithoutCancel(r.Context()), 20*time.Second)
		defer stop()
		s.blobDrop(ctx, u.user, id)
		if body.err != nil {
			return nil, errBad // se cortó la subida
		}
		if minio.ToErrorResponse(err).Code == "XMinioStorageFull" {
			return nil, fail{507, "disk", "El servidor no tiene espacio libre"}
		}
		return nil, err
	}
	// la cuenta (o el trozo) pudo borrarse mientras se subía: no puede quedar nada suelto
	var k int
	if err = s.db.QueryRow(`SELECT COUNT(*) FROM blobs WHERE uid=$1 AND id=$2`, u.user, id).Scan(&k); err == nil && k == 0 {
		s.s3.del(context.WithoutCancel(r.Context()), key)
		return nil, errGone
	}
	return map[string]bool{"ok": true}, err
}

// counted distingue un corte del equipo de un fallo de S3
type counted struct {
	r   io.Reader
	err error
}

func (c *counted) Read(b []byte) (int, error) {
	n, err := c.r.Read(b)
	if err != nil && err != io.EOF {
		c.err = err
	}
	return n, err
}

func (s *server) blobGet(w http.ResponseWriter, r *http.Request, u who) (any, error) {
	id := r.PathValue("id")
	if !idRe.MatchString(id) {
		return nil, errBad
	}
	o, err := s.s3.c.GetObject(r.Context(), s.s3.name, u.user+"/"+id, minio.GetObjectOptions{})
	if err != nil {
		return nil, err
	}
	defer o.Close()
	if _, err = o.Stat(); gone(err) {
		return nil, errGone
	}
	if err != nil {
		return nil, err
	}
	w.Header().Set("Content-Type", "application/octet-stream")
	http.ServeContent(w, r, "", time.Time{}, o)
	return nil, nil
}

// blobDrop quita primero el archivo: si algo falla a medias, la ficha sigue ahí y se puede repetir
func (s *server) blobDrop(ctx context.Context, user, id string) error {
	if err := s.s3.del(ctx, user+"/"+id); err != nil {
		return err
	}
	return s.tx(func(t *sql.Tx) error {
		// siempre la cuenta antes que el trozo, como en las subidas: así no se bloquean entre sí
		if err := take(t, user, 0, 0); err != nil {
			return err
		}
		var n int64
		if err := t.QueryRow(`DELETE FROM blobs WHERE uid=$1 AND id=$2 RETURNING size`, user, id).Scan(&n); missing(err) {
			return nil
		} else if err != nil {
			return err
		}
		return take(t, user, -n, 0)
	})
}

func (s *server) blobDel(_ http.ResponseWriter, r *http.Request, u who) (any, error) {
	id := r.PathValue("id")
	if !idRe.MatchString(id) {
		return nil, errBad
	}
	return map[string]bool{"ok": true}, s.blobDrop(r.Context(), u.user, id)
}

// blobList sirve para limpiar trozos que se quedaron sin dueño (una subida que se cortó a medias)
func (s *server) blobList(_ http.ResponseWriter, _ *http.Request, u who) (any, error) {
	rows, err := s.db.Query(`SELECT id,created FROM blobs WHERE uid=$1`, u.user)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	out := map[string]int64{}
	for rows.Next() {
		var id string
		var at int64
		if err := rows.Scan(&id, &at); err != nil {
			return nil, err
		}
		out[id] = at
	}
	return map[string]any{"blobs": out, "now": time.Now().Unix()}, rows.Err()
}

// wipes quita de S3 lo de las cuentas borradas. La marca se queda una hora por si había una subida a medias
func (s *server) wipes(ctx context.Context, keep time.Duration) {
	rows, err := s.db.QueryContext(ctx, `SELECT uid,at FROM wipes`)
	if err != nil {
		log.Print(err)
		return
	}
	all := map[string]int64{}
	for rows.Next() {
		var u string
		var at int64
		if rows.Scan(&u, &at) == nil {
			all[u] = at
		}
	}
	rows.Close()
	for u, at := range all {
		if err := s.s3.wipe(ctx, u); err != nil {
			log.Printf("trozos de una cuenta borrada: %v", err)
		} else if keep > 0 && time.Since(time.Unix(at, 0)) > keep {
			s.db.ExecContext(ctx, `DELETE FROM wipes WHERE uid=$1`, u)
		}
	}
}

// sweep: cada hora, restos de cuentas borradas e informes viejos
func (s *server) sweep(ctx context.Context) {
	for {
		s.wipes(ctx, time.Hour)
		if err := s.count(); err != nil && ctx.Err() == nil {
			log.Print(err)
		}
		if _, err := s.db.ExecContext(ctx, `DELETE FROM reports WHERE at<$1`, time.Now().AddDate(0, 0, -180).Unix()); err != nil && ctx.Err() == nil {
			log.Print(err)
		}
		select {
		case <-ctx.Done():
			return
		case <-time.After(time.Hour):
		}
	}
}

// ---------------------------------------------------------------- avisos entre los equipos de una cuenta

type event struct {
	Type string `json:"type"`
	Col  string `json:"col,omitempty"`
	Rev  int64  `json:"rev,omitempty"`
	From string `json:"from,omitempty"`
	Data []byte `json:"data,omitempty"`
}
type conn struct {
	device string
	ch     chan event
	done   chan struct{}
}
type hub struct {
	sync.Mutex
	m      map[string][]*conn
	closed bool
}

func newHub() *hub { return &hub{m: map[string][]*conn{}} }
func (h *hub) add(user string, c *conn) bool {
	h.Lock()
	defer h.Unlock()
	if h.closed || len(h.m[user]) >= 60 {
		return false
	}
	h.m[user] = append(h.m[user], c)
	return true
}
func (h *hub) cut(user string, f func(*conn) bool) {
	h.Lock()
	defer h.Unlock()
	var keep []*conn
	for _, c := range h.m[user] {
		if f(c) {
			close(c.done)
		} else {
			keep = append(keep, c)
		}
	}
	if keep == nil {
		delete(h.m, user)
	} else {
		h.m[user] = keep
	}
}
func (h *hub) drop(user string, f func(string) bool) {
	h.cut(user, func(c *conn) bool { return f(c.device) })
}
func (h *hub) close() {
	h.Lock()
	h.closed = true
	var us []string
	for u := range h.m {
		us = append(us, u)
	}
	h.Unlock()
	for _, u := range us {
		h.drop(u, func(string) bool { return true })
	}
}
func (h *hub) online(user, dev string) bool {
	h.Lock()
	defer h.Unlock()
	for _, c := range h.m[user] {
		if c.device == dev {
			return true
		}
	}
	return false
}

// send avisa a un equipo (o a todos si to está vacío) menos a quien lo provocó
func (h *hub) send(user, to, from string, e event) (n int) {
	h.Lock()
	defer h.Unlock()
	for _, c := range h.m[user] {
		if c.device == from || to != "" && c.device != to {
			continue
		}
		select {
		case c.ch <- e:
			n++
		default: // va muy atrasado: al reconectar se pone al día con las versiones
		}
	}
	return
}

func (s *server) events(w http.ResponseWriter, r *http.Request, u who) (any, error) {
	c := &conn{device: u.device, ch: make(chan event, 64), done: make(chan struct{})}
	if !s.hub.add(u.user, c) {
		return nil, errFast
	}
	defer s.hub.cut(u.user, func(x *conn) bool { return x == c })
	w.Header().Set("Content-Type", "application/x-ndjson")
	w.Header().Set("X-Accel-Buffering", "no") // que nginx no los retenga
	rc := http.NewResponseController(w)
	e := json.NewEncoder(w)
	put := func(v event) bool {
		rc.SetWriteDeadline(time.Now().Add(20 * time.Second))
		return e.Encode(v) == nil && rc.Flush() == nil
	}
	if !put(event{Type: "hello"}) {
		return nil, nil
	}
	t := time.NewTicker(25 * time.Second)
	defer t.Stop()
	for {
		var v event
		select {
		case <-r.Context().Done():
			return nil, nil
		case <-c.done:
			return nil, nil
		case v = <-c.ch:
		case <-t.C:
			v = event{Type: "ping"}
		}
		if !put(v) {
			return nil, nil
		}
	}
}

func (s *server) signal(w http.ResponseWriter, r *http.Request, u who) (any, error) {
	var q struct{ Data []byte }
	if err := read(w, r, 48<<10, &q); err != nil {
		return nil, err
	}
	if len(q.Data) == 0 || len(q.Data) > 32<<10 {
		return nil, errBad
	}
	if !s.lim.allow("sig|"+u.device, 120, time.Minute) {
		return nil, errFast
	}
	if s.hub.send(u.user, r.PathValue("id"), u.device, event{Type: "signal", From: u.device, Data: q.Data}) == 0 {
		return nil, fail{404, "offline", "Ese equipo no está conectado"}
	}
	return map[string]bool{"ok": true}, nil
}

// ---------------------------------------------------------------- puente entre dos equipos de la misma cuenta
// Cuando no pueden verse directamente, se encuentran aquí. Lo que pasa va cifrado entre ellos

type side struct {
	user, device string
	c            net.Conn
	r            *bufio.Reader
	peer         chan *side
}
type relay struct {
	sync.Mutex
	wait map[string]*side
	live map[*side]struct{}
}

func newRelay() *relay { return &relay{wait: map[string]*side{}, live: map[*side]struct{}{}} }
func (l *relay) cut(f func(*side) bool) {
	l.Lock()
	defer l.Unlock()
	for k := range l.live {
		if f(k) {
			k.c.Close()
		}
	}
}
func (l *relay) drop(user string) { l.cut(func(s *side) bool { return s.user == user }) }
func (l *relay) dropDevice(user, dev string) {
	l.cut(func(s *side) bool { return s.user == user && s.device == dev })
}

func (s *server) relayOpen(w http.ResponseWriter, r *http.Request, u who) (any, error) {
	room := r.PathValue("room")
	if !idRe.MatchString(room) || r.Header.Get("Upgrade") != "buzz-relay" {
		return nil, errBad
	}
	l := s.relay
	l.Lock()
	n := 0
	for k := range l.live {
		if k.user == u.user {
			n++
		}
	}
	l.Unlock()
	if n >= 16 {
		return nil, errFast
	}
	c, rw, err := http.NewResponseController(w).Hijack()
	if err != nil {
		return nil, err
	}
	defer c.Close()
	c.SetDeadline(time.Time{})
	me := &side{u.user, u.device, c, rw.Reader, make(chan *side, 1)}
	key := u.user + room
	l.Lock()
	l.live[me] = struct{}{}
	other := l.wait[key]
	if other != nil {
		delete(l.wait, key)
		other.peer <- me
	} else {
		l.wait[key] = me
	}
	l.Unlock()
	defer func() { l.Lock(); delete(l.live, me); l.Unlock() }()
	if other == nil {
		select {
		case other = <-me.peer:
		case <-time.After(40 * time.Second):
			l.Lock()
			if l.wait[key] == me {
				delete(l.wait, key)
			}
			l.Unlock()
			// pudo llegar justo ahora
			select {
			case other = <-me.peer:
			default:
				return nil, nil
			}
		}
	}
	c.SetWriteDeadline(time.Now().Add(20 * time.Second))
	if _, err = io.WriteString(c, "HTTP/1.1 101 Switching Protocols\r\nUpgrade: buzz-relay\r\nConnection: Upgrade\r\n\r\n"); err != nil {
		other.c.Close()
		return nil, nil
	}
	// cada lado copia lo que recibe hacia el otro; el primero que termina cierra los dos. Dos minutos sin nada: fuera
	b := make([]byte, 64<<10)
	for {
		c.SetReadDeadline(time.Now().Add(2 * time.Minute))
		k, err := me.r.Read(b)
		if k > 0 {
			other.c.SetWriteDeadline(time.Now().Add(time.Minute))
			if _, e := other.c.Write(b[:k]); e != nil {
				break
			}
		}
		if err != nil {
			break
		}
	}
	other.c.Close()
	return nil, nil
}
