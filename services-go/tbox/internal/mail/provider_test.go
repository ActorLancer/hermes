package mail

import "testing"

func TestParseProvider(t *testing.T) {
	if _, err := ParseProvider("qq"); err != nil {
		t.Fatalf("parse qq: %v", err)
	}
	if _, err := ParseProvider("unknown"); err == nil {
		t.Fatal("expected parse error for unknown provider")
	}
}

func TestResolveConnectionSettings(t *testing.T) {
	settings, err := ResolveConnectionSettings(AccountConfig{
		Provider: "zoho",
		Email:    "a@zoho.eu",
		Region:   "eu",
	})
	if err != nil {
		t.Fatalf("resolve settings: %v", err)
	}
	if settings.IMAPHost != "imap.zoho.eu" {
		t.Fatalf("expected imap.zoho.eu, got %s", settings.IMAPHost)
	}
	if settings.IMAPAddress() != "imap.zoho.eu:993" {
		t.Fatalf("unexpected address: %s", settings.IMAPAddress())
	}
}

func TestResolveConnectionSettingsWithOverride(t *testing.T) {
	settings, err := ResolveConnectionSettings(AccountConfig{
		Provider:         "qq",
		Email:            "demo@qq.com",
		IMAPHostOverride: "imap.custom.test",
	})
	if err != nil {
		t.Fatalf("resolve settings: %v", err)
	}
	if settings.IMAPHost != "imap.custom.test" {
		t.Fatalf("expected override host, got %s", settings.IMAPHost)
	}
}

func TestResolveConnectionSettingsInferMismatch(t *testing.T) {
	_, err := ResolveConnectionSettings(AccountConfig{
		Provider:          "qq",
		Email:             "a@outlook.com",
		AutoInferProvider: true,
	})
	if err == nil {
		t.Fatal("expected infer mismatch error")
	}
}

func TestResolveConnectionSettingsAllowsCustomDomainWithOverride(t *testing.T) {
	settings, err := ResolveConnectionSettings(AccountConfig{
		Provider:         "zoho",
		Email:            "user@custom-domain.example",
		IMAPHostOverride: "imap.zoho.eu",
	})
	if err != nil {
		t.Fatalf("expected no error with host override, got %v", err)
	}
	if settings.IMAPHost != "imap.zoho.eu" {
		t.Fatalf("expected override host, got %s", settings.IMAPHost)
	}
}
