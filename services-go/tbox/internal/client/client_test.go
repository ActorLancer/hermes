package client

import (
	"crypto/tls"
	"errors"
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

func TestParseBodyWithMimeHTMLFallback(t *testing.T) {
	raw := []byte("From: sender@test.com\r\nTo: receiver@test.com\r\nSubject: Test\r\nMIME-Version: 1.0\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>Hello 456789</p>\r\n")

	body, err := parseBodyWithMime(raw)
	if err != nil {
		t.Fatalf("parse body: %v", err)
	}
	if body != "<p>Hello 456789</p>" {
		t.Fatalf("unexpected body: %q", body)
	}
}

func TestFirstAddress(t *testing.T) {
	addr := firstAddress(nil)
	if addr != "" {
		t.Fatalf("expected empty, got %q", addr)
	}
}

func TestGetLatestEmailUsesZohoRegionHost(t *testing.T) {
	cfg := &config.Config{
		RequestDelaySeconds: 1,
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

func TestGetLatestEmailUsesOverrideHost(t *testing.T) {
	cfg := &config.Config{
		MailAccounts: []config.MailAccount{{
			Provider:         "qq",
			Email:            "demo@qq.com",
			AuthCode:         "code",
			IMAPHostOverride: "imap.custom.test",
		}},
	}
	c := New(cfg)
	c.sleep = nil

	var gotAddr string
	c.dialer = func(addr string, _ *tls.Config) (imapConn, error) {
		gotAddr = addr
		return nil, errors.New("dial failed")
	}

	_, err := c.GetLatestEmail("demo@qq.com")
	if err == nil {
		t.Fatal("expected dial error")
	}
	if gotAddr != "imap.custom.test:993" {
		t.Fatalf("expected imap.custom.test:993, got %s", gotAddr)
	}
}

func TestGetLatestEmailUsesOutlookHost(t *testing.T) {
	cfg := &config.Config{
		MailAccounts: []config.MailAccount{{
			Provider: "outlook",
			Email:    "demo@outlook.com",
			AuthCode: "code",
		}},
	}
	c := New(cfg)
	c.sleep = nil

	var gotAddr string
	c.dialer = func(addr string, _ *tls.Config) (imapConn, error) {
		gotAddr = addr
		return nil, errors.New("dial failed")
	}

	_, err := c.GetLatestEmail("demo@outlook.com")
	if err == nil {
		t.Fatal("expected dial error")
	}
	if gotAddr != "outlook.office365.com:993" {
		t.Fatalf("expected outlook.office365.com:993, got %s", gotAddr)
	}
}
