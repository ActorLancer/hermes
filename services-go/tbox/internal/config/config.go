package config

import (
	"fmt"
	"net"
	"net/url"
	"os"
	"path/filepath"
	"strings"

	"hermes/services-go/tbox/internal/mail"

	"github.com/spf13/viper"
)

type MailAccount struct {
	Provider          string `mapstructure:"provider"`
	Email             string `mapstructure:"email"`
	AuthCode          string `mapstructure:"auth_code"`
	Region            string `mapstructure:"region"`
	IMAPHostOverride  string `mapstructure:"imap_host_override"`
	AutoInferProvider bool   `mapstructure:"auto_infer_provider"`
}

type MailpitConfig struct {
	BaseURL               string `mapstructure:"base_url"`
	RequestTimeoutSeconds int    `mapstructure:"request_timeout_seconds"`
}

type Config struct {
	OutputFormat        string        `mapstructure:"output_format"`
	RequestDelaySeconds int           `mapstructure:"request_delay_seconds"`
	MailSource          string        `mapstructure:"mail_source"`
	Mailpit             MailpitConfig `mapstructure:"mailpit"`
	MailAccounts        []MailAccount `mapstructure:"mail_accounts"`
}

func Load(cfgFile string) (*Config, error) {
	v := viper.New()

	v.SetDefault("output_format", "json")
	v.SetDefault("request_delay_seconds", 5)
	v.SetDefault("mail_source", "mailpit")
	v.SetDefault("mailpit.request_timeout_seconds", 10)

	v.AutomaticEnv()
	v.SetEnvPrefix("")
	_ = v.BindEnv("output_format", "TBOX_OUTPUT_FORMAT")
	_ = v.BindEnv("request_delay_seconds", "TBOX_REQUEST_DELAY_SECONDS")
	_ = v.BindEnv("mail_source", "TBOX_MAIL_SOURCE")
	_ = v.BindEnv("mailpit.base_url", "TBOX_MAILPIT_BASE_URL")
	_ = v.BindEnv("mailpit.request_timeout_seconds", "TBOX_MAILPIT_REQUEST_TIMEOUT_SECONDS")

	if cfgFile != "" {
		v.SetConfigFile(cfgFile)
	} else {
		v.SetConfigName("config")
		v.SetConfigType("yaml")
		v.AddConfigPath(filepath.Join("config"))
		v.AddConfigPath(".")
	}
	if err := v.ReadInConfig(); err != nil {
		if _, ok := err.(viper.ConfigFileNotFoundError); !ok {
			return nil, fmt.Errorf("read config: %w", err)
		}
	}

	envFile := filepath.Join("config", ".env")
	if cfgFile != "" {
		envFile = filepath.Join(filepath.Dir(cfgFile), ".env")
	}
	if _, err := os.Stat(envFile); err == nil {
		tmp := viper.New()
		tmp.SetConfigFile(envFile)
		tmp.SetConfigType("env")
		if err := tmp.ReadInConfig(); err != nil {
			return nil, fmt.Errorf("read .env: %w", err)
		}
		for _, key := range tmp.AllKeys() {
			if !v.IsSet(key) {
				v.Set(key, tmp.Get(key))
			}
		}
	}

	if _, err := os.Stat(".env"); err == nil {
		tmp := viper.New()
		tmp.SetConfigFile(".env")
		tmp.SetConfigType("env")
		if err := tmp.ReadInConfig(); err == nil {
			for _, key := range tmp.AllKeys() {
				if !v.IsSet(key) {
					v.Set(key, tmp.Get(key))
				}
			}
		}
	}

	var cfg Config
	if err := v.Unmarshal(&cfg); err != nil {
		return nil, fmt.Errorf("unmarshal config: %w", err)
	}

	if cfg.RequestDelaySeconds <= 0 {
		cfg.RequestDelaySeconds = 5
	}
	cfg.MailSource = strings.ToLower(strings.TrimSpace(cfg.MailSource))
	if cfg.MailSource == "" {
		cfg.MailSource = "mailpit"
	}
	cfg.Mailpit.BaseURL = strings.TrimSpace(cfg.Mailpit.BaseURL)
	if cfg.Mailpit.RequestTimeoutSeconds <= 0 {
		cfg.Mailpit.RequestTimeoutSeconds = 10
	}

	for i := range cfg.MailAccounts {
		cfg.MailAccounts[i].Provider = strings.ToLower(strings.TrimSpace(cfg.MailAccounts[i].Provider))
		cfg.MailAccounts[i].Email = strings.ToLower(strings.TrimSpace(cfg.MailAccounts[i].Email))
		cfg.MailAccounts[i].AuthCode = strings.TrimSpace(cfg.MailAccounts[i].AuthCode)
		cfg.MailAccounts[i].Region = strings.ToLower(strings.TrimSpace(cfg.MailAccounts[i].Region))
		cfg.MailAccounts[i].IMAPHostOverride = strings.ToLower(strings.TrimSpace(cfg.MailAccounts[i].IMAPHostOverride))
		if cfg.MailAccounts[i].Provider == "" && cfg.MailAccounts[i].AutoInferProvider {
			if inferred, ok := mail.InferProviderByEmail(cfg.MailAccounts[i].Email); ok {
				cfg.MailAccounts[i].Provider = string(inferred)
			}
		}
	}

	switch cfg.MailSource {
	case "mailpit":
		if err := validateMailpitConfig(cfg.Mailpit); err != nil {
			return nil, err
		}
	case "imap":
		seen := make(map[string]struct{}, len(cfg.MailAccounts))
		for _, account := range cfg.MailAccounts {
			if err := validateAccount(account); err != nil {
				return nil, err
			}
			if _, exists := seen[account.Email]; exists {
				return nil, fmt.Errorf("duplicate mail account %s in config", account.Email)
			}
			seen[account.Email] = struct{}{}
		}
		if len(cfg.MailAccounts) == 0 {
			return nil, fmt.Errorf("mail_source=imap requires at least one mail_accounts entry")
		}
	default:
		return nil, fmt.Errorf("unsupported mail_source %q (allowed: mailpit, imap)", cfg.MailSource)
	}

	return &cfg, nil
}

func (c *Config) FindMailAccount(email string) (*MailAccount, error) {
	email = strings.ToLower(strings.TrimSpace(email))
	if email == "" {
		return nil, fmt.Errorf("email address is required")
	}

	for i := range c.MailAccounts {
		account := &c.MailAccounts[i]
		if account.Email == email {
			if err := validateAccount(*account); err != nil {
				return nil, err
			}
			return account, nil
		}
	}

	return nil, fmt.Errorf("mail account %s not found in config", email)
}

func validateMailpitConfig(cfg MailpitConfig) error {
	if cfg.BaseURL == "" {
		return fmt.Errorf("mailpit.base_url is required when mail_source=mailpit")
	}
	u, err := url.Parse(cfg.BaseURL)
	if err != nil {
		return fmt.Errorf("invalid mailpit.base_url: %w", err)
	}
	if u.Scheme != "http" && u.Scheme != "https" {
		return fmt.Errorf("mailpit.base_url must use http or https scheme")
	}
	host := u.Host
	if host == "" {
		return fmt.Errorf("mailpit.base_url host is required")
	}
	hostOnly := host
	if strings.Contains(hostOnly, ":") {
		parsedHost, _, err := net.SplitHostPort(hostOnly)
		if err == nil {
			hostOnly = parsedHost
		}
	}
	hostOnly = strings.ToLower(strings.TrimSpace(hostOnly))
	if hostOnly != "localhost" && hostOnly != "127.0.0.1" {
		return fmt.Errorf("mailpit.base_url must be localhost/127.0.0.1, got %q", hostOnly)
	}
	if cfg.RequestTimeoutSeconds <= 0 {
		return fmt.Errorf("mailpit.request_timeout_seconds must be > 0")
	}
	return nil
}

func validateAccount(account MailAccount) error {
	if account.Email == "" {
		return fmt.Errorf("mail account email is required")
	}
	if account.AuthCode == "" {
		return fmt.Errorf("mail account %s has empty auth_code", account.Email)
	}

	provider, err := mail.ParseProvider(account.Provider)
	if err != nil {
		return fmt.Errorf("mail account %s: %w", account.Email, err)
	}

	if account.AutoInferProvider {
		inferred, ok := mail.InferProviderByEmail(account.Email)
		if !ok {
			return fmt.Errorf("mail account %s: cannot infer provider from email domain", account.Email)
		}
		if inferred != provider {
			return fmt.Errorf("mail account %s: provider %q mismatches inferred provider %q", account.Email, provider, inferred)
		}
	}

	if account.IMAPHostOverride != "" {
		return nil
	}

	if !mail.ProviderMatchesEmailDomain(provider, account.Email) {
		return fmt.Errorf("mail account %s: provider %q does not match email domain", account.Email, provider)
	}

	return nil
}
