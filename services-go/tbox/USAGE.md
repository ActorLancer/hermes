# tbox — Usage Manual

## Overview

`tbox` is a CLI tool for test automation that manages MailSlurp inboxes, extracts email verification codes, and solves CAPTCHA images via OCR. It is designed for use in integration test scripts to automate registration and login flows that require email or image-based verification.

## Prerequisites

- A MailSlurp API key (free tier available at https://www.mailslurp.com)
- Go 1.26+ (build only; the binary is self-contained)
- Python 3.13+, Tesseract OCR, and the `captcha_ocr/.venv` virtual environment (for CAPTCHA solving only)

## Setup

1. Place your MailSlurp API key in `config/.env`:

```
MAILSLURP_API_KEY=sk_your_key_here
```

Alternatively, export it as an environment variable:

```sh
export MAILSLURP_API_KEY=sk_your_key_here
```

The environment variable takes precedence over the `.env` file.

2. Build:

```sh
cd services-go/tbox
go build -o tbox .
```

## Configuration

Optional settings in `config/config.yaml`:

| Key | Default | Description |
|-----|---------|-------------|
| `output_format` | `json` | Default output format (`json` or `yaml`) |
| `inbox_prefix` | `tbox` | Prefix for inbox names |

## Commands

### Inbox Management

**Create inboxes**

```sh
tbox inbox create                    # Create one inbox
tbox inbox create --count 3          # Create three inboxes
tbox inbox create -n 5               # Short form
```

Output (single inbox):

```json
{
  "is_success": true,
  "error_msg": "",
  "data": {
    "id": "abc123...",
    "email_address": "abc123@slurpinbox.com",
    "created_at": "2026-05-16T08:00:00Z"
  }
}
```

**List all inboxes**

```sh
tbox inbox list
```

**Clean inbox (delete all emails, keep inbox)**

```sh
tbox inbox clean <inbox-id>
```

**Delete inbox permanently**

```sh
tbox inbox delete <inbox-id>
```

### Email Operations

**Get latest email**

```sh
tbox email latest <inbox-id>
```

Returns subject, body, sender, recipient, and timestamp.

**Extract verification code**

```sh
tbox email extract <inbox-id>
```

Uses MailSlurp's built-in code extraction by default. Falls back to regex scanning if the built-in extractor finds nothing.

With a custom regex pattern:

```sh
tbox email extract <inbox-id> --pattern "[A-Z]{3}-\d{4}"
```

### CAPTCHA OCR

Requires the Python virtual environment at `captcha_ocr/.venv/` with dependencies installed:

```sh
cd captcha_ocr
uv sync
```

The OCR pipeline: grayscale -> 4x resize -> binary threshold -> median blur -> Tesseract (digit whitelist).

**Solve from image file**

```sh
tbox captcha solve --image /path/to/captcha.png
tbox captcha solve -i captcha.png
```

Output:

```json
{
  "is_success": true,
  "error_msg": "",
  "data": {
    "code": "2847"
  }
}
```

**Solve from base64 string**

```sh
tbox captcha solve --base64 iVBORw0KGgo...
tbox captcha solve -b $(base64 -w0 captcha.png)
```

**Error cases**

```sh
tbox captcha solve                           # missing args -> error
tbox captcha solve --image /nonexistent.png  # file not found -> error
tbox captcha solve --base64 "invalid!!!"     # bad base64 -> error
```

### Global Flags

| Flag | Default | Description |
|------|---------|-------------|
| `--output`, `-o` | `json` | Output format: `json` or `yaml` |
| `--config` | auto | Path to config file (overrides auto-detection) |

Examples:

```sh
tbox inbox list --output yaml
tbox email latest <inbox-id> -o json
tbox inbox create -n 2 -o yaml
```

## Output Format

Every command returns a uniform envelope:

```json
{
  "is_success": true,
  "error_msg": "",
  "data": { ... }
}
```

- On success: `is_success` is `true`, `error_msg` is empty, and `data` contains the result.
- On failure: `is_success` is `false`, `error_msg` contains the error description, and `data` is absent.

## Error Handling

Exit code is non-zero on failure. The `error_msg` field contains a human-readable description.

```
$ tbox email latest non-existent-id
{
  "is_success": false,
  "error_msg": "get latest email: 400 Bad Request"
}
```

## Integration with Shell Scripts

### Email verification flow

```sh
# Create an inbox and extract its ID
INBOX_ID=$(tbox inbox create | jq -r '.data.id')

# Trigger your application flow (e.g., send verification email)
curl -X POST https://api.example.com/send-code -d "email=$(tbox inbox list | jq -r '.[] | select(.id=="'$INBOX_ID'") | .email_address')"

# Wait for email and extract the verification code
sleep 3
CODE=$(tbox email extract "$INBOX_ID" | jq -r '.data.code')

# Use the code in your login flow
curl -X POST https://api.example.com/verify -d "code=$CODE"

# Clean up
tbox inbox delete "$INBOX_ID"
```

### CAPTCHA + email combined flow

```sh
# Solve CAPTCHA image
CAPTCHA=$(tbox captcha solve --image captcha.png | jq -r '.data.code')

# Register account (passing CAPTCHA + receiving email code)
curl -X POST https://api.example.com/register \
  -d "captcha=$CAPTCHA" \
  -d "email=$(tbox inbox list | jq -r '.[0].email_address')"

# Extract verification code from email
sleep 5
CODE=$(tbox email extract "$INBOX_ID" | jq -r '.data.code')

# Complete registration
curl -X POST https://api.example.com/verify -d "code=$CODE"
```

## Testing

```sh
go test -v .                    # Run main package tests (integration + captcha)
go test -v ./internal/...       # Run unit tests (extractor, result)
```

Integration tests that call the MailSlurp API require a valid API key. Tests that depend on inbox creation are automatically skipped when the monthly free-tier quota is exhausted.

CAPTCHA tests use the test image at `captcha_ocr/a.png` and do not require network access.
