trait RedisJsonExt {
    async fn set_json_ex<T: Serialize + Sync>(
        &self,
        key: &str,
        value: &T,
        ttl: Duration,
    ) -> Result<(), infra_redis::InfraRedisError>;
}

impl RedisJsonExt for RedisState {
    async fn set_json_ex<T: Serialize + Sync>(
        &self,
        key: &str,
        value: &T,
        ttl: Duration,
    ) -> Result<(), infra_redis::InfraRedisError> {
        let raw = serde_json::to_string(value).map_err(infra_redis::InfraRedisError::from)?;
        self.set_string_ex(key, &raw, ttl).await
    }
}

fn map_sqlx_error(err: sqlx::Error) -> AppLicenseError {
    if let sqlx::Error::Database(db_err) = &err {
        let msg = db_err.message();
        if msg.contains("uq_licenses_order_item")
            || msg.contains("uq_access_grants_license_type")
            || msg.contains("uq_license_tokens_hash")
            || msg.contains("uq_access_grants_idempotency")
            || msg.contains("download_tokens_token_hash_key")
            || msg.contains("uq_delivery_download_sessions_token_hash")
            || msg.contains("uq_delivery_download_sessions_idempotency_key")
            || msg.contains("api_access_keys_key_hash_key")
            || msg.contains("api_gateway_requests_request_id_key")
            || msg.contains("api_gateway_requests_idempotency_key_key")
            || msg.contains("quota_reservations_request_id_key")
        {
            return AppLicenseError::Conflict(msg.to_string());
        }
    }
    AppLicenseError::Internal
}

fn map_sea_error(err: sea_orm::DbErr) -> AppLicenseError {
    let msg = err.to_string();
    if msg.contains("uq_licenses_order_item")
        || msg.contains("uq_access_grants_license_type")
        || msg.contains("uq_license_tokens_hash")
        || msg.contains("uq_access_grants_idempotency")
        || msg.contains("download_tokens_token_hash_key")
        || msg.contains("uq_delivery_download_sessions_token_hash")
        || msg.contains("uq_delivery_download_sessions_idempotency_key")
        || msg.contains("api_access_keys_key_hash_key")
        || msg.contains("api_gateway_requests_request_id_key")
        || msg.contains("api_gateway_requests_idempotency_key_key")
        || msg.contains("quota_reservations_request_id_key")
    {
        return AppLicenseError::Conflict(msg);
    }
    AppLicenseError::Internal
}

fn generate_license_no() -> String {
    format!(
        "LIC{}{}",
        OffsetDateTime::now_utc().unix_timestamp(),
        Uuid::now_v7().as_simple()
    )
}

fn generate_grant_no() -> String {
    format!(
        "GRT{}{}",
        OffsetDateTime::now_utc().unix_timestamp(),
        Uuid::now_v7().as_simple()
    )
}

fn hash_event(action: &str, parts: &[String]) -> String {
    let mut input = String::from(action);
    for part in parts {
        input.push(':');
        input.push_str(part);
    }
    format!("{:x}", Sha256::digest(input.as_bytes()))
}

fn parse_uuid_opt(value: &str) -> Option<Uuid> {
    Uuid::parse_str(value).ok()
}

fn current_window_string(fmt: &str) -> String {
    let now = OffsetDateTime::now_utc();
    now.format(
        &time::format_description::parse(fmt)
            .unwrap_or_else(|_| time::format_description::parse("%Y%m%d%H%M").expect("fmt")),
    )
    .unwrap_or_else(|_| "0".to_string())
}

fn object_key_filename(key: &str) -> String {
    key.rsplit('/').next().unwrap_or("download.bin").to_string()
}

fn resolve_download_range(
    range_header: Option<&str>,
    allow_range: bool,
    bytes: &[u8],
    total_bytes: i64,
) -> AppLicenseResult<DownloadRangeResolution> {
    if bytes.is_empty() || total_bytes <= 0 {
        return Ok((None, None, Vec::new(), 200, None));
    }

    let full_start = 0_i64;
    let full_end = total_bytes - 1;
    let Some(raw) = range_header.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok((Some(full_start), Some(full_end), bytes.to_vec(), 200, None));
    };

    if !allow_range {
        return Err(AppLicenseError::Unprocessable(
            "range download is not allowed".to_string(),
        ));
    }

    let value = raw
        .strip_prefix("bytes=")
        .ok_or_else(|| AppLicenseError::InvalidInput("invalid range header".to_string()))?;
    if value.contains(',') {
        return Err(AppLicenseError::InvalidInput(
            "multiple ranges are not supported".to_string(),
        ));
    }

    let (start_raw, end_raw) = value
        .split_once('-')
        .ok_or_else(|| AppLicenseError::InvalidInput("invalid range syntax".to_string()))?;
    let start_raw = start_raw.trim();
    let end_raw = end_raw.trim();

    let (start, end) = if start_raw.is_empty() {
        let suffix_len: i64 = end_raw
            .parse()
            .map_err(|_| AppLicenseError::InvalidInput("invalid range end".to_string()))?;
        if suffix_len <= 0 {
            return Err(AppLicenseError::InvalidInput(
                "range suffix must be positive".to_string(),
            ));
        }
        let start = (total_bytes - suffix_len).max(0);
        (start, full_end)
    } else {
        let start: i64 = start_raw
            .parse()
            .map_err(|_| AppLicenseError::InvalidInput("invalid range start".to_string()))?;
        let end = if end_raw.is_empty() {
            full_end
        } else {
            end_raw
                .parse()
                .map_err(|_| AppLicenseError::InvalidInput("invalid range end".to_string()))?
        };
        (start, end)
    };

    if start < 0 || end < 0 || start > end || start >= total_bytes {
        return Err(AppLicenseError::Unprocessable(
            "range is outside of object size".to_string(),
        ));
    }
    let end = end.min(full_end);
    let start_usize = usize::try_from(start).map_err(|_| AppLicenseError::Internal)?;
    let end_usize = usize::try_from(end).map_err(|_| AppLicenseError::Internal)?;
    let body = bytes
        .get(start_usize..=end_usize)
        .ok_or(AppLicenseError::Internal)?
        .to_vec();
    let content_range = format!("bytes {start}-{end}/{total_bytes}");

    Ok((Some(start), Some(end), body, 206, Some(content_range)))
}

fn ip_allowed(request_ip: Option<&str>, cidrs: &[String]) -> bool {
    let Some(raw_ip) = request_ip else {
        return false;
    };
    let Ok(ip) = IpAddr::from_str(raw_ip) else {
        return false;
    };
    cidrs.iter().any(|c| {
        IpNet::from_str(c)
            .map(|net| net.contains(&ip))
            .unwrap_or(false)
    })
}

fn validate_json_schema(schema: &Value, instance: &Value) -> AppLicenseResult<()> {
    if schema == &json!({}) {
        return Ok(());
    }
    let compiled = JSONSchema::compile(schema)
        .map_err(|e| AppLicenseError::InvalidInput(format!("invalid endpoint schema: {e}")))?;
    if let Err(errors) = compiled.validate(instance) {
        let mut reasons: Vec<String> = Vec::new();
        for err in errors.take(3) {
            reasons.push(err.to_string());
        }
        return Err(AppLicenseError::InvalidInput(format!(
            "schema validation failed: {}",
            reasons.join("; ")
        )));
    }
    Ok(())
}

fn render_sql_template(template: &str, params: &Value) -> AppLicenseResult<String> {
    let mut sql = template.to_string();
    let map = params.as_object().ok_or_else(|| {
        AppLicenseError::InvalidInput("query/body must be JSON object".to_string())
    })?;
    for (k, v) in map {
        let literal = sql_literal(v);
        sql = sql.replace(&format!("{{{k}}}"), &literal);
        sql = sql.replace(&format!("{{{{{k}}}}}"), &literal);
    }
    if sql.contains('{') || sql.contains("{{") {
        return Err(AppLicenseError::InvalidInput(
            "missing required query template params".to_string(),
        ));
    }
    Ok(sql)
}

fn sql_literal(v: &Value) -> String {
    match v {
        Value::Null => "NULL".to_string(),
        Value::Bool(b) => {
            if *b {
                "1".to_string()
            } else {
                "0".to_string()
            }
        }
        Value::Number(n) => n.to_string(),
        Value::String(s) => format!("'{}'", s.replace('\'', "''")),
        Value::Array(_) | Value::Object(_) => {
            let raw = serde_json::to_string(v).unwrap_or_else(|_| "{}".to_string());
            format!("'{}'", raw.replace('\'', "''"))
        }
    }
}

fn json_value_to_string(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        _ => serde_json::to_string(v).unwrap_or_default(),
    }
}

fn json_at_path<'a>(root: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter().try_fold(root, |curr, key| curr.get(*key))
}

fn json_i32_opt(root: &Value, path: &[&str]) -> Option<i32> {
    json_at_path(root, path)
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok())
}

fn json_bool_opt(root: &Value, path: &[&str]) -> Option<bool> {
    json_at_path(root, path).and_then(Value::as_bool)
}

fn json_string_opt(root: &Value, path: &[&str]) -> Option<String> {
    json_at_path(root, path)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned)
}

fn json_string_array_opt(root: &Value, path: &[&str]) -> Option<Vec<String>> {
    let arr = json_at_path(root, path)?.as_array()?;
    let out: Vec<String> = arr
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    if out.is_empty() { None } else { Some(out) }
}

fn is_blocked_proxy_header(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "host"
            | "authorization"
            | "proxy-authorization"
            | "x-forwarded-for"
            | "x-real-ip"
            | "x-hermes-internal"
    )
}

fn hash_json_value(v: &Value) -> String {
    let canonical = serde_json::to_vec(v).unwrap_or_default();
    format!("{:x}", Sha256::digest(canonical))
}

fn encrypt_provider_credentials(pepper: &SecretString, plain: &Value) -> AppLicenseResult<Value> {
    let key_bytes = Sha256::digest(pepper.expose_secret().as_bytes());
    let cipher = Aes256Gcm::new_from_slice(&key_bytes).map_err(|_| AppLicenseError::Internal)?;
    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from(nonce_bytes);
    let plain_bytes = serde_json::to_vec(plain).map_err(|_| AppLicenseError::Internal)?;
    let data = cipher
        .encrypt(&nonce, plain_bytes.as_ref())
        .map_err(|_| AppLicenseError::Internal)?;
    Ok(json!({
        "nonce": Base64UrlUnpadded::encode_string(&nonce_bytes),
        "data": Base64UrlUnpadded::encode_string(&data)
    }))
}

fn decrypt_provider_credentials(
    pepper: &SecretString,
    encrypted: &Value,
) -> AppLicenseResult<Value> {
    let nonce_b64 = encrypted
        .get("nonce")
        .and_then(|v| v.as_str())
        .ok_or(AppLicenseError::Internal)?;
    let data_b64 = encrypted
        .get("data")
        .and_then(|v| v.as_str())
        .ok_or(AppLicenseError::Internal)?;
    let key_bytes = Sha256::digest(pepper.expose_secret().as_bytes());
    let cipher = Aes256Gcm::new_from_slice(&key_bytes).map_err(|_| AppLicenseError::Internal)?;
    let nonce_bytes =
        Base64UrlUnpadded::decode_vec(nonce_b64).map_err(|_| AppLicenseError::Internal)?;
    let data_bytes =
        Base64UrlUnpadded::decode_vec(data_b64).map_err(|_| AppLicenseError::Internal)?;
    let nonce_arr: [u8; 12] = nonce_bytes
        .as_slice()
        .try_into()
        .map_err(|_| AppLicenseError::Internal)?;
    let nonce = Nonce::from(nonce_arr);
    let plain = cipher
        .decrypt(&nonce, data_bytes.as_ref())
        .map_err(|_| AppLicenseError::Internal)?;
    serde_json::from_slice(&plain).map_err(|_| AppLicenseError::Internal)
}

async fn fetch_object_bytes(bucket: &str, key: &str) -> AppLicenseResult<(String, Vec<u8>)> {
    let cfg = AppConfig::load().map_err(|_| AppLicenseError::Internal)?;
    let creds = Credentials::new(
        cfg.storage.s3.access_key.clone(),
        cfg.storage.s3.secret_key.expose_secret().to_string(),
        None,
        None,
        "hermes-access",
    );
    let proxy_config = resolve_s3_proxy_config(&cfg);
    let http_client =
        SmithyHttpClientBuilder::new().build_with_connector_fn(move |_settings, _runtime| {
            SmithyConnector::builder()
                .proxy_config(proxy_config.clone())
                .tls_provider(tls::Provider::Rustls(
                    tls::rustls_provider::CryptoMode::AwsLc,
                ))
                .build()
        });
    let mut builder = S3ConfigBuilder::new()
        .region(Region::new(cfg.storage.s3.region.clone()))
        .credentials_provider(creds)
        .force_path_style(cfg.storage.s3.force_path_style)
        .http_client(http_client)
        .behavior_version_latest();
    if cfg.storage.s3.endpoint.starts_with("http") {
        builder = builder.endpoint_url(cfg.storage.s3.endpoint.clone());
    }
    let client = S3Client::from_conf(builder.build());
    let resp = client
        .get_object()
        .bucket(bucket)
        .key(key)
        .send()
        .await
        .map_err(|err| {
            error!(
                bucket,
                key,
                endpoint = %cfg.storage.s3.endpoint,
                error = %err,
                "download get_object failed"
            );
            AppLicenseError::Internal
        })?;
    let content_type = resp
        .content_type
        .unwrap_or_else(|| "application/octet-stream".to_string());
    let bytes = resp
        .body
        .collect()
        .await
        .map_err(|_| AppLicenseError::Internal)?
        .into_bytes()
        .to_vec();
    Ok((content_type, bytes))
}

fn is_localish_host(host: &str) -> bool {
    let trimmed = host.trim().to_ascii_lowercase();
    trimmed == "localhost"
        || trimmed == "127.0.0.1"
        || trimmed == "::1"
        || trimmed.starts_with("127.")
        || trimmed == "dtp-minio"
        || trimmed == "minio"
}

fn endpoint_host(endpoint: &str) -> Option<String> {
    Url::parse(endpoint)
        .ok()
        .and_then(|url| url.host_str().map(|s| s.to_string()))
}

fn resolve_s3_proxy_config(cfg: &AppConfig) -> ProxyConfig {
    let mode = &cfg.storage.s3.network.proxy_mode;
    let endpoint = &cfg.storage.s3.endpoint;
    let no_proxy = cfg.storage.s3.network.no_proxy.join(",");

    match mode {
        S3ProxyMode::Direct => ProxyConfig::disabled(),
        S3ProxyMode::Inherit => ProxyConfig::from_env(),
        S3ProxyMode::Auto => {
            if endpoint_host(endpoint)
                .as_deref()
                .is_some_and(is_localish_host)
            {
                ProxyConfig::disabled()
            } else {
                ProxyConfig::from_env()
            }
        }
        S3ProxyMode::Custom => {
            let raw_proxy = cfg
                .storage
                .s3
                .network
                .proxy_url
                .as_deref()
                .unwrap_or_default()
                .trim();
            let maybe_proxy = if endpoint.starts_with("https://") {
                ProxyConfig::https(raw_proxy)
            } else {
                ProxyConfig::http(raw_proxy)
            };
            match maybe_proxy {
                Ok(proxy) => {
                    if no_proxy.trim().is_empty() {
                        proxy
                    } else {
                        proxy.no_proxy(no_proxy)
                    }
                }
                Err(_) => ProxyConfig::disabled(),
            }
        }
    }
}

fn parse_delivery_mode(raw: &str) -> AppLicenseResult<DeliveryMode> {
    match raw {
        "download" => Ok(DeliveryMode::Download),
        "api" => Ok(DeliveryMode::Api),
        "download_and_api" => Ok(DeliveryMode::DownloadAndApi),
        _ => Err(AppLicenseError::InvalidInput(format!(
            "invalid delivery_mode: {raw}"
        ))),
    }
}

fn parse_license_status(raw: &str) -> AppLicenseResult<LicenseStatus> {
    match raw {
        "pending_issue" => Ok(LicenseStatus::PendingIssue),
        "active" => Ok(LicenseStatus::Active),
        "suspended" => Ok(LicenseStatus::Suspended),
        "revoked" => Ok(LicenseStatus::Revoked),
        "expired" => Ok(LicenseStatus::Expired),
        "cancelled" => Ok(LicenseStatus::Cancelled),
        "exhausted" => Ok(LicenseStatus::Exhausted),
        _ => Err(AppLicenseError::Internal),
    }
}

fn parse_grant_status(raw: &str) -> AppLicenseResult<AccessGrantStatus> {
    match raw {
        "active" => Ok(AccessGrantStatus::Active),
        "suspended" => Ok(AccessGrantStatus::Suspended),
        "revoked" => Ok(AccessGrantStatus::Revoked),
        "expired" => Ok(AccessGrantStatus::Expired),
        "exhausted" => Ok(AccessGrantStatus::Exhausted),
        _ => Err(AppLicenseError::Internal),
    }
}

fn row_to_license_summary(row: &sqlx::postgres::PgRow) -> AppLicenseResult<LicenseSummary> {
    Ok(LicenseSummary {
        id: row.try_get("id").map_err(|_| AppLicenseError::Internal)?,
        license_no: row
            .try_get("license_no")
            .map_err(|_| AppLicenseError::Internal)?,
        order_id: row
            .try_get("order_id")
            .map_err(|_| AppLicenseError::Internal)?,
        order_item_id: row
            .try_get("order_item_id")
            .map_err(|_| AppLicenseError::Internal)?,
        buyer_id: row
            .try_get("buyer_id")
            .map_err(|_| AppLicenseError::Internal)?,
        seller_id: row
            .try_get("seller_id")
            .map_err(|_| AppLicenseError::Internal)?,
        listing_id: row
            .try_get("listing_id")
            .map_err(|_| AppLicenseError::Internal)?,
        sales_plan_id: row
            .try_get("sales_plan_id")
            .map_err(|_| AppLicenseError::Internal)?,
        sales_plan_version_id: row
            .try_get("sales_plan_version_id")
            .map_err(|_| AppLicenseError::Internal)?,
        asset_id: row
            .try_get("asset_id")
            .map_err(|_| AppLicenseError::Internal)?,
        asset_version_id: row
            .try_get("asset_version_id")
            .map_err(|_| AppLicenseError::Internal)?,
        status: row
            .try_get("status")
            .map_err(|_| AppLicenseError::Internal)?,
        license_scope: row
            .try_get("license_scope")
            .map_err(|_| AppLicenseError::Internal)?,
        delivery_mode: row
            .try_get("delivery_mode")
            .map_err(|_| AppLicenseError::Internal)?,
        valid_from: row
            .try_get("valid_from")
            .map_err(|_| AppLicenseError::Internal)?,
        valid_until: row
            .try_get("valid_until")
            .map_err(|_| AppLicenseError::Internal)?,
        max_downloads: row
            .try_get("max_downloads")
            .map_err(|_| AppLicenseError::Internal)?,
        max_api_calls: row
            .try_get("max_api_calls")
            .map_err(|_| AppLicenseError::Internal)?,
        api_rate_limit_per_minute: row
            .try_get("api_rate_limit_per_minute")
            .map_err(|_| AppLicenseError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppLicenseError::Internal)?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| AppLicenseError::Internal)?,
    })
}

fn row_to_grant_summary(row: &sqlx::postgres::PgRow) -> AppLicenseResult<AccessGrantSummary> {
    Ok(AccessGrantSummary {
        id: row.try_get("id").map_err(|_| AppLicenseError::Internal)?,
        grant_no: row
            .try_get("grant_no")
            .map_err(|_| AppLicenseError::Internal)?,
        license_id: row
            .try_get("license_id")
            .map_err(|_| AppLicenseError::Internal)?,
        order_id: row
            .try_get("order_id")
            .map_err(|_| AppLicenseError::Internal)?,
        order_item_id: row
            .try_get("order_item_id")
            .map_err(|_| AppLicenseError::Internal)?,
        buyer_id: row
            .try_get("buyer_id")
            .map_err(|_| AppLicenseError::Internal)?,
        seller_id: row
            .try_get("seller_id")
            .map_err(|_| AppLicenseError::Internal)?,
        asset_id: row
            .try_get("asset_id")
            .map_err(|_| AppLicenseError::Internal)?,
        asset_version_id: row
            .try_get("asset_version_id")
            .map_err(|_| AppLicenseError::Internal)?,
        grant_type: row
            .try_get("grant_type")
            .map_err(|_| AppLicenseError::Internal)?,
        status: row
            .try_get("status")
            .map_err(|_| AppLicenseError::Internal)?,
        valid_from: row
            .try_get("valid_from")
            .map_err(|_| AppLicenseError::Internal)?,
        valid_until: row
            .try_get("valid_until")
            .map_err(|_| AppLicenseError::Internal)?,
        max_downloads: row
            .try_get("max_downloads")
            .map_err(|_| AppLicenseError::Internal)?,
        used_downloads: row
            .try_get("used_downloads")
            .map_err(|_| AppLicenseError::Internal)?,
        max_api_calls: row
            .try_get("max_api_calls")
            .map_err(|_| AppLicenseError::Internal)?,
        used_api_calls: row
            .try_get("used_api_calls")
            .map_err(|_| AppLicenseError::Internal)?,
        api_rate_limit_per_minute: row
            .try_get("api_rate_limit_per_minute")
            .map_err(|_| AppLicenseError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppLicenseError::Internal)?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| AppLicenseError::Internal)?,
    })
}

fn row_to_token_summary(row: &sqlx::postgres::PgRow) -> AppLicenseResult<LicenseTokenSummary> {
    Ok(LicenseTokenSummary {
        id: row.try_get("id").map_err(|_| AppLicenseError::Internal)?,
        license_id: row
            .try_get("license_id")
            .map_err(|_| AppLicenseError::Internal)?,
        access_grant_id: row
            .try_get("access_grant_id")
            .map_err(|_| AppLicenseError::Internal)?,
        buyer_id: row
            .try_get("buyer_id")
            .map_err(|_| AppLicenseError::Internal)?,
        token_type: row
            .try_get("token_type")
            .map_err(|_| AppLicenseError::Internal)?,
        status: row
            .try_get("status")
            .map_err(|_| AppLicenseError::Internal)?,
        token_prefix: row
            .try_get("token_prefix")
            .map_err(|_| AppLicenseError::Internal)?,
        token_hint: row
            .try_get("token_hint")
            .map_err(|_| AppLicenseError::Internal)?,
        scopes: row
            .try_get("scopes")
            .map_err(|_| AppLicenseError::Internal)?,
        expires_at: row
            .try_get("expires_at")
            .map_err(|_| AppLicenseError::Internal)?,
        last_used_at: row
            .try_get("last_used_at")
            .map_err(|_| AppLicenseError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppLicenseError::Internal)?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| AppLicenseError::Internal)?,
    })
}

fn row_to_license_event_summary(
    row: &sqlx::postgres::PgRow,
) -> AppLicenseResult<LicenseEventSummary> {
    Ok(LicenseEventSummary {
        id: row.try_get("id").map_err(|_| AppLicenseError::Internal)?,
        license_id: row
            .try_get("license_id")
            .map_err(|_| AppLicenseError::Internal)?,
        access_grant_id: row
            .try_get("access_grant_id")
            .map_err(|_| AppLicenseError::Internal)?,
        license_token_id: row
            .try_get("license_token_id")
            .map_err(|_| AppLicenseError::Internal)?,
        order_id: row
            .try_get("order_id")
            .map_err(|_| AppLicenseError::Internal)?,
        order_item_id: row
            .try_get("order_item_id")
            .map_err(|_| AppLicenseError::Internal)?,
        actor_id: row
            .try_get("actor_id")
            .map_err(|_| AppLicenseError::Internal)?,
        actor_role: row
            .try_get("actor_role")
            .map_err(|_| AppLicenseError::Internal)?,
        event_type: row
            .try_get("event_type")
            .map_err(|_| AppLicenseError::Internal)?,
        from_status: row
            .try_get("from_status")
            .map_err(|_| AppLicenseError::Internal)?,
        to_status: row
            .try_get("to_status")
            .map_err(|_| AppLicenseError::Internal)?,
        comment: row
            .try_get("comment")
            .map_err(|_| AppLicenseError::Internal)?,
        metadata: row
            .try_get("metadata")
            .map_err(|_| AppLicenseError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppLicenseError::Internal)?,
    })
}

fn make_token_prefix(prefix: &str, token: &str) -> String {
    let suffix = token
        .chars()
        .skip(prefix.len() + 1)
        .take(4)
        .collect::<String>();
    format!("{prefix}_{suffix}")
}

fn make_token_hint(token: &str) -> Option<String> {
    let tail = token.chars().rev().take(4).collect::<String>();
    let tail = tail.chars().rev().collect::<String>();
    if tail.is_empty() {
        None
    } else {
        Some(format!("****{tail}"))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        ip_allowed, is_blocked_proxy_header, render_sql_template, resolve_download_range,
        validate_json_schema,
    };

    #[test]
    fn ip_cidr_match_works() {
        let cidrs = vec!["10.0.0.0/24".to_string(), "192.168.1.0/24".to_string()];
        assert!(ip_allowed(Some("10.0.0.7"), &cidrs));
        assert!(ip_allowed(Some("192.168.1.99"), &cidrs));
        assert!(!ip_allowed(Some("172.16.0.1"), &cidrs));
        assert!(!ip_allowed(None, &cidrs));
        assert!(!ip_allowed(Some("bad-ip"), &cidrs));
    }

    #[test]
    fn json_schema_validation_works() {
        let schema = json!({
          "type":"object",
          "required":["id","name"],
          "properties":{
            "id":{"type":"integer"},
            "name":{"type":"string"}
          }
        });
        assert!(validate_json_schema(&schema, &json!({"id":1,"name":"ok"})).is_ok());
        assert!(validate_json_schema(&schema, &json!({"id":"1","name":"ok"})).is_err());
        assert!(validate_json_schema(&schema, &json!({"id":1})).is_err());
    }

    #[test]
    fn sql_template_render_and_escape_works() {
        let sql = render_sql_template(
            "SELECT * FROM t WHERE user_id = {user_id} AND name = {name}",
            &json!({
              "user_id": 42,
              "name": "o'hara"
            }),
        )
        .expect("template should render");
        assert!(sql.contains("user_id = 42"));
        assert!(sql.contains("name = 'o''hara'"));
    }

    #[test]
    fn sql_template_missing_param_rejected() {
        let out = render_sql_template("SELECT {a}, {b}", &json!({"a":1}));
        assert!(out.is_err());
    }

    #[test]
    fn download_range_parse_works() {
        let data = b"0123456789";
        let (start, end, bytes, status, content_range) =
            resolve_download_range(Some("bytes=2-5"), true, data, 10).expect("range parse");
        assert_eq!(start, Some(2));
        assert_eq!(end, Some(5));
        assert_eq!(bytes, b"2345");
        assert_eq!(status, 206);
        assert_eq!(content_range.as_deref(), Some("bytes 2-5/10"));
    }

    #[test]
    fn proxy_blocked_header_match_works() {
        assert!(is_blocked_proxy_header("Authorization"));
        assert!(is_blocked_proxy_header("x-forwarded-for"));
        assert!(!is_blocked_proxy_header("x-request-id"));
    }
}
