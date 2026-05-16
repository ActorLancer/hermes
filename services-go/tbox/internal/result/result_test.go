package result

import (
	"bytes"
	"encoding/json"
	"io"
	"os"
	"strings"
	"testing"
)

func captureStdout(fn func() error) (string, error) {
	old := os.Stdout
	r, w, _ := os.Pipe()
	os.Stdout = w
	err := fn()
	w.Close()
	os.Stdout = old
	var buf bytes.Buffer
	io.Copy(&buf, r)
	return buf.String(), err
}

func TestResultSuccessJSON(t *testing.T) {
	r := Success(map[string]string{"key": "value"})
	out, err := captureStdout(func() error { return r.Format("json") })
	if err != nil {
		t.Fatalf("format: %v", err)
	}
	var parsed Result
	if err := json.Unmarshal([]byte(out), &parsed); err != nil {
		t.Fatalf("unmarshal: %v\noutput: %s", err, out)
	}
	if !parsed.IsSuccess {
		t.Error("expected is_success=true")
	}
	if parsed.ErrorMsg != "" {
		t.Error("expected empty error_msg")
	}
}

func TestResultErrorJSON(t *testing.T) {
	r := Error("something went wrong")
	out, err := captureStdout(func() error { return r.Format("json") })
	if err != nil {
		t.Fatalf("format: %v", err)
	}
	var parsed Result
	json.Unmarshal([]byte(out), &parsed)
	if parsed.IsSuccess {
		t.Error("expected is_success=false")
	}
	if parsed.ErrorMsg != "something went wrong" {
		t.Errorf("expected error_msg='something went wrong', got '%s'", parsed.ErrorMsg)
	}
}

func TestResultErrorf(t *testing.T) {
	r := Errorf("code %d: %s", 500, "server error")
	out, _ := captureStdout(func() error { return r.Format("json") })
	if !strings.Contains(out, "code 500: server error") {
		t.Errorf("expected formatted error, got: %s", out)
	}
}

func TestResultYAML(t *testing.T) {
	r := Success(InboxOutput{ID: "test-id", EmailAddress: "test@test.com"})
	out, err := captureStdout(func() error { return r.Format("yaml") })
	if err != nil {
		t.Fatalf("format: %v", err)
	}
	if !strings.Contains(out, "is_success: true") {
		t.Error("expected is_success: true in YAML output")
	}
	if !strings.Contains(out, "id: test-id") {
		t.Error("expected id: test-id in YAML output")
	}
}

func TestResultUnsupportedFormat(t *testing.T) {
	r := Success("test")
	err := r.Format("toml")
	if err == nil {
		t.Error("expected error for unsupported format")
	}
}

func TestInboxOutputJSON(t *testing.T) {
	io := InboxOutput{ID: "123", EmailAddress: "a@b.com", Name: "test", CreatedAt: "2026-01-01"}
	r := Success(io)
	out, err := captureStdout(func() error { return r.Format("json") })
	if err != nil {
		t.Fatalf("format: %v", err)
	}
	var parsed Result
	json.Unmarshal([]byte(out), &parsed)
	data, _ := json.Marshal(parsed.Data)
	if !strings.Contains(string(data), "a@b.com") {
		t.Error("expected email address in output")
	}
}

func TestEmailOutputJSON(t *testing.T) {
	eo := EmailOutput{ID: "1", Subject: "Test", Body: "Hello", From: "sender@test.com", To: "recipient@test.com", CreatedAt: "2026-01-01"}
	r := Success(eo)
	out, err := captureStdout(func() error { return r.Format("json") })
	if err != nil {
		t.Fatalf("format: %v", err)
	}
	if !strings.Contains(out, "Test") {
		t.Error("expected subject in output")
	}
}

func TestExtractOutputJSON(t *testing.T) {
	eo := ExtractOutput{Code: "123456", Email: EmailOutput{Subject: "Code"}}
	r := Success(eo)
	out, err := captureStdout(func() error { return r.Format("json") })
	if err != nil {
		t.Fatalf("format: %v", err)
	}
	if !strings.Contains(out, "123456") {
		t.Error("expected code 123456 in output")
	}
}
