package config

import (
	"os"
	"path/filepath"
	"testing"
)

func TestLoadAndFindMailAccount(t *testing.T) {
	dir := t.TempDir()
	cfgPath := filepath.Join(dir, "config.yaml")

	content := `output_format: yaml
request_delay_seconds: 9
mail_accounts:
  - provider: "qq"
    email: "TeSt1@qq.com"
    auth_code: "auth-1"
  - provider: "163"
    email: "test2@163.com"
    auth_code: "auth-2"
`
	if err := os.WriteFile(cfgPath, []byte(content), 0o600); err != nil {
		t.Fatalf("write config: %v", err)
	}

	cfg, err := Load(cfgPath)
	if err != nil {
		t.Fatalf("load config: %v", err)
	}

	if cfg.OutputFormat != "yaml" {
		t.Fatalf("expected output_format=yaml, got %s", cfg.OutputFormat)
	}
	if cfg.RequestDelaySeconds != 9 {
		t.Fatalf("expected request_delay_seconds=9, got %d", cfg.RequestDelaySeconds)
	}

	account, err := cfg.FindMailAccount("test1@qq.com")
	if err != nil {
		t.Fatalf("find account: %v", err)
	}
	if account.AuthCode != "auth-1" {
		t.Fatalf("expected auth-1, got %s", account.AuthCode)
	}
}

func TestDefaultRequestDelay(t *testing.T) {
	dir := t.TempDir()
	cfgPath := filepath.Join(dir, "config.yaml")

	content := `mail_accounts:
  - provider: "qq"
    email: "test@qq.com"
    auth_code: "auth-code"
request_delay_seconds: 0
`
	if err := os.WriteFile(cfgPath, []byte(content), 0o600); err != nil {
		t.Fatalf("write config: %v", err)
	}

	cfg, err := Load(cfgPath)
	if err != nil {
		t.Fatalf("load config: %v", err)
	}
	if cfg.RequestDelaySeconds != 10 {
		t.Fatalf("expected default 10, got %d", cfg.RequestDelaySeconds)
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

func TestFindMailAccountAutoInferMismatch(t *testing.T) {
	cfg := &Config{MailAccounts: []MailAccount{{
		Provider:          "qq",
		Email:             "user@outlook.com",
		AuthCode:          "secret",
		AutoInferProvider: true,
	}}}

	if _, err := cfg.FindMailAccount("user@outlook.com"); err == nil {
		t.Fatal("expected mismatch error")
	}
}

func TestLoadAutoInferProviderWhenProviderEmpty(t *testing.T) {
	dir := t.TempDir()
	cfgPath := filepath.Join(dir, "config.yaml")

	content := `mail_accounts:
  - provider: ""
    email: "infer@qq.com"
    auth_code: "auth-code"
    auto_infer_provider: true
`
	if err := os.WriteFile(cfgPath, []byte(content), 0o600); err != nil {
		t.Fatalf("write config: %v", err)
	}

	cfg, err := Load(cfgPath)
	if err != nil {
		t.Fatalf("load config: %v", err)
	}
	account, err := cfg.FindMailAccount("infer@qq.com")
	if err != nil {
		t.Fatalf("find account: %v", err)
	}
	if account.Provider != "qq" {
		t.Fatalf("expected provider qq, got %q", account.Provider)
	}
}

func TestLoadDuplicateMailAccount(t *testing.T) {
	dir := t.TempDir()
	cfgPath := filepath.Join(dir, "config.yaml")

	content := `mail_accounts:
  - provider: "qq"
    email: "dup@qq.com"
    auth_code: "a"
  - provider: "qq"
    email: "dup@qq.com"
    auth_code: "b"
`
	if err := os.WriteFile(cfgPath, []byte(content), 0o600); err != nil {
		t.Fatalf("write config: %v", err)
	}

	if _, err := Load(cfgPath); err == nil {
		t.Fatal("expected duplicate account error")
	}
}

func TestFindMailAccountAllowsDomainMismatchWithOverride(t *testing.T) {
	cfg := &Config{MailAccounts: []MailAccount{{
		Provider:         "zoho",
		Email:            "user@custom-domain.example",
		AuthCode:         "secret",
		IMAPHostOverride: "imap.zoho.eu",
	}}}

	if _, err := cfg.FindMailAccount("user@custom-domain.example"); err != nil {
		t.Fatalf("expected override to bypass domain mismatch: %v", err)
	}
}
