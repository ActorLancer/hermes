package config

import (
	"fmt"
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

type Config struct {
	OutputFormat        string        `mapstructure:"output_format"`
	RequestDelaySeconds int           `mapstructure:"request_delay_seconds"`
	MailAccounts        []MailAccount `mapstructure:"mail_accounts"`
}

func Load(cfgFile string) (*Config, error) {
	v := viper.New()

	v.SetDefault("output_format", "json")
	v.SetDefault("request_delay_seconds", 10)

	// Env vars must be registered BEFORE reading config files so they take
	// precedence. BindEnv + AutomaticEnv give env vars the highest priority.
	v.AutomaticEnv()
	v.SetEnvPrefix("")
	v.BindEnv("output_format", "TBOX_OUTPUT_FORMAT")
	v.BindEnv("request_delay_seconds", "TBOX_REQUEST_DELAY_SECONDS")

	// Read config.yaml (lowest file priority)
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

	// Read .env from config directory (overrides config.yaml, but env vars win)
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

	// Also merge CWD .env (lowest priority among env files)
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
		cfg.RequestDelaySeconds = 10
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
