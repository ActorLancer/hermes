package main

import (
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

// ——— Test helpers ———

func projectDir(t *testing.T) string {
	t.Helper()
	dir, err := os.Getwd()
	if err != nil {
		t.Fatalf("getwd: %v", err)
	}
	for {
		if _, err := os.Stat(filepath.Join(dir, "go.mod")); err == nil {
			return dir
		}
		parent := filepath.Dir(dir)
		if parent == dir {
			t.Fatal("cannot find go.mod")
		}
		dir = parent
	}
}

func apiKey(t *testing.T) string {
	t.Helper()
	key := os.Getenv("MAILSLURP_API_KEY")
	if key != "" {
		return key
	}
	data, err := os.ReadFile(filepath.Join(projectDir(t), "config", ".env"))
	if err != nil {
		t.Fatalf("read config/.env: %v", err)
	}
	for _, line := range strings.Split(string(data), "\n") {
		line = strings.TrimSpace(line)
		if strings.HasPrefix(line, "MAILSLURP_API_KEY=") {
			return strings.TrimPrefix(line, "MAILSLURP_API_KEY=")
		}
	}
	t.Fatal("MAILSLURP_API_KEY not found")
	return ""
}

func runTbox(t *testing.T, args ...string) string {
	t.Helper()
	cmd := exec.Command("go", append([]string{"run", "."}, args...)...)
	cmd.Dir = projectDir(t)
	cmd.Env = append(os.Environ(),
		"GOPROXY=https://goproxy.cn,direct",
		"MAILSLURP_API_KEY="+apiKey(t),
	)
	out, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("tbox %s: %s (exit err: %v)", strings.Join(args, " "), string(out), err)
	}
	return string(out)
}

func runTboxRaw(t *testing.T, args ...string) (string, error) {
	t.Helper()
	cmd := exec.Command("go", append([]string{"run", "."}, args...)...)
	cmd.Dir = projectDir(t)
	cmd.Env = append(os.Environ(),
		"GOPROXY=https://goproxy.cn,direct",
		"MAILSLURP_API_KEY="+apiKey(t),
	)
	out, err := cmd.CombinedOutput()
	return string(out), err
}

type resultEnvelope struct {
	IsSuccess bool            `json:"is_success"`
	ErrorMsg  string          `json:"error_msg"`
	Data      json.RawMessage `json:"data"`
}

type inboxData struct {
	ID           string `json:"id"`
	EmailAddress string `json:"email_address"`
}

func parseResult(t *testing.T, raw string) resultEnvelope {
	t.Helper()
	var r resultEnvelope
	if err := json.Unmarshal([]byte(raw), &r); err != nil {
		t.Fatalf("parse json: %v\nraw: %s", err, raw)
	}
	return r
}

func quotaExceeded(raw string) bool {
	return strings.Contains(raw, "426 Upgrade Required") || strings.Contains(raw, "W_429_SUBSCRIPTION_FREE_LIMIT")
}

// ——— Tests ———

func TestInboxCreateListDelete(t *testing.T) {
	// Create
	out := runTbox(t, "inbox", "create")
	if quotaExceeded(out) {
		t.Skip("MailSlurp monthly quota exceeded — skipping integration test")
	}
	r := parseResult(t, out)
	if !r.IsSuccess {
		t.Fatalf("create inbox failed: %s", r.ErrorMsg)
	}
	var inbox inboxData
	json.Unmarshal(r.Data, &inbox)
	if inbox.ID == "" || inbox.EmailAddress == "" {
		t.Fatal("inbox ID or email address empty")
	}
	t.Logf("Created: %s <%s>", inbox.ID, inbox.EmailAddress)

	// List — verify inbox appears
	out = runTbox(t, "inbox", "list")
	r = parseResult(t, out)
	if !r.IsSuccess {
		t.Fatalf("list failed: %s", r.ErrorMsg)
	}
	var inboxes []inboxData
	json.Unmarshal(r.Data, &inboxes)
	found := false
	for _, ib := range inboxes {
		if ib.ID == inbox.ID {
			found = true
			break
		}
	}
	if !found {
		t.Fatal("created inbox not found in list")
	}

	// Delete
	out = runTbox(t, "inbox", "delete", inbox.ID)
	r = parseResult(t, out)
	if !r.IsSuccess {
		t.Fatalf("delete failed: %s", r.ErrorMsg)
	}

	// Verify gone — second delete should fail
	raw, _ := runTboxRaw(t, "inbox", "delete", inbox.ID)
	r = parseResult(t, raw)
	if r.IsSuccess {
		t.Error("second delete should have failed for non-existent inbox")
	}
}

func TestInboxCreateMultiple(t *testing.T) {
	out := runTbox(t, "inbox", "create", "--count", "2")
	if quotaExceeded(out) {
		t.Skip("MailSlurp monthly quota exceeded — skipping integration test")
	}
	r := parseResult(t, out)
	if !r.IsSuccess {
		t.Fatalf("create multiple failed: %s", r.ErrorMsg)
	}
	var inboxes []inboxData
	json.Unmarshal(r.Data, &inboxes)
	if len(inboxes) != 2 {
		t.Fatalf("expected 2 inboxes, got %d", len(inboxes))
	}
	// Cleanup
	for _, ib := range inboxes {
		runTbox(t, "inbox", "delete", ib.ID)
	}
}

func TestInboxClean(t *testing.T) {
	out := runTbox(t, "inbox", "create")
	if quotaExceeded(out) {
		t.Skip("MailSlurp monthly quota exceeded — skipping integration test")
	}
	r := parseResult(t, out)
	var inbox inboxData
	json.Unmarshal(r.Data, &inbox)
	defer runTbox(t, "inbox", "delete", inbox.ID)

	// Clean empty inbox — should succeed
	out = runTbox(t, "inbox", "clean", inbox.ID)
	r = parseResult(t, out)
	if !r.IsSuccess {
		t.Fatalf("clean failed: %s", r.ErrorMsg)
	}
}

func TestEmailOperationsOnEmptyInbox(t *testing.T) {
	out := runTbox(t, "inbox", "create")
	if quotaExceeded(out) {
		t.Skip("MailSlurp monthly quota exceeded — skipping integration test")
	}
	r := parseResult(t, out)
	var inbox inboxData
	json.Unmarshal(r.Data, &inbox)
	defer runTbox(t, "inbox", "delete", inbox.ID)

	// Latest email on empty inbox
	raw, _ := runTboxRaw(t, "email", "latest", inbox.ID)
	r = parseResult(t, raw)
	if r.IsSuccess {
		t.Error("expected failure for latest email on empty inbox")
	} else {
		t.Logf("latest email correctly errored: %s", r.ErrorMsg)
	}

	// Extract code on empty inbox
	raw, _ = runTboxRaw(t, "email", "extract", inbox.ID)
	r = parseResult(t, raw)
	if r.IsSuccess {
		t.Error("expected failure for extract on empty inbox")
	} else {
		t.Logf("extract correctly errored: %s", r.ErrorMsg)
	}

	// Custom pattern on empty inbox
	raw, _ = runTboxRaw(t, "email", "extract", inbox.ID, "--pattern", "\\d{6}")
	r = parseResult(t, raw)
	if r.IsSuccess {
		t.Error("expected failure for custom pattern extract on empty inbox")
	}
}

func TestOutputFormats(t *testing.T) {
	out := runTbox(t, "inbox", "create")
	if quotaExceeded(out) {
		t.Skip("MailSlurp monthly quota exceeded — skipping integration test")
	}
	r := parseResult(t, out)
	var inbox inboxData
	json.Unmarshal(r.Data, &inbox)
	defer runTbox(t, "inbox", "delete", inbox.ID)

	// JSON output (default)
	if !strings.Contains(out, `"is_success"`) {
		t.Error("JSON output missing is_success")
	}

	// YAML output
	yamlOut := runTbox(t, "inbox", "list", "--output", "yaml")
	if !strings.Contains(yamlOut, "is_success") {
		t.Error("YAML output missing is_success")
	}

	// Unsupported format
	raw, _ := runTboxRaw(t, "inbox", "list", "--output", "toml")
	r = parseResult(t, raw)
	if r.IsSuccess {
		t.Error("expected failure for unsupported output format")
	}
}

func TestMissingAPIKey(t *testing.T) {
	pd := projectDir(t)
	tmpDir := t.TempDir()

	// Build binary
	binPath := filepath.Join(t.TempDir(), "tbox")
	build := exec.Command("go", "build", "-o", binPath, ".")
	build.Dir = pd
	build.Env = append(os.Environ(), "GOPROXY=https://goproxy.cn,direct")
	if out, err := build.CombinedOutput(); err != nil {
		t.Fatalf("build: %v\n%s", err, string(out))
	}

	// Run from temp dir without any config files
	cmd := exec.Command(binPath, "inbox", "list")
	cmd.Dir = tmpDir
	cmd.Env = append(os.Environ(), "MAILSLURP_API_KEY=")
	out, err := cmd.CombinedOutput()
	if err == nil {
		t.Errorf("expected failure with missing API key, got: %s", string(out))
	} else {
		t.Logf("correctly errored: %s", string(out))
	}
}

func TestErrorHandling(t *testing.T) {
	tests := []struct {
		args []string
		name string
	}{
		{[]string{"inbox", "delete", "non-existent-id"}, "delete non-existent"},
		{[]string{"inbox", "clean", "non-existent-id"}, "clean non-existent"},
		{[]string{"email", "latest", "non-existent-id"}, "latest non-existent"},
		{[]string{"email", "extract", "non-existent-id"}, "extract non-existent"},
	}

	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			raw, _ := runTboxRaw(t, tt.args...)
			if quotaExceeded(raw) {
				t.Skip("MailSlurp quota exceeded")
			}
			r := parseResult(t, raw)
			if r.IsSuccess {
				t.Errorf("%s: expected failure but got success", tt.name)
			} else {
				t.Logf("%s: correctly errored: %s", tt.name, r.ErrorMsg)
			}
		})
	}
}

// --- Captcha OCR tests ---

func TestCaptchaSolveImage(t *testing.T) {
	imagePath := filepath.Join(projectDir(t), "captcha_ocr", "a.png")
	out := runTbox(t, "captcha", "solve", "--image", imagePath)
	r := parseResult(t, out)
	if !r.IsSuccess {
		t.Fatalf("solve failed: %s", r.ErrorMsg)
	}
	var data struct {
		Code string `json:"code"`
	}
	json.Unmarshal(r.Data, &data)
	if data.Code == "" {
		t.Error("expected non-empty code")
	}
	t.Logf("OCR result: %s", data.Code)
}

func TestCaptchaSolveMissingArgs(t *testing.T) {
	raw, _ := runTboxRaw(t, "captcha", "solve")
	r := parseResult(t, raw)
	if r.IsSuccess {
		t.Error("expected failure with no arguments")
	} else {
		t.Logf("correctly errored: %s", r.ErrorMsg)
	}
}

func TestCaptchaSolveInvalidPath(t *testing.T) {
	raw, _ := runTboxRaw(t, "captcha", "solve", "--image", "/nonexistent/captcha.png")
	r := parseResult(t, raw)
	if r.IsSuccess {
		t.Error("expected failure with invalid path")
	} else {
		t.Logf("correctly errored: %s", r.ErrorMsg)
	}
}

func TestCaptchaSolveInvalidBase64(t *testing.T) {
	raw, _ := runTboxRaw(t, "captcha", "solve", "--base64", "!!!not-valid-base64!!!")
	r := parseResult(t, raw)
	if r.IsSuccess {
		t.Error("expected failure with invalid base64")
	} else {
		t.Logf("correctly errored: %s", r.ErrorMsg)
	}
}
