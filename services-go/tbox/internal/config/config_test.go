package config

import (
	"os"
	"path/filepath"
	"testing"
)

func TestLoadMailpitDefaultSource(t *testing.T) {
	dir := t.TempDir()
	cfgPath := filepath.Join(dir, "config.yaml")

	content := `output_format: yaml
request_delay_seconds: 7
mail_source: mailpit
mailpit:
  base_url: "http://localhost:8025"
  request_timeout_seconds: 12
`
	if err := os.WriteFile(cfgPath, []byte(content), 0o600); err != nil {
		t.Fatalf("write config: %v", err)
	}

	cfg, err := Load(cfgPath)
	if err != nil {
		t.Fatalf("load config: %v", err)
	}
	if cfg.MailSource != "mailpit" {
		t.Fatalf("expected mail_source=mailpit, got %s", cfg.MailSource)
	}
	if cfg.Mailpit.BaseURL != "http://localhost:8025" {
		t.Fatalf("unexpected base_url: %s", cfg.Mailpit.BaseURL)
	}
	if cfg.Mailpit.RequestTimeoutSeconds != 12 {
		t.Fatalf("unexpected request timeout: %d", cfg.Mailpit.RequestTimeoutSeconds)
	}
}

func TestLoadMailpitRejectsNonLocalhost(t *testing.T) {
	dir := t.TempDir()
	cfgPath := filepath.Join(dir, "config.yaml")
	content := `mail_source: mailpit
mailpit:
  base_url: "http://mailpit.internal:8025"
`
	if err := os.WriteFile(cfgPath, []byte(content), 0o600); err != nil {
		t.Fatalf("write config: %v", err)
	}

	if _, err := Load(cfgPath); err == nil {
		t.Fatal("expected non-localhost mailpit base_url to fail")
	}
}

func TestLoadIMAPAndFindMailAccount(t *testing.T) {
	dir := t.TempDir()
	cfgPath := filepath.Join(dir, "config.yaml")

	content := `mail_source: imap
mail_accounts:
  - provider: "qq"
    email: "TeSt1@qq.com"
    auth_code: "auth-1"
`
	if err := os.WriteFile(cfgPath, []byte(content), 0o600); err != nil {
		t.Fatalf("write config: %v", err)
	}

	cfg, err := Load(cfgPath)
	if err != nil {
		t.Fatalf("load config: %v", err)
	}

	account, err := cfg.FindMailAccount("test1@qq.com")
	if err != nil {
		t.Fatalf("find account: %v", err)
	}
	if account.AuthCode != "auth-1" {
		t.Fatalf("expected auth-1, got %s", account.AuthCode)
	}
}

func TestFindMailAccountErrors(t *testing.T) {
	cfg := &Config{MailAccounts: []MailAccount{{Provider: "qq", Email: "a@qq.com", AuthCode: ""}}}

	if _, err := cfg.FindMailAccount(""); err == nil {
		t.Fatal("expected error for empty email")
	}
	if _, err := cfg.FindMailAccount("missing@qq.com"); err == nil {
		t.Fatal("expected not found error")
	}
	if _, err := cfg.FindMailAccount("a@qq.com"); err == nil {
		t.Fatal("expected empty auth_code error")
	}
}
