package mail

import (
	"fmt"
	"net"
	"strconv"
	"strings"
)

// ConnectionSettings contains resolved IMAP/TLS runtime settings.
type ConnectionSettings struct {
	Provider      Provider
	IMAPHost      string
	IMAPPort      int
	TLSServerName string
	AuthMode      AuthMode
}

// AccountConfig is the minimal account shape required for profile resolution.
type AccountConfig struct {
	Provider          string
	Email             string
	Region            string
	IMAPHostOverride  string
	AutoInferProvider bool
}

func ResolveConnectionSettings(account AccountConfig) (ConnectionSettings, error) {
	provider, err := ParseProvider(account.Provider)
	if err != nil {
		return ConnectionSettings{}, err
	}

	if account.AutoInferProvider {
		inferred, ok := InferProviderByEmail(account.Email)
		if !ok {
			return ConnectionSettings{}, fmt.Errorf("cannot infer provider from email %q", account.Email)
		}
		if inferred != provider {
			return ConnectionSettings{}, fmt.Errorf("provider %q mismatches inferred provider %q", provider, inferred)
		}
	}

	override := strings.TrimSpace(strings.ToLower(account.IMAPHostOverride))
	if override == "" && !ProviderMatchesEmailDomain(provider, account.Email) {
		return ConnectionSettings{}, fmt.Errorf("provider %q does not match email domain %q", provider, DomainFromEmail(account.Email))
	}

	profile, err := GetProviderProfile(provider)
	if err != nil {
		return ConnectionSettings{}, err
	}

	host := profile.IMAPHost
	if provider == ProviderZoho {
		if regionHost, ok := ResolveZohoHost(account.Region); ok {
			host = regionHost
		}
	}

	if override != "" {
		host = override
	}

	return ConnectionSettings{
		Provider:      provider,
		IMAPHost:      host,
		IMAPPort:      profile.IMAPPort,
		TLSServerName: host,
		AuthMode:      profile.AuthMode,
	}, nil
}

func (s ConnectionSettings) IMAPAddress() string {
	return net.JoinHostPort(s.IMAPHost, strconv.Itoa(s.IMAPPort))
}
