# tbox — Usage Manual

## Overview

`tbox` is a CLI tool for test automation that:
- reads latest email from configured mailbox backend (`mailpit` or `imap`)
- extracts verification code from email subject/body
- solves CAPTCHA images via OCR

## Prerequisites

- Go 1.26+ (build)
- Python 3.13+, Tesseract OCR, and `captcha_ocr/.venv` (for `captcha` command)
- Mail backend config in `config/config.yaml`

## Build

```sh
cd services-go/tbox
go build -o tbox .
```

## Configuration

Configure `config/config.yaml`:

```yaml
output_format: json
request_delay_seconds: 5

mail_source: mailpit # mailpit | imap

mailpit:
  base_url: "http://localhost:8025" # localhost/127.0.0.1 only
  request_timeout_seconds: 10

mail_accounts: # only used when mail_source=imap
  - provider: "qq"
    email: "demo@qq.com"
    auth_code: "replace-with-qq-auth-code"
```

### Config keys

| Key | Default | Description |
|-----|---------|-------------|
| `output_format` | `json` | Output format: `json` or `yaml` |
| `request_delay_seconds` | `5` | Delay before read/extract |
| `mail_source` | `mailpit` | Mailbox backend: `mailpit` or `imap` |
| `mailpit.base_url` | required | Mailpit base URL; must be localhost/127.0.0.1 |
| `mailpit.request_timeout_seconds` | `10` | HTTP timeout for Mailpit API |
| `mail_accounts` | `[]` | IMAP accounts, required only when `mail_source=imap` |

### Environment overrides

- `TBOX_MAIL_SOURCE`
- `TBOX_MAILPIT_BASE_URL`
- `TBOX_MAILPIT_REQUEST_TIMEOUT_SECONDS`
- `TBOX_OUTPUT_FORMAT`
- `TBOX_REQUEST_DELAY_SECONDS`

## Commands

### Email Operations

Read latest email:

```sh
tbox email latest <email-address>
```

Extract verification code from latest email:

```sh
tbox email extract <email-address>
```

Use custom regex pattern:

```sh
tbox email extract <email-address> --pattern "[A-Z]{3}-\\d{4}"
```

### CAPTCHA OCR

Install OCR dependencies first:

```sh
cd captcha_ocr
uv sync
```

Solve from image file:

```sh
tbox captcha solve --image /path/to/captcha.png
```

Solve from base64:

```sh
tbox captcha solve --base64 iVBORw0KGgo...
```

## Output Format

All commands return:

```json
{
  "is_success": true,
  "error_msg": "",
  "data": {}
}
```

## Safety Notes

- When `mail_source=mailpit`, non-localhost `mailpit.base_url` is rejected.
- For remote inbox usage, switch to `mail_source=imap`.

## Testing

```sh
go test ./...
go build ./...
```
