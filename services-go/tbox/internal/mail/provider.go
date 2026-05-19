package mail

import (
	"fmt"
	"strings"
)

// Provider identifies an email service provider.
type Provider string

const (
	ProviderQQ      Provider = "qq"
	ProviderOutlook Provider = "outlook"
	Provider163     Provider = "163"
	ProviderZoho    Provider = "zoho"
)

// AuthMode declares which auth flow a provider profile expects.
type AuthMode string

const (
	AuthModeAppPassword    AuthMode = "app_password"
	AuthModeOAuth2Required AuthMode = "oauth2_required"
)

// ProviderProfile stores IMAP connection defaults and provider constraints.
type ProviderProfile struct {
	Provider       Provider
	IMAPHost       string
	IMAPPort       int
	TLSServerName  string
	AuthMode       AuthMode
	AllowedDomains []string
}

var providerProfiles = map[Provider]ProviderProfile{
	ProviderQQ: {
		Provider:       ProviderQQ,
		IMAPHost:       "imap.qq.com",
		IMAPPort:       993,
		TLSServerName:  "imap.qq.com",
		AuthMode:       AuthModeAppPassword,
		AllowedDomains: []string{"qq.com"},
	},
	ProviderOutlook: {
		Provider:       ProviderOutlook,
		IMAPHost:       "outlook.office365.com",
		IMAPPort:       993,
		TLSServerName:  "outlook.office365.com",
		AuthMode:       AuthModeAppPassword,
		AllowedDomains: []string{"outlook.com", "hotmail.com", "live.com", "msn.com"},
	},
	Provider163: {
		Provider:       Provider163,
		IMAPHost:       "imap.163.com",
		IMAPPort:       993,
		TLSServerName:  "imap.163.com",
		AuthMode:       AuthModeAppPassword,
		AllowedDomains: []string{"163.com"},
	},
	ProviderZoho: {
		Provider:      ProviderZoho,
		IMAPHost:      "imap.zoho.com",
		IMAPPort:      993,
		TLSServerName: "imap.zoho.com",
		AuthMode:      AuthModeAppPassword,
		AllowedDomains: []string{
			"zohomail.com", "zoho.com", "zoho.eu", "zoho.in", "zoho.com.au", "zoho.jp", "zoho.com.cn",
		},
	},
}

var zohoRegionHosts = map[string]string{
	"us": "imap.zoho.com",
	"eu": "imap.zoho.eu",
	"in": "imap.zoho.in",
	"au": "imap.zoho.com.au",
	"jp": "imap.zoho.jp",
	"cn": "imap.zoho.com.cn",
}

func ParseProvider(raw string) (Provider, error) {
	value := strings.ToLower(strings.TrimSpace(raw))
	switch Provider(value) {
	case ProviderQQ, ProviderOutlook, Provider163, ProviderZoho:
		return Provider(value), nil
	default:
		return "", fmt.Errorf("unsupported provider %q (allowed: qq, outlook, 163, zoho)", raw)
	}
}

func GetProviderProfile(provider Provider) (ProviderProfile, error) {
	profile, ok := providerProfiles[provider]
	if !ok {
		return ProviderProfile{}, fmt.Errorf("provider profile not found for %q", provider)
	}
	return profile, nil
}

func ResolveZohoHost(region string) (string, bool) {
	value := strings.ToLower(strings.TrimSpace(region))
	if value == "" {
		return "", false
	}
	host, ok := zohoRegionHosts[value]
	return host, ok
}

func DomainFromEmail(email string) string {
	email = strings.ToLower(strings.TrimSpace(email))
	at := strings.LastIndex(email, "@")
	if at <= 0 || at+1 >= len(email) {
		return ""
	}
	return email[at+1:]
}

func InferProviderByEmail(email string) (Provider, bool) {
	domain := DomainFromEmail(email)
	switch domain {
	case "qq.com":
		return ProviderQQ, true
	case "outlook.com", "hotmail.com", "live.com", "msn.com":
		return ProviderOutlook, true
	case "163.com":
		return Provider163, true
	}

	if strings.HasPrefix(domain, "zoho.") || domain == "zoho.com" || domain == "zohomail.com" {
		return ProviderZoho, true
	}

	return "", false
}

func ProviderMatchesEmailDomain(provider Provider, email string) bool {
	profile, err := GetProviderProfile(provider)
	if err != nil {
		return false
	}
	domain := DomainFromEmail(email)
	if domain == "" {
		return false
	}
	for _, allowed := range profile.AllowedDomains {
		if domain == allowed {
			return true
		}
	}
	return false
}
