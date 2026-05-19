# tbox — Usage Manual

## Overview

`tbox` is a CLI tool for test automation that reads mailbox emails via IMAP,
extracts verification codes, and solves CAPTCHA images via OCR.

## Prerequisites

- Provider mailbox IMAP must be enabled and have an app authorization code/token
- Supported IMAP providers in this version: QQ, Outlook, 163, Zoho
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

mail_accounts:
  - provider: "qq"
    email: "demo1@qq.com"
    auth_code: "replace-with-qq-auth-code"

  - provider: "outlook"
    email: "demo2@outlook.com"
    auth_code: "replace-with-outlook-auth-code"
    auto_infer_provider: true

  - provider: "163"
    email: "demo3@163.com"
    auth_code: "replace-with-163-auth-code"

  - provider: "zoho"
    email: "demo4@zoho.eu"
    auth_code: "replace-with-zoho-auth-code"
    region: "eu"
    # Optional override if your provider requires a custom host
    # imap_host_override: "imap.zoho.eu"
```

### Config keys

| Key | Default | Description |
|-----|---------|-------------|
| `output_format` | `json` | Default output format: `json` or `yaml` |
| `request_delay_seconds` | `10` | Delay before reading/extracting email (buffer for mail delivery latency) |
| `mail_accounts` | `[]` | Multiple accounts with provider/email/auth code |
| `mail_accounts[].provider` | required | `qq` / `outlook` / `163` / `zoho` |
| `mail_accounts[].email` | required | Inbox email address |
| `mail_accounts[].auth_code` | required | Provider app password / auth code |
| `mail_accounts[].auto_infer_provider` | `false` | If true, infer provider from email domain and verify consistency |
| `mail_accounts[].region` | empty | Optional Zoho region: `us` / `eu` / `in` / `au` / `jp` / `cn` |
| `mail_accounts[].imap_host_override` | empty | Optional custom IMAP host override |

### Provider notes

- QQ: IMAP host defaults to `imap.qq.com:993`.
- Outlook: IMAP host defaults to `outlook.office365.com:993`. Some tenants/accounts may require OAuth2/Modern Auth; if plain auth fails, that account should be migrated to OAuth2 in a later version.
- 163: IMAP host defaults to `imap.163.com:993` (personal mailbox only).
- Zoho: region can switch host (`imap.zoho.com`, `imap.zoho.eu`, `imap.zoho.in`, `imap.zoho.com.au`, `imap.zoho.jp`, `imap.zoho.com.cn`).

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
# 1) Trigger business flow that sends verification email
curl -X POST https://api.example.com/send-code -d "email=demo1@qq.com"

# 2) Extract code from latest mail (tbox internally waits request_delay_seconds)
CODE=$(tbox email extract demo1@qq.com | jq -r '.data.code')

# 3) Submit code
curl -X POST https://api.example.com/verify -d "code=$CODE"
```

## Manual E2E Validation Checklist

1. Prepare one account per provider in `config/config.yaml`.
2. Send a fresh test email to each account.
3. Run `tbox email latest <email>` and verify `subject/body/from/to`.
4. Run `tbox email extract <email>` and verify extracted code.
5. Record pass/fail, timestamp, provider, and error logs.

## Testing

```sh
go test ./...
go build ./...
```
