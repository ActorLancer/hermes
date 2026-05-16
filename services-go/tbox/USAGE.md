# tbox — Usage Manual

## Overview

`tbox` is a CLI tool for test automation that reads QQ mailbox emails via IMAP,
extracts verification codes, and solves CAPTCHA images via OCR.

## Prerequisites

- QQ mailbox must enable IMAP and generate an authorization code.
- Go 1.26+ (for build only)
- Python 3.13+, Tesseract OCR, and `captcha_ocr/.venv` (for `captcha` command)

## Build

```sh
cd services-go/tbox
go build -o tbox .
```

## Configuration

Configure `config/config.yaml`:

```yaml
output_format: json
request_delay_seconds: 10
qq_accounts:
  - email: "demo1@qq.com"
    auth_code: "replace-with-qq-auth-code"
  - email: "demo2@qq.com"
    auth_code: "replace-with-qq-auth-code"
```

### Config keys

| Key | Default | Description |
|-----|---------|-------------|
| `output_format` | `json` | Default output format: `json` or `yaml` |
| `request_delay_seconds` | `10` | Delay before reading/extracting email (buffer for mail delivery latency) |
| `qq_accounts` | `[]` | Multiple QQ accounts with mailbox + auth code |

## Commands

### Email Operations

Read latest email:

```sh
tbox email latest <qq-email-address>
```

Extract verification code from latest email:

```sh
tbox email extract <qq-email-address>
```

Use custom regex pattern:

```sh
tbox email extract <qq-email-address> --pattern "[A-Z]{3}-\\d{4}"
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
tbox captcha solve -i captcha.png
```

Solve from base64:

```sh
tbox captcha solve --base64 iVBORw0KGgo...
tbox captcha solve -b $(base64 -w0 captcha.png)
```

## Global Flags

| Flag | Default | Description |
|------|---------|-------------|
| `--output`, `-o` | `json` | Output format: `json` or `yaml` |
| `--config` | auto | Config file path |

## Output Format

All commands return the same envelope:

```json
{
  "is_success": true,
  "error_msg": "",
  "data": { }
}
```

- Success: `is_success=true`, `error_msg=""`, `data` present
- Failure: `is_success=false`, `error_msg` contains error reason

## Script Integration Example

```sh
# 1) Trigger business flow that sends QQ verification email
curl -X POST https://api.example.com/send-code -d "email=demo1@qq.com"

# 2) Extract code from latest mail (tbox internally waits request_delay_seconds)
CODE=$(tbox email extract demo1@qq.com | jq -r '.data.code')

# 3) Submit code
curl -X POST https://api.example.com/verify -d "code=$CODE"
```

## Testing

```sh
go test ./...
go build ./...
```
