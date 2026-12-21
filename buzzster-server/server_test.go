package main

import (
	"bufio"
	"bytes"
	"database/sql"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"regexp"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/minio/minio-go/v7"
)

type cli struct {
	t     *testing.T
	url   string
	token string
}

func (c cli) do(m, p string, body any, want int) map[string]any {
	c.t.Helper()
	var rd io.Reader
	if b, ok := body.([]byte); ok {
		rd = bytes.NewReader(b)
	} else if body != nil {
		b, _ := json.Marshal(body)
		rd = bytes.NewReader(b)
	}
	r, _ := http.NewRequest(m, c.url+p, rd)
	if c.token != "" {
		r.Header.Set("Authorization", "Bearer "+c.token)
	}
	res, err := http.DefaultClient.Do(r)
	if err != nil {
		c.t.Fatal(err)
	}
	defer res.Body.Close()
	b, _ := io.ReadAll(res.Body)
	if res.StatusCode != want {
		c.t.Fatalf("%s %s: %d (esperaba %d) %.300s", m, p, res.StatusCode, want, b)
	}
	v := map[string]any{"raw": b}
	json.Unmarshal(b, &v)
	return v
}

func start(t *testing.T, f func(*config)) (*server, cli) {
	dsn := os.Getenv("BUZZSTER_TEST_DB") // postgres://…/ sin base; hace falta poder crearlas
	if dsn == "" {
		t.Skip("sin BUZZSTER_TEST_DB")
	}
	n := "t" + newID()
	adm, _ := sql.Open("pgx", dsn+"postgres")
	if _, err := adm.Exec("CREATE DATABASE " + n); err != nil {
		t.Fatal(err)
	}
	c := config{db: dsn + n, s3: os.Getenv("BUZZSTER_S3"), bucket: n, region: "us-east-1", s3key: os.Getenv("BUZZSTER_S3_KEY"), s3secret: os.Getenv("BUZZSTER_S3_SECRET"), register: "open", quota: 1 << 20}
	if f != nil {
		f(&c)
	}
	s, err := newServer(c)
	if err != nil {
		t.Fatal(err)
	}
	h := httptest.NewServer(s.routes())
	t.Cleanup(func() {
		s.hub.close()
		h.Close()
		s.db.Close()
		adm.Exec("DROP DATABASE " + n + " WITH (FORCE)")
		adm.Close()
	})
	return s, cli{t: t, url: h.URL}
}
func rep(b byte, n int) []byte { return bytes.Repeat([]byte{b}, n) }
func reg(email string, k byte) map[string]any {
	return map[string]any{"email": email, "name": "Ana", "device": "pc", "salt": rep(k, 16), "kdf": stdKdf, "auth": rep(k, 32), "wrapped": rep(k, 72), "rec_auth": rep(k+1, 32), "rec_wrapped": rep(k+1, 72)}
}
func (c cli) as(v map[string]any) cli { c.token = v["token"].(string); return c }

func TestCuenta(t *testing.T) {
	_, c := start(t, nil)
	a := c.as(c.do("POST", "/v1/register", reg(" Ana@Ejemplo.org", 1), 200))
	c.do("POST", "/v1/register", reg("ana@ejemplo.org", 9), 409)
	for _, e := range []string{"", "x", "a@b\r\nBcc: z@z", "Ana <a@b.c>", "a b@c"} {
		c.do("POST", "/v1/register", reg(e, 1), 400)
	}
	weak := reg("b@b.b", 1)
	weak["kdf"] = kdf{8, 1, 1}
	c.do("POST", "/v1/register", weak, 400)
	if a.do("GET", "/v1/me", nil, 200)["email"] != "ana@ejemplo.org" {
		t.Fatal("correo")
	}
	c.do("GET", "/v1/me", nil, 401)
	// un correo sin cuenta no se distingue
	x, y := c.do("POST", "/v1/prelogin", map[string]string{"email": "nadie@x.org"}, 200), c.do("POST", "/v1/prelogin", map[string]string{"email": "nadie@x.org"}, 200)
	if x["salt"] != y["salt"] || len(x["salt"].(string)) != 24 {
		t.Fatal("sal inventada")
	}
	c.do("POST", "/v1/login", map[string]any{"email": "nadie@x.org", "auth": []byte{}, "device": "m"}, 401)
	b := c.as(c.do("POST", "/v1/login", map[string]any{"email": "ana@ejemplo.org", "auth": rep(1, 32), "device": "móvil"}, 200))
	// cambiar la contraseña cierra las demás sesiones
	np := map[string]any{"old": rep(7, 32), "salt": rep(3, 16), "kdf": stdKdf, "auth": rep(3, 32), "wrapped": rep(3, 72)}
	b.do("PUT", "/v1/password", np, 403)
	np["old"] = rep(1, 32)
	b.do("PUT", "/v1/password", np, 200)
	a.do("GET", "/v1/me", nil, 401)
	b.do("GET", "/v1/me", nil, 200)
	// recuperación
	c.do("POST", "/v1/recover", map[string]any{"email": "ana@ejemplo.org", "rec_auth": rep(9, 32)}, 401)
	c.do("POST", "/v1/recover", map[string]any{"email": "ana@ejemplo.org", "rec_auth": rep(2, 32)}, 200)
	n := c.as(c.do("PUT", "/v1/recover", map[string]any{"email": "ana@ejemplo.org", "rec_auth": rep(2, 32), "device": "n", "salt": rep(5, 16), "kdf": stdKdf, "auth": rep(5, 32), "wrapped": rep(5, 72)}, 200))
	b.do("GET", "/v1/me", nil, 401)
	n.do("DELETE", "/v1/me", map[string]any{"auth": rep(1, 32)}, 403)
	n.do("DELETE", "/v1/me", map[string]any{"auth": rep(5, 32)}, 200)
	n.do("GET", "/v1/me", nil, 401)
}

func TestIntentos(t *testing.T) {
	_, c := start(t, nil)
	c.do("POST", "/v1/register", reg("a@a.org", 1), 200)
	bad := map[string]any{"email": "a@a.org", "auth": rep(9, 32), "device": "m"}
	for range 10 {
		c.do("POST", "/v1/login", bad, 401)
	}
	c.do("POST", "/v1/login", bad, 429)
	bad["auth"] = rep(1, 32)
	c.do("POST", "/v1/login", bad, 429)
}

func TestCorreo(t *testing.T) {
	s, c := start(t, nil)
	var got string
	s.mail = func(to, sub, _ string) error { got = regexp.MustCompile(`\d{6}`).FindString(sub); return nil }
	a := c.as(c.do("POST", "/v1/register", reg("a@a.org", 1), 200))
	a.do("GET", "/v1/items/notas", nil, 403)
	wrong := "000000"
	if got == wrong {
		wrong = "111111"
	}
	a.do("POST", "/v1/verify", map[string]string{"code": wrong}, 400)
	a.do("POST", "/v1/verify/send", nil, 429)
	a.do("POST", "/v1/verify", map[string]string{"code": got}, 200)
	a.do("GET", "/v1/items/notas", nil, 200)
	b := c.as(c.do("POST", "/v1/register", reg("b@a.org", 1), 200))
	if got == wrong {
		wrong = "222222"
	}
	for range 6 {
		b.do("POST", "/v1/verify", map[string]string{"code": wrong}, 400)
	}
	b.do("POST", "/v1/verify", map[string]string{"code": got}, 400) // agotados
}

func TestRegistros(t *testing.T) {
	_, c := start(t, nil)
	a, z := c.as(c.do("POST", "/v1/register", reg("a@a.org", 1), 200)), c.as(c.do("POST", "/v1/register", reg("z@a.org", 1), 200))
	id := strings.Repeat("ab", 16)
	r := a.do("PUT", "/v1/items/notas/"+id, map[string]any{"rev": 0, "data": []byte("uno")}, 200)["rev"].(float64)
	if v := a.do("PUT", "/v1/items/notas/"+id, map[string]any{"rev": 0, "data": []byte("dos")}, 409); v["item"].(map[string]any)["data"] != "dW5v" {
		t.Fatal(v)
	}
	a.do("PUT", "/v1/items/notas/"+id, map[string]any{"rev": r, "data": []byte("dos")}, 200)
	if v := a.do("GET", fmt.Sprintf("/v1/items/notas?since=%v", r), nil, 200); len(v["items"].([]any)) != 1 {
		t.Fatal(v)
	}
	// cada cuenta, lo suyo
	if v := z.do("GET", "/v1/items/notas", nil, 200); len(v["items"].([]any)) != 0 {
		t.Fatal(v)
	}
	a.do("PUT", "/v1/items/notas/"+id, map[string]any{"rev": r + 1, "data": rep(1, maxItem+1)}, 400)
	a.do("DELETE", "/v1/items/notas/"+id, map[string]any{"rev": r + 1}, 200)
	a.do("PUT", "/v1/items/No/"+id, map[string]any{"data": []byte("x")}, 400)
	for i := range 5 {
		a.do("PUT", fmt.Sprintf("/v1/items/pag/%032x", i), map[string]any{"data": []byte("x")}, 200)
	}
	v := a.do("GET", "/v1/items/pag?limit=3", nil, 200)
	w := a.do("GET", fmt.Sprintf("/v1/items/pag?since=%v", v["rev"]), nil, 200)
	if v["more"] != true || w["more"] != false || len(v["items"].([]any)) != 3 || len(w["items"].([]any)) != 2 {
		t.Fatal(v, w)
	}
}

// muchas peticiones a la vez sobre la misma cuenta: ni versiones repetidas, ni registros dobles, ni bloqueos
func TestALaVez(t *testing.T) {
	_, c := start(t, nil)
	var wg sync.WaitGroup
	var mu sync.Mutex
	made, revs := 0, map[float64]bool{}
	send := func(m, p, tok string, body any) (int, map[string]any) {
		b, _ := json.Marshal(body)
		r, _ := http.NewRequest(m, c.url+p, bytes.NewReader(b))
		r.Header.Set("Authorization", "Bearer "+tok)
		x, err := http.DefaultClient.Do(r)
		if err != nil {
			t.Error(err)
			return 0, nil
		}
		defer x.Body.Close()
		v := map[string]any{}
		json.NewDecoder(x.Body).Decode(&v)
		return x.StatusCode, v
	}
	var tok string
	for range 8 {
		wg.Go(func() {
			k, v := send("POST", "/v1/register", "", reg("a@a.org", 1))
			mu.Lock()
			defer mu.Unlock()
			if k == 200 {
				made++
				tok = v["token"].(string)
			} else if k != 409 {
				t.Error(k, v)
			}
		})
	}
	wg.Wait()
	if made != 1 {
		t.Fatal("cuentas creadas:", made)
	}
	ok := 0
	for i := range 60 {
		wg.Go(func() {
			// veinte registros; tres equipos crean cada uno a la vez y solo gana uno
			k, v := send("PUT", fmt.Sprintf("/v1/items/pag/%032x", i%20), tok, map[string]any{"data": []byte("x")})
			mu.Lock()
			defer mu.Unlock()
			if k == 200 {
				ok++
				revs[v["rev"].(float64)] = true
			} else if k != 409 {
				t.Error(k, v)
			}
		})
	}
	wg.Wait()
	if ok != 20 || len(revs) != 20 {
		t.Fatal(ok, len(revs))
	}
}

func TestTrozos(t *testing.T) {
	s, c := start(t, nil)
	a, z := c.as(c.do("POST", "/v1/register", reg("a@a.org", 1), 200)), c.as(c.do("POST", "/v1/register", reg("z@a.org", 1), 200))
	id := func(i int) string { return fmt.Sprintf("/v1/blobs/%032x", i) }
	a.do("PUT", id(1), rep(7, 600<<10), 200)
	a.do("PUT", id(1), rep(7, 10), 409)
	a.do("PUT", id(2), rep(7, 600<<10), 507)
	a.do("PUT", "/v1/blobs/..%2f..%2fx", rep(7, 10), 400)
	if b := a.do("GET", id(1), nil, 200)["raw"].([]byte); !bytes.Equal(b, rep(7, 600<<10)) {
		t.Fatal("contenido")
	}
	// un trozo del trozo, para reanudar descargas
	rq, _ := http.NewRequest("GET", a.url+id(1), nil)
	rq.Header.Set("Authorization", "Bearer "+a.token)
	rq.Header.Set("Range", "bytes=100-199")
	if x, err := http.DefaultClient.Do(rq); err != nil || x.StatusCode != 206 || x.ContentLength != 100 {
		t.Fatal("rango", x, err)
	}
	// una subida que se corta no deja nada ni gasta espacio
	k, _ := net.Dial("tcp", strings.TrimPrefix(a.url, "http://"))
	fmt.Fprintf(k, "PUT %s HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer %s\r\nContent-Length: 200000\r\n\r\nmedias", id(3), a.token)
	time.Sleep(200 * time.Millisecond)
	k.Close()
	for i := 0; a.do("GET", "/v1/me", nil, 200)["used"].(float64) != 600<<10; i++ {
		if i == 50 {
			t.Fatal("una subida cortada sigue ocupando")
		}
		time.Sleep(100 * time.Millisecond)
	}
	a.do("GET", id(3), nil, 404)
	z.do("GET", id(1), nil, 404)
	z.do("DELETE", id(1), nil, 200)
	a.do("GET", id(1), nil, 200)
	// dos subidas a la vez no se pasan del límite
	var wg sync.WaitGroup
	for i := 10; i < 20; i++ {
		wg.Go(func() {
			r, _ := http.NewRequest("PUT", a.url+id(i), bytes.NewReader(rep(1, 100<<10)))
			r.Header.Set("Authorization", "Bearer "+a.token)
			if x, err := http.DefaultClient.Do(r); err == nil {
				x.Body.Close()
			}
		})
	}
	wg.Wait()
	if u := a.do("GET", "/v1/me", nil, 200)["used"].(float64); u != 1000<<10 {
		t.Fatal(u)
	}
	a.do("DELETE", id(1), nil, 200)
	a.do("DELETE", "/v1/me", map[string]any{"auth": rep(1, 32)}, 200)
	for o := range s.s3.c.ListObjects(t.Context(), s.s3.name, minio.ListObjectsOptions{Recursive: true}) {
		t.Fatal("quedan trozos de una cuenta borrada", o)
	}
}

func TestAvisosYPuente(t *testing.T) {
	_, c := start(t, nil)
	va := c.do("POST", "/v1/register", reg("a@a.org", 1), 200)
	a := c.as(va)
	vb := c.do("POST", "/v1/login", map[string]any{"email": "a@a.org", "auth": rep(1, 32), "device": "b"}, 200)
	b, z := c.as(vb), c.as(c.do("POST", "/v1/register", reg("z@a.org", 1), 200))
	dev := vb["device"].(string)
	a.do("POST", "/v1/devices/"+dev+"/signal", map[string]any{"data": []byte("x")}, 404)
	r, _ := http.NewRequest("GET", b.url+"/v1/events", nil)
	r.Header.Set("Authorization", "Bearer "+b.token)
	res, err := http.DefaultClient.Do(r)
	if err != nil {
		t.Fatal(err)
	}
	defer res.Body.Close()
	sc := bufio.NewScanner(res.Body)
	line := func(want string) {
		t.Helper()
		if !sc.Scan() || !strings.Contains(sc.Text(), want) {
			t.Fatalf("esperaba %q: %q", want, sc.Text())
		}
	}
	line("hello")
	z.do("POST", "/v1/devices/"+dev+"/signal", map[string]any{"data": []byte("x")}, 404)
	a.do("POST", "/v1/devices/"+dev+"/signal", map[string]any{"data": []byte("hola")}, 200)
	line(`"from":"` + va["device"].(string))
	a.do("PUT", "/v1/items/notas/"+strings.Repeat("0", 32), map[string]any{"data": []byte("x")}, 200)
	line(`"col":"notas"`)
	open := func(k cli, room string) net.Conn {
		n, err := net.Dial("tcp", strings.TrimPrefix(k.url, "http://"))
		if err != nil {
			t.Fatal(err)
		}
		n.SetDeadline(time.Now().Add(5 * time.Second))
		fmt.Fprintf(n, "GET /v1/relay/%s HTTP/1.1\r\nHost: x\r\nUpgrade: buzz-relay\r\nConnection: Upgrade\r\nAuthorization: Bearer %s\r\n\r\n", room, k.token)
		return n
	}
	head := func(n net.Conn) *bufio.Reader {
		t.Helper()
		b := bufio.NewReader(n)
		x, err := http.ReadResponse(b, nil)
		if err != nil || x.StatusCode != 101 {
			t.Fatal(x, err)
		}
		return b
	}
	room := strings.Repeat("c", 32)
	nz := open(z, room) // otra cuenta con el mismo nombre de sala no entra
	na := open(a, room)
	time.Sleep(100 * time.Millisecond)
	nb := open(b, room)
	ra, rb := head(na), head(nb)
	nz.SetReadDeadline(time.Now().Add(200 * time.Millisecond))
	if n, _ := nz.Read(make([]byte, 1)); n != 0 {
		t.Fatal("otra cuenta ha entrado en la sala")
	}
	big := rep(5, 3<<20)
	go na.Write(big)
	got := make([]byte, len(big))
	if _, err := io.ReadFull(rb, got); err != nil || !bytes.Equal(got, big) {
		t.Fatal("puente", err)
	}
	nb.Write([]byte("vale"))
	io.ReadFull(ra, got[:4])
	// quitar el equipo corta sus avisos y su puente
	a.do("DELETE", "/v1/devices/"+dev, nil, 200)
	if sc.Scan() {
		t.Fatal("siguen llegando avisos")
	}
	if _, err := rb.ReadByte(); err == nil {
		t.Fatal("el puente sigue abierto")
	}
	b.do("GET", "/v1/me", nil, 401)
}

func TestInformes(t *testing.T) {
	_, c := start(t, nil)
	c.do("POST", "/v1/reports", map[string]string{"app": "buzz-files", "version": "0.1", "body": "panic"}, 200)
	c.do("POST", "/v1/reports", map[string]string{"app": "a\x1b[2J", "version": "0.1", "body": "x"}, 400)
	c.do("POST", "/v1/reports", map[string]string{"app": "a", "version": "0.1", "body": strings.Repeat("x", 200<<10)}, 400)
}

func TestTiendas(t *testing.T) {
	s, c := start(t, func(c *config) { c.admin = "clave del panel" })
	panel := func(m, p, body string, pass, site string, want int) string {
		t.Helper()
		r, _ := http.NewRequest(m, c.url+p, strings.NewReader(body))
		r.Header.Set("Content-Type", "application/x-www-form-urlencoded")
		r.Header.Set("Sec-Fetch-Site", site)
		r.SetBasicAuth("admin", pass)
		x, err := http.DefaultTransport.RoundTrip(r)
		if err != nil {
			t.Fatal(err)
		}
		defer x.Body.Close()
		b, _ := io.ReadAll(x.Body)
		if x.StatusCode != want {
			t.Fatalf("%s %s %s: %d %.200s", m, p, body, x.StatusCode, b)
		}
		return string(b)
	}
	panel("GET", "/panel", "", "otra", "", 401)
	panel("POST", "/panel", "do=add&name=X&euros=10", "clave del panel", "cross-site", 400)
	panel("POST", "/panel", "do=add&name=%3Cb%3ETienda&euros=10", "clave del panel", "same-origin", 303)
	code := regexp.MustCompile(`[A-Z2-9]{4}-[A-Z2-9]{4}`).FindString(panel("GET", "/panel", "", "clave del panel", "", 200))
	if v := c.do("GET", "/v1/shops/"+strings.ToLower(strings.ReplaceAll(code, "-", "")), nil, 200); v["name"] != "<b>Tienda" {
		t.Fatal(v)
	}
	c.do("GET", "/v1/shops/AAAA-AAAA", nil, 404)
	in := func(k byte, shop string, virt bool, want int) {
		t.Helper()
		c.do("POST", "/v1/installs", map[string]any{"hw": rep(k, 32), "shop": shop, "version": "0.1", "virtual": virt}, want)
	}
	in(1, "AAAA-AAAA", false, 404)
	for range 3 {
		in(1, code, false, 200)
	}
	in(2, code, true, 200)
	in(2, code, false, 200) // sigue siendo virtual
	in(3, "", false, 200)
	in(3, code, false, 200) // ya estaba sin tienda: no se apunta después
	in(4, code, false, 200)
	row := func() shopRow {
		v, err := s.shops()
		if err != nil {
			t.Fatal(err)
		}
		return v[0]
	}
	if r := row(); r.Total != 3 || r.Virtual != 1 || r.Ready != 0 || r.Wait != 2 {
		t.Fatalf("%+v", r)
	}
	// pasan 15 días con uso; el equipo 4 casi no se usa
	s.db.Exec(`UPDATE installs SET first=first-15*86400,last=last-86400,days=CASE WHEN id=$1 THEN 1 ELSE 2 END`, s.mark("equipo", rep(4, 32)))
	for k := range byte(4) {
		in(k+1, "", false, 200)
	}
	if r := row(); r.Ready != 1 || r.Due != 1000 || r.Odd != 1 {
		t.Fatalf("%+v", r)
	}
	html := panel("GET", "/panel", "", "clave del panel", "", 200)
	if !strings.Contains(html, "&lt;b&gt;Tienda") || !strings.Contains(html, "Marcar 10,00 € como pagado") {
		t.Fatal(html)
	}
	panel("POST", "/panel", "do=pay&n=2&code="+code, "clave del panel", "same-origin", 409)
	if r := row(); r.Paid != 0 {
		t.Fatal("se ha marcado aunque las cifras no cuadraban")
	}
	panel("POST", "/panel", "do=pay&n=1&code="+code, "clave del panel", "same-origin", 303)
	panel("POST", "/panel", "do=pay&n=1&code="+code, "clave del panel", "same-origin", 409) // doble clic
	if r := row(); r.Paid != 1 || r.Given != 1000 || r.Due != 0 {
		t.Fatalf("%+v", r)
	}
	if v := panel("GET", "/panel/instalaciones.csv", "", "clave del panel", "", 200); strings.Count(v, "\n") != 4 || !strings.Contains(v, "pagado,") {
		t.Fatal(v)
	}
	panel("POST", "/panel", "do=toggle&code="+code, "clave del panel", "same-origin", 303)
	in(9, code, false, 404)
}
