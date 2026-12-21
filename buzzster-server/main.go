// buzzster-server: cuentas de Buzzster y los servicios que cuelgan de ellas (nube, copias, contraseñas, avisos entre equipos, informes)
package main

import (
	"context"
	"crypto/rand"
	"database/sql"
	"flag"
	"fmt"
	"log"
	"net/http"
	"os"
	"os/signal"
	"syscall"
	"time"
)

type config struct {
	listen, register, smtp, from string
	// db y las claves de S3 solo llegan por el entorno: en la línea de órdenes las vería cualquiera
	db, s3, bucket, region, s3key, s3secret, admin string
	quota                                          int64
}

type server struct {
	cfg    config
	db     *sql.DB
	s3     *objects
	secret []byte
	lim    *limiter
	hub    *hub
	relay  *relay
	mail   func(to, subject, body string) error
}

func newServer(cfg config) (*server, error) {
	db, err := openDB(cfg.db)
	if err != nil {
		return nil, err
	}
	b, err := openS3(cfg)
	if err != nil {
		db.Close()
		return nil, err
	}
	s := &server{cfg: cfg, db: db, s3: b, lim: newLimiter(), hub: newHub(), relay: newRelay()}
	x := make([]byte, 32)
	rand.Read(x)
	if _, err = db.Exec(`INSERT INTO meta(k,v) VALUES('secret',$1) ON CONFLICT DO NOTHING`, x); err == nil {
		err = db.QueryRow(`SELECT v FROM meta WHERE k='secret'`).Scan(&s.secret)
	}
	if err != nil {
		return nil, err
	}
	if cfg.smtp != "" {
		s.mail = s.sendMail
	}
	return s, nil
}

func env(k, d string) string {
	if v := os.Getenv(k); v != "" {
		return v
	}
	return d
}

func main() {
	var c config
	flag.StringVar(&c.listen, "listen", env("BUZZSTER_LISTEN", "127.0.0.1:8090"), "dirección donde escucha (detrás de nginx)")
	flag.StringVar(&c.register, "register", env("BUZZSTER_REGISTER", "open"), "open o closed: si se pueden crear cuentas")
	flag.StringVar(&c.smtp, "smtp", env("BUZZSTER_SMTP", ""), "servidor:puerto de correo para verificar cuentas (usuario y contraseña en BUZZSTER_SMTP_USER y BUZZSTER_SMTP_PASS)")
	flag.StringVar(&c.from, "from", env("BUZZSTER_FROM", ""), "remitente de los correos")
	flag.Int64Var(&c.quota, "quota", 5<<30, "espacio por cuenta nueva, en bytes")
	flag.StringVar(&c.s3, "s3", env("BUZZSTER_S3", "http://127.0.0.1:9000"), "dirección de MinIO u otro S3 (claves en BUZZSTER_S3_KEY y BUZZSTER_S3_SECRET)")
	flag.StringVar(&c.bucket, "bucket", env("BUZZSTER_S3_BUCKET", "buzzster"), "depósito de S3")
	flag.StringVar(&c.region, "region", env("BUZZSTER_S3_REGION", "us-east-1"), "región de S3")
	flag.Parse()
	c.db, c.s3key, c.s3secret = os.Getenv("BUZZSTER_DB"), os.Getenv("BUZZSTER_S3_KEY"), os.Getenv("BUZZSTER_S3_SECRET")
	c.admin = os.Getenv("BUZZSTER_ADMIN") // clave del panel de estadísticas; vacía, no hay panel
	if c.admin != "" && len(c.admin) < 12 {
		log.Fatal("BUZZSTER_ADMIN es demasiado corta (12 caracteres o más)")
	}
	if c.db == "" || c.s3key == "" || c.s3secret == "" {
		log.Fatal("faltan BUZZSTER_DB (postgres://usuario:clave@equipo/base), BUZZSTER_S3_KEY o BUZZSTER_S3_SECRET")
	}
	log.SetFlags(0)
	syscall.Umask(0o077)
	if c.smtp != "" && c.from == "" {
		log.Fatal("falta -from (remitente) para poder enviar correos")
	}
	s, err := newServer(c)
	if err != nil {
		log.Fatal(err)
	}
	switch flag.Arg(0) {
	case "", "serve":
	case "reports", "users", "quota":
		if err := s.admin(flag.Args()); err != nil {
			log.Fatal(err)
		}
		return
	default:
		log.Fatal("órdenes: serve, users, quota CORREO BYTES, reports")
	}
	// sin límite de escritura: hay descargas largas y conexiones de avisos; cada ruta pone el suyo
	h := &http.Server{Addr: c.listen, Handler: s.routes(), ReadHeaderTimeout: 10 * time.Second, IdleTimeout: 2 * time.Minute, MaxHeaderBytes: 16 << 10}
	ctx, stop := signal.NotifyContext(context.Background(), syscall.SIGINT, syscall.SIGTERM)
	defer stop()
	go s.sweep(ctx)
	go func() {
		<-ctx.Done()
		s.hub.close()
		t, cancel := context.WithTimeout(context.Background(), 10*time.Second)
		defer cancel()
		if h.Shutdown(t) != nil {
			h.Close()
		}
	}()
	log.Printf("buzzster-server en http://%s, archivos en %s, registro %s, correo %v", c.listen, c.s3, c.register, c.smtp != "")
	if err := h.ListenAndServe(); err != http.ErrServerClosed {
		log.Fatal(err)
	}
	s.db.Close()
}

func (s *server) admin(a []string) error {
	switch a[0] {
	case "users":
		r, err := s.db.Query(`SELECT u.email,u.name,u.created,u.verified,u.quota,u.used FROM users u ORDER BY u.created`)
		if err != nil {
			return err
		}
		defer r.Close()
		for r.Next() {
			var e, n string
			var c, q, b int64
			var v bool
			if err := r.Scan(&e, &n, &c, &v, &q, &b); err != nil {
				return err
			}
			fmt.Printf("%q\t%q\talta %s\tverificada %v\t%d de %d MiB\n", e, n, time.Unix(c, 0).Format("2006-01-02"), v, b>>20, q>>20)
		}
		return r.Err()
	case "quota":
		if len(a) != 3 {
			return fmt.Errorf("uso: quota CORREO BYTES")
		}
		var n int64
		if _, err := fmt.Sscan(a[2], &n); err != nil || n < 0 {
			return fmt.Errorf("cantidad no válida")
		}
		r, err := s.db.Exec(`UPDATE users SET quota=$1 WHERE email=$2`, n, normEmail(a[1]))
		if err != nil {
			return err
		}
		if k, _ := r.RowsAffected(); k == 0 {
			return fmt.Errorf("no existe esa cuenta")
		}
		return nil
	}
	r, err := s.db.Query(`SELECT id,at,app,version,body FROM reports ORDER BY id DESC LIMIT 50`)
	if err != nil {
		return err
	}
	defer r.Close()
	for r.Next() {
		var id, at int64
		var app, v, b string
		if err := r.Scan(&id, &at, &app, &v, &b); err != nil {
			return err
		}
		// con %q nada de lo que envíen puede manejar el terminal
		fmt.Printf("#%d %s %q %q\n  %q\n", id, time.Unix(at, 0).Format("2006-01-02 15:04"), app, v, b)
	}
	return r.Err()
}
