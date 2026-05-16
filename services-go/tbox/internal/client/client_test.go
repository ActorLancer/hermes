package client

import "testing"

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
