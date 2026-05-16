package config

import (
	"fmt"
	"os"
	"path/filepath"
	"strings"

	"github.com/spf13/viper"
)

type QQAccount struct {
	Email    string `mapstructure:"email"`
	AuthCode string `mapstructure:"auth_code"`
}

type Config struct {
	OutputFormat        string      `mapstructure:"output_format"`
	RequestDelaySeconds int         `mapstructure:"request_delay_seconds"`
	QQAccounts          []QQAccount `mapstructure:"qq_accounts"`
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

	for i := range cfg.QQAccounts {
		cfg.QQAccounts[i].Email = strings.ToLower(strings.TrimSpace(cfg.QQAccounts[i].Email))
		cfg.QQAccounts[i].AuthCode = strings.TrimSpace(cfg.QQAccounts[i].AuthCode)
	}

	return &cfg, nil
}

func (c *Config) FindQQAccount(email string) (*QQAccount, error) {
	email = strings.ToLower(strings.TrimSpace(email))
	if email == "" {
		return nil, fmt.Errorf("qq email address is required")
	}

	for i := range c.QQAccounts {
		account := &c.QQAccounts[i]
		if account.Email == email {
			if account.AuthCode == "" {
				return nil, fmt.Errorf("qq account %s has empty auth_code", email)
			}
			return account, nil
		}
	}

	return nil, fmt.Errorf("qq account %s not found in config", email)
}
