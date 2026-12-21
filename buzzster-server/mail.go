package main

import (
	"crypto/tls"
	"encoding/base64"
	"mime"
	"net"
	"net/mail"
	"net/smtp"
	"os"
	"strings"
	"time"
)

// sendMail siempre va cifrado: TLS directo en el puerto 465 y STARTTLS obligatorio en los demás
func (s *server) sendMail(to, subject, body string) error {
	host, port, err := net.SplitHostPort(s.cfg.smtp)
	if err != nil {
		return err
	}
	from, err := mail.ParseAddress(s.cfg.from)
	if err != nil {
		return err
	}
	c, err := net.DialTimeout("tcp", s.cfg.smtp, 10*time.Second)
	if err != nil {
		return err
	}
	defer c.Close()
	c.SetDeadline(time.Now().Add(30 * time.Second))
	t := &tls.Config{ServerName: host}
	if port == "465" {
		c = tls.Client(c, t)
	}
	m, err := smtp.NewClient(c, host)
	if err != nil {
		return err
	}
	if port != "465" {
		if err = m.StartTLS(t); err != nil {
			return err
		}
	}
	if u := os.Getenv("BUZZSTER_SMTP_USER"); u != "" {
		if err = m.Auth(smtp.PlainAuth("", u, os.Getenv("BUZZSTER_SMTP_PASS"), host)); err != nil {
			return err
		}
	}
	if err = m.Mail(from.Address); err != nil {
		return err
	}
	if err = m.Rcpt(to); err != nil {
		return err
	}
	w, err := m.Data()
	if err != nil {
		return err
	}
	b := base64.StdEncoding.EncodeToString([]byte(body))
	var lines strings.Builder
	for len(b) > 76 {
		lines.WriteString(b[:76] + "\r\n")
		b = b[76:]
	}
	lines.WriteString(b + "\r\n")
	_, err = w.Write([]byte("From: " + from.String() + "\r\nTo: <" + to + ">\r\nSubject: " + mime.QEncoding.Encode("utf-8", subject) + "\r\nDate: " + time.Now().Format(time.RFC1123Z) +
		"\r\nMessage-ID: <" + newID() + "@" + host + ">\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n" + lines.String()))
	if err != nil {
		return err
	}
	if err = w.Close(); err != nil {
		return err
	}
	return m.Quit()
}
