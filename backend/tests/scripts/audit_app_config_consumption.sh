#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"

# 审计目标：AppConfig 参数是否在运行时代码中被消费。
# 说明：这里排除 infra-config 自身（配置加载/默认值/校验定义），只统计业务与基础设施消费点。

CONFIG_KEYS=(
  # app
  "app.app_name" "app.app_version" "app.app_env" "app.tz"
  # http
  "http.host" "http.port" "http.api_base_url" "http.frontend_base_url"
  # database
  "database.url" "database.max_connections" "database.min_connections" "database.connect_timeout_secs" "database.acquire_timeout_secs" "database.idle_timeout_secs" "database.max_lifetime_secs" "database.sql_logging" "database.auto_migrate" "database.enable_sqlx_pool" "database.sqlx_max_connections"
  # redis
  "redis.enabled" "redis.url" "redis.max_connections" "redis.connect_timeout_secs" "redis.command_timeout_secs" "redis.pool_timeout_secs" "redis.key_prefix"
  # auth
  "auth.issuer" "auth.audience" "auth.access_token_ttl_seconds" "auth.refresh_token_ttl_seconds" "auth.login_challenge_ttl_seconds" "auth.email_code_ttl_seconds" "auth.email_code_length" "auth.email_code_max_attempts" "auth.password_min_length" "auth.password_max_length" "auth.password_argon2_memory_cost_kib" "auth.password_argon2_time_cost" "auth.password_argon2_parallelism" "auth.refresh_token_bytes" "auth.hmac_secret" "auth.jwt_secret" "auth.access_token_blacklist_enabled" "auth.bootstrap_admin_username" "auth.bootstrap_admin_email" "auth.bootstrap_admin_display_name" "auth.bootstrap_admin_password" "auth.rate_limit.login_fail_max_attempts" "auth.rate_limit.login_fail_window_seconds" "auth.rate_limit.email_code_send_interval_seconds" "auth.rate_limit.email_code_daily_limit" "auth.rate_limit.captcha_max_attempts"
  # mail
  "mail.channel" "mail.template_dir" "mail.timeout_seconds"
  "mail.mailpit.smtp_host" "mail.mailpit.smtp_port" "mail.mailpit.smtp_security" "mail.mailpit.smtp_username" "mail.mailpit.smtp_password" "mail.mailpit.from_email" "mail.mailpit.from_name" "mail.mailpit.http_base_url"
  "mail.external_smtp.provider" "mail.external_smtp.host" "mail.external_smtp.port" "mail.external_smtp.security" "mail.external_smtp.username" "mail.external_smtp.password" "mail.external_smtp.from_email" "mail.external_smtp.from_name"
  # captcha
  "captcha.enabled" "captcha.length" "captcha.width" "captcha.height" "captcha.ttl_seconds" "captcha.max_attempts" "captcha.complexity" "captcha.image_format"
  # logging (logical fields)
  "logging.app_name" "logging.app_version" "logging.environment" "logging.rust_log" "logging.log_level" "logging.log_format" "logging.log_output" "logging.file.dir" "logging.file.prefix" "logging.file.rotation" "logging.file.non_blocking" "logging.timezone"
  # reserved sections in current phase
  "nats.url" "nats.host_port" "nats.monitor_host_port"
  "storage.minio_root_user" "storage.minio_root_password" "storage.minio_api_host_port" "storage.minio_console_host_port" "storage.s3.endpoint" "storage.s3.region" "storage.s3.access_key" "storage.s3.secret_key" "storage.s3.force_path_style" "storage.s3.bucket_data_assets" "storage.s3.bucket_samples" "storage.s3.bucket_quality_reports" "storage.s3.bucket_exports"
  "chain.anvil_chain_id" "chain.anvil_host_port" "chain.evm_rpc_url" "chain.evm_chain_id"
  "security.jwt_access_token_ttl_seconds" "security.jwt_refresh_token_ttl_seconds" "security.jwt_secret" "security.password_pepper"
)

is_reserved_section() {
  case "$1" in
    nats|storage|chain|security) return 0 ;;
    *) return 1 ;;
  esac
}

used=0
unused=0
indirect=0
derived=0

echo "== AppConfig Consumption Audit (runtime usage outside infra-config) =="
for key in "${CONFIG_KEYS[@]}"; do
  section="${key%%.*}"
  escaped="${key//./\\.}"
  # 排除 infra-config 自身定义与测试，聚焦运行态消费。
  count="$( (rg -n --glob '!crates/infra-config/**' --glob '!**/target/**' "\\b${escaped}\\b" crates || true) | wc -l | tr -d ' ' )"
  section_pass_count="$( (rg -n --glob '!crates/infra-config/**' --glob '!**/target/**' "(\\.${section}\\.clone\\(|&[a-zA-Z0-9_]*\\.${section}\\b)" crates || true) | wc -l | tr -d ' ' )"
  if [[ "$count" -gt 0 ]]; then
    printf '[USED]   %-55s refs=%s\n' "$key" "$count"
    used=$((used + 1))
  else
    if [[ "$section" == "app" ]]; then
      printf '[DERIVED] %-55s refs=0 (mapped into logging/app meta inside infra-config)\n' "$key"
      derived=$((derived + 1))
      continue
    fi
    if [[ "$section_pass_count" -gt 0 ]]; then
      printf '[INDIRECT] %-55s refs=0 (section `%s` passed downstream)\n' "$key" "$section"
      indirect=$((indirect + 1))
      continue
    fi
    if is_reserved_section "$section"; then
      printf '[RESVD]  %-55s refs=0\n' "$key"
    else
      printf '[UNUSED] %-55s refs=0\n' "$key"
      unused=$((unused + 1))
    fi
  fi
done

echo
echo "Summary: used=${used}, indirect=${indirect}, derived=${derived}, unused(non-reserved)=${unused}"
if [[ "$unused" -gt 0 ]]; then
  echo "Result: WARNING - some non-reserved config keys are defined but not consumed."
else
  echo "Result: OK"
fi
