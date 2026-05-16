package result

import (
	"encoding/json"
	"fmt"
	"os"

	"gopkg.in/yaml.v3"
)

// Result is the standard output envelope for all commands.
type Result struct {
	IsSuccess bool        `json:"is_success" yaml:"is_success" toml:"is_success"`
	ErrorMsg  string      `json:"error_msg" yaml:"error_msg" toml:"error_msg"`
	Data      interface{} `json:"data,omitempty" yaml:"data,omitempty" toml:"data,omitempty"`
}

func Success(data interface{}) Result {
	return Result{IsSuccess: true, Data: data}
}

func Error(msg string) Result {
	return Result{IsSuccess: false, ErrorMsg: msg}
}

func Errorf(format string, args ...interface{}) Result {
	return Result{IsSuccess: false, ErrorMsg: fmt.Sprintf(format, args...)}
}

// ——— Command-specific output types ———

type InboxOutput struct {
	ID           string `json:"id" yaml:"id"`
	EmailAddress string `json:"email_address" yaml:"email_address"`
	Name         string `json:"name,omitempty" yaml:"name,omitempty"`
	CreatedAt    string `json:"created_at,omitempty" yaml:"created_at,omitempty"`
}

type EmailOutput struct {
	ID        string `json:"id" yaml:"id"`
	Subject   string `json:"subject" yaml:"subject"`
	Body      string `json:"body" yaml:"body"`
	From      string `json:"from" yaml:"from"`
	To        string `json:"to" yaml:"to"`
	CreatedAt string `json:"created_at" yaml:"created_at"`
}

type CaptchaOutput struct {
	Code string `json:"code" yaml:"code"`
}

type ExtractOutput struct {
	Code  string      `json:"code" yaml:"code"`
	Email EmailOutput `json:"email" yaml:"email"`
}

// Format writes r to stdout in the requested format (json, yaml).
func (r Result) Format(outputFormat string) error {
	var out []byte
	var err error

	switch outputFormat {
	case "json":
		out, err = json.MarshalIndent(r, "", "  ")
		if err != nil {
			return fmt.Errorf("json marshal: %w", err)
		}
	case "yaml", "yml":
		out, err = yaml.Marshal(r)
		if err != nil {
			return fmt.Errorf("yaml marshal: %w", err)
		}
	default:
		return fmt.Errorf("unsupported output format: %s (use json, yaml)", outputFormat)
	}

	out = append(out, '\n')
	_, err = os.Stdout.Write(out)
	return err
}
