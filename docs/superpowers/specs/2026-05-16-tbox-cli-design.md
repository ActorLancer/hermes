# tbox — Test Automation Mail CLI

## Purpose

A Go CLI tool for test automation that manages MailSlurp inboxes and extracts email verification codes. Used by integration test scripts to automate registration/login flows that require email verification.

## Tech Stack

- Go 1.26, module: `hermes/services-go/tbox`
- Cobra (CLI), Viper (config), MailSlurp Go SDK
- Built-in `regexp` for verification code extraction (no external lib)

## CLI Command Tree

```
tbox
├── inbox create     [--count N]                  # Create N random permanent inboxes
├── inbox list                                     # List all inboxes
├── inbox clean      <inbox-id>                    # Delete all emails in an inbox
├── inbox delete     <inbox-id>                    # Delete an inbox permanently
├── email latest     <inbox-id>                    # Get latest email (subject, body, from, to)
└── email extract    <inbox-id> [--pattern <re>]   # Extract verification code from latest email
```

Global flags: `--output json|yaml|toml` (default: json), `--config <path>`

## Output Envelope

```json
{ "is_success": true, "error_msg": "", "data": { ... } }
```

- `is_success: false` + `error_msg` on any error
- `data` carries command-specific payload on success

## Project Structure

```
services-go/tbox/
├── main.go
├── config/
│   ├── .env              # MAILSLURP_API_KEY (copied from ~/temp/py/.env)
│   └── config.yaml        # optional overrides
├── cmd/
│   ├── root.go            # root command + global flags
│   ├── inbox.go           # inbox subcommands
│   └── email.go           # email subcommands
└── internal/
    ├── config/config.go   # Config struct + Viper loader
    ├── client/client.go   # MailSlurp SDK wrapper
    ├── extractor/code.go  # regex-based verification code extraction
    └── result/result.go   # structured output types + formatter (JSON/YAML/TOML)
```

## Config Loading (Viper priority)

1. CLI flags (`--output`, `--config`)
2. Env vars (`MAILSLURP_API_KEY`)
3. `config/.env`
4. `config/config.yaml`
5. Built-in defaults

## Verification Code Extraction

Default regex: `\d{4,8}` (4-8 digit numeric codes). Overridable via `--pattern`.

## Testing

All integration tests hit real MailSlurp API with the configured API key. Tests cover: inbox CRUD, email retrieval, code extraction, error handling, output formatting.
