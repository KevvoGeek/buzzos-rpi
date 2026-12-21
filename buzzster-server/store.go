package main

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"io"
	"net/url"
	"time"

	"github.com/jackc/pgx/v5/pgconn"
	_ "github.com/jackc/pgx/v5/stdlib"
	"github.com/minio/minio-go/v7"
	"github.com/minio/minio-go/v7/pkg/credentials"
)

// El servidor nunca ve la contraseña ni las claves: el equipo deriva de ella (Argon2id) una clave de acceso y otra de cifrado,
// y aquí solo llegan la de acceso (se guarda su hash) y datos ya cifrados. PostgreSQL guarda todo menos los trozos de archivo, que van a S3.
const schema = `
CREATE TABLE IF NOT EXISTS users(
  id TEXT PRIMARY KEY, email TEXT NOT NULL UNIQUE, name TEXT NOT NULL, created BIGINT NOT NULL, verified BOOLEAN NOT NULL,
  salt BYTEA NOT NULL, kdf TEXT NOT NULL, auth BYTEA NOT NULL, wrapped BYTEA NOT NULL,
  rec_auth BYTEA NOT NULL, rec_wrapped BYTEA NOT NULL, quota BIGINT NOT NULL, used BIGINT NOT NULL DEFAULT 0, items BIGINT NOT NULL DEFAULT 0, rev BIGINT NOT NULL DEFAULT 0,
  code BYTEA, code_until BIGINT NOT NULL DEFAULT 0, code_tries INTEGER NOT NULL DEFAULT 0, code_sent BIGINT NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS devices(
  id TEXT PRIMARY KEY, uid TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE, token BYTEA NOT NULL UNIQUE,
  name TEXT NOT NULL, created BIGINT NOT NULL, seen BIGINT NOT NULL);
CREATE INDEX IF NOT EXISTS devices_uid ON devices(uid);
CREATE TABLE IF NOT EXISTS items(
  uid TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE, col TEXT NOT NULL, id TEXT NOT NULL,
  rev BIGINT NOT NULL, deleted BOOLEAN NOT NULL, data BYTEA NOT NULL, PRIMARY KEY(uid, col, id));
CREATE INDEX IF NOT EXISTS items_rev ON items(uid, col, rev);
CREATE TABLE IF NOT EXISTS blobs(
  uid TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE, id TEXT NOT NULL, size BIGINT NOT NULL, created BIGINT NOT NULL, PRIMARY KEY(uid, id));
CREATE TABLE IF NOT EXISTS reports(id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY, at BIGINT NOT NULL, app TEXT NOT NULL, version TEXT NOT NULL, body TEXT NOT NULL);
-- cuentas borradas cuyos trozos aún hay que quitar de S3
CREATE TABLE IF NOT EXISTS wipes(uid TEXT PRIMARY KEY, at BIGINT NOT NULL);
CREATE TABLE IF NOT EXISTS meta(k TEXT PRIMARY KEY, v BYTEA NOT NULL);
`

func openDB(dsn string) (*sql.DB, error) {
	db, err := sql.Open("pgx", dsn)
	if err != nil {
		return nil, errors.New("BUZZSTER_DB no es una dirección de PostgreSQL válida") // el error original puede llevar la contraseña
	}
	db.SetMaxOpenConns(20)
	db.SetMaxIdleConns(5)
	db.SetConnMaxLifetime(30 * time.Minute)
	// al arrancar el equipo, PostgreSQL puede tardar unos segundos más que nosotros
	for i := 0; ; i++ {
		if err = db.Ping(); err == nil {
			break
		}
		if i == 15 {
			return nil, fmt.Errorf("PostgreSQL: %w", err)
		}
		time.Sleep(time.Second)
	}
	t, err := db.Begin()
	if err != nil {
		return nil, err
	}
	defer t.Rollback()
	// dos servidores arrancando a la vez crean las tablas de uno en uno
	if _, err = t.Exec(`SELECT pg_advisory_xact_lock(7305812)`); err != nil {
		return nil, err
	}
	if _, err = t.Exec(schema + statsSchema); err != nil {
		return nil, err
	}
	return db, t.Commit()
}

func (s *server) tx(f func(*sql.Tx) error) error {
	t, err := s.db.Begin()
	if err != nil {
		return err
	}
	defer t.Rollback() // también si algo entra en pánico; después de Commit no hace nada
	if err = f(t); err != nil {
		return err
	}
	return t.Commit()
}

func missing(err error) bool { return errors.Is(err, sql.ErrNoRows) }

// repeated: ya había una fila con esa clave
func repeated(err error) bool {
	var p *pgconn.PgError
	return errors.As(err, &p) && p.Code == "23505"
}

// take bloquea la cuenta hasta el final de la transacción y cambia lo que ocupa: lo que pasa en una misma cuenta va en fila,
// así que el espacio y los números de versión son exactos aunque lleguen peticiones a la vez
func take(t *sql.Tx, user string, bytes, items int64) error {
	var used, n, quota int64
	if err := t.QueryRow(`SELECT used,items,quota FROM users WHERE id=$1 FOR UPDATE`, user).Scan(&used, &n, &quota); err != nil {
		if missing(err) {
			return errToken
		}
		return err
	}
	if bytes > 0 && used+bytes > quota || items > 0 && n+items > 500000 {
		return errFull
	}
	_, err := t.Exec(`UPDATE users SET used=GREATEST(used+$2,0),items=GREATEST(items+$3,0) WHERE id=$1`, user, bytes, items)
	return err
}

// ---------------------------------------------------------------- S3 (MinIO)

type objects struct {
	c    *minio.Client
	name string
}

func openS3(cfg config) (*objects, error) {
	u, err := url.Parse(cfg.s3)
	if err != nil || u.Host == "" || u.Scheme != "http" && u.Scheme != "https" || u.Path != "" && u.Path != "/" {
		return nil, errors.New("BUZZSTER_S3 tiene que ser como http://127.0.0.1:9000")
	}
	c, err := minio.New(u.Host, &minio.Options{Creds: credentials.NewStaticV4(cfg.s3key, cfg.s3secret, ""), Secure: u.Scheme == "https", Region: cfg.region})
	if err != nil {
		return nil, err
	}
	for i := 0; ; i++ {
		ctx, stop := context.WithTimeout(context.Background(), 10*time.Second)
		ok, err := c.BucketExists(ctx, cfg.bucket)
		if err == nil && !ok {
			err = c.MakeBucket(ctx, cfg.bucket, minio.MakeBucketOptions{Region: cfg.region})
		}
		stop()
		if err == nil {
			return &objects{c, cfg.bucket}, nil
		}
		if i == 15 || minio.ToErrorResponse(err).Code == "AccessDenied" {
			return nil, fmt.Errorf("S3: %w", err)
		}
		time.Sleep(time.Second)
	}
}

func gone(err error) bool { return minio.ToErrorResponse(err).Code == minio.NoSuchKey }

func (b *objects) put(ctx context.Context, key string, r io.Reader, n int64) error {
	_, err := b.c.PutObject(ctx, b.name, key, r, n, minio.PutObjectOptions{ContentType: "application/octet-stream", DisableMultipart: true})
	return err
}
func (b *objects) del(ctx context.Context, key string) error {
	if err := b.c.RemoveObject(ctx, b.name, key, minio.RemoveObjectOptions{}); err != nil && !gone(err) {
		return err
	}
	return nil
}

// wipe quita todo lo de una cuenta
func (b *objects) wipe(ctx context.Context, user string) error {
	if !idRe.MatchString(user) {
		return errBad
	}
	ctx, stop := context.WithCancel(ctx)
	defer stop()
	for o := range b.c.ListObjects(ctx, b.name, minio.ListObjectsOptions{Prefix: user + "/", Recursive: true}) {
		if o.Err != nil {
			return o.Err
		}
		if err := b.del(ctx, o.Key); err != nil {
			return err
		}
	}
	return nil
}
