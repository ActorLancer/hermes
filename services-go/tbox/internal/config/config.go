package config

import (
	"fmt"
	"os"
	"path/filepath"

	"github.com/spf13/viper"
)

type Config struct {
	MailSlurpAPIKey string `mapstructure:"mailslurp_api_key"`
	OutputFormat    string `mapstructure:"output_format"`
	InboxPrefix     string `mapstructure:"inbox_prefix"`
}

func Load(cfgFile string) (*Config, error) {
	v := viper.New()

	v.SetDefault("output_format", "json")
	v.SetDefault("inbox_prefix", "tbox")

	// Env vars must be registered BEFORE reading config files so they take
	// precedence. BindEnv + AutomaticEnv give env vars the highest priority.
	v.AutomaticEnv()
	v.SetEnvPrefix("")
	v.BindEnv("mailslurp_api_key", "MAILSLURP_API_KEY")
	v.BindEnv("output_format", "TBOX_OUTPUT_FORMAT")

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

	if cfg.MailSlurpAPIKey == "" {
		return nil, fmt.Errorf("MAILSLURP_API_KEY is required (set via env var MAILSLURP_API_KEY or config/.env)")
	}

	return &cfg, nil
}
