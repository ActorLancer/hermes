package mail

import "fmt"

// Credentials represents IMAP login credentials.
type Credentials struct {
	Username string
	Secret   string
}

// AuthStrategy allows future auth mode extensions (e.g., OAuth2 SASL).
type AuthStrategy interface {
	Name() string
	Build(email, authCode string) (Credentials, error)
}

type plainPasswordAuth struct{}

func (plainPasswordAuth) Name() string {
	return string(AuthModeAppPassword)
}

func (plainPasswordAuth) Build(email, authCode string) (Credentials, error) {
	if email == "" {
		return Credentials{}, fmt.Errorf("email is required")
	}
	if authCode == "" {
		return Credentials{}, fmt.Errorf("auth_code is required")
	}
	return Credentials{Username: email, Secret: authCode}, nil
}

type unsupportedOAuth2Auth struct{}

func (unsupportedOAuth2Auth) Name() string {
	return string(AuthModeOAuth2Required)
}

func (unsupportedOAuth2Auth) Build(email, _ string) (Credentials, error) {
	return Credentials{}, fmt.Errorf("provider for %s requires OAuth2/Modern Auth; current version only supports auth_code login", email)
}

func StrategyForMode(mode AuthMode) AuthStrategy {
	switch mode {
	case AuthModeOAuth2Required:
		return unsupportedOAuth2Auth{}
	case AuthModeAppPassword:
		fallthrough
	default:
		return plainPasswordAuth{}
	}
}
