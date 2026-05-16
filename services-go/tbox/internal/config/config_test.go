package config

import (
	"path/filepath"
	"testing"

	"os"
)

func TestLoadAndFindQQAccount(t *testing.T) {
	dir := t.TempDir()
	cfgPath := filepath.Join(dir, "config.yaml")

	content := `output_format: yaml
request_delay_seconds: 9
qq_accounts:
  - email: "TeSt1@qq.com"
    auth_code: "auth-1"
  - email: "test2@qq.com"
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

	account, err := cfg.FindQQAccount("test1@qq.com")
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

	content := `qq_accounts:
  - email: "test@qq.com"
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

func TestFindQQAccountErrors(t *testing.T) {
	cfg := &Config{QQAccounts: []QQAccount{{Email: "a@qq.com", AuthCode: ""}}}

	if _, err := cfg.FindQQAccount(""); err == nil {
		t.Fatal("expected error for empty email")
	}
	if _, err := cfg.FindQQAccount("missing@qq.com"); err == nil {
		t.Fatal("expected not found error")
	}
	if _, err := cfg.FindQQAccount("a@qq.com"); err == nil {
		t.Fatal("expected empty auth_code error")
	}
}
