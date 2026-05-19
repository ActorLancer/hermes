package mail

import "testing"

func TestPlainPasswordAuth(t *testing.T) {
	creds, err := StrategyForMode(AuthModeAppPassword).Build("demo@qq.com", "secret")
	if err != nil {
		t.Fatalf("build creds: %v", err)
	}
	if creds.Username != "demo@qq.com" || creds.Secret != "secret" {
		t.Fatalf("unexpected credentials: %+v", creds)
	}
}

func TestOAuth2RequiredStrategy(t *testing.T) {
	if _, err := StrategyForMode(AuthModeOAuth2Required).Build("demo@outlook.com", "secret"); err == nil {
		t.Fatal("expected oauth2 required error")
	}
}
