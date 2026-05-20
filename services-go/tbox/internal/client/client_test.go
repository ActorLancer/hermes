package client

import (
	"crypto/tls"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"testing"

	"hermes/services-go/tbox/internal/config"
)

func TestParseBodyWithMimePlain(t *testing.T) {
	raw := []byte("From: sender@test.com\r\nTo: receiver@test.com\r\nSubject: Test\r\nMIME-Version: 1.0\r\nContent-Type: multipart/alternative; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nYour code is 123456\r\n--b\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>Your code is <b>123456</b></p>\r\n--b--\r\n")

	body, err := parseBodyWithMime(raw)
	if err != nil {
		t.Fatalf("parse body: %v", err)
	}
	if body != "Your code is 123456" {
		t.Fatalf("unexpected body: %q", body)
	}
}

func TestGetLatestEmailMailpit(t *testing.T) {
	mux := http.NewServeMux()
	mux.HandleFunc("/api/v1/search", func(w http.ResponseWriter, r *http.Request) {
		_ = json.NewEncoder(w).Encode(map[string]any{
			"messages": []map[string]any{{"ID": "123"}},
		})
	})
	mux.HandleFunc("/api/v1/message/123", func(w http.ResponseWriter, r *http.Request) {
		_ = json.NewEncoder(w).Encode(map[string]any{
			"ID":      "123",
			"Subject": "【数据交易平台】登录验证码",
			"Text":    "您的登录验证码为：060731",
			"From":    []map[string]any{{"Address": "656290187@qq.com"}},
			"To":      []map[string]any{{"Address": "1507964109@qq.com"}},
			"Created": "2026-05-20T03:59:56Z",
		})
	})
	server := httptest.NewServer(mux)
	defer server.Close()

	cfg := &config.Config{
		RequestDelaySeconds: 0,
		MailSource:          "mailpit",
		Mailpit: config.MailpitConfig{
			BaseURL:               server.URL,
			RequestTimeoutSeconds: 5,
		},
	}
	c := New(cfg)
	c.sleep = nil

	email, err := c.GetLatestEmail("1507964109@qq.com")
	if err != nil {
		t.Fatalf("GetLatestEmail failed: %v", err)
	}
	if email.ID != "123" {
		t.Fatalf("unexpected id: %s", email.ID)
	}
	if email.Subject == "" || email.Body == "" {
		t.Fatalf("unexpected empty email fields: %+v", email)
	}
}

func TestGetLatestEmailUsesZohoRegionHost(t *testing.T) {
	cfg := &config.Config{
		MailSource: "imap",
		MailAccounts: []config.MailAccount{{
			Provider: "zoho",
			Email:    "demo@zoho.eu",
			AuthCode: "code",
			Region:   "eu",
		}},
	}
	c := New(cfg)
	c.sleep = nil

	var gotAddr string
	var gotServerName string
	c.dialer = func(addr string, tlsConfig *tls.Config) (imapConn, error) {
		gotAddr = addr
		if tlsConfig != nil {
			gotServerName = tlsConfig.ServerName
		}
		return nil, errors.New("dial failed")
	}

	_, err := c.GetLatestEmail("demo@zoho.eu")
	if err == nil {
		t.Fatal("expected dial error")
	}
	if gotAddr != "imap.zoho.eu:993" {
		t.Fatalf("expected imap.zoho.eu:993, got %s", gotAddr)
	}
	if gotServerName != "imap.zoho.eu" {
		t.Fatalf("expected tls servername imap.zoho.eu, got %s", gotServerName)
	}
}
