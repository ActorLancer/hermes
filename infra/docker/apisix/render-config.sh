#!/bin/sh
set -eu

TEMPLATE="/usr/local/apisix/conf/config.yaml.tpl"
OUTPUT="/usr/local/apisix/conf/config.yaml"

: "${GATEWAY_APISIX_ADMIN_KEY:=hermes-apisix-admin-key}"

escaped_key="$(printf '%s' "$GATEWAY_APISIX_ADMIN_KEY" | sed 's/[\/&]/\\&/g')"
sed "s/__GATEWAY_APISIX_ADMIN_KEY__/${escaped_key}/g" "$TEMPLATE" > "$OUTPUT"

if grep -q "__GATEWAY_APISIX_ADMIN_KEY__" "$OUTPUT"; then
  echo "failed to render APISIX config: unresolved placeholder" >&2
  exit 1
fi
