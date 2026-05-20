impl LicenseService {
    pub async fn list_download_entitlements_for_grant(
        &self,
        buyer_id: Uuid,
        grant_id: Uuid,
    ) -> AppLicenseResult<Vec<DownloadEntitlementSummary>> {
        let rows = sqlx::query(
            r#"SELECT e.id, e.grant_id, e.status,
                      COALESCE(q.limit_value, e.max_downloads) AS max_downloads,
                      COALESCE(q.used_value, e.used_downloads) AS used_downloads,
                      e.presign_ttl_seconds, e.token_ttl_seconds, e.allow_range, e.force_broker_streaming
               FROM download_entitlements e
               JOIN access_grants g ON g.id = e.grant_id
               LEFT JOIN access_grant_quotas q
                 ON q.grant_id = e.grant_id
                AND q.quota_key = 'download_count'
               WHERE e.grant_id = $1 AND g.buyer_id = $2
               ORDER BY e.created_at ASC"#,
        )
        .bind(grant_id)
        .bind(buyer_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(DownloadEntitlementSummary {
                id: row.try_get("id").map_err(|_| AppLicenseError::Internal)?,
                grant_id: row
                    .try_get("grant_id")
                    .map_err(|_| AppLicenseError::Internal)?,
                status: row
                    .try_get("status")
                    .map_err(|_| AppLicenseError::Internal)?,
                max_downloads: row
                    .try_get("max_downloads")
                    .map_err(|_| AppLicenseError::Internal)?,
                used_downloads: row
                    .try_get("used_downloads")
                    .map_err(|_| AppLicenseError::Internal)?,
                presign_ttl_seconds: row
                    .try_get("presign_ttl_seconds")
                    .map_err(|_| AppLicenseError::Internal)?,
                token_ttl_seconds: row
                    .try_get("token_ttl_seconds")
                    .map_err(|_| AppLicenseError::Internal)?,
                allow_range: row
                    .try_get("allow_range")
                    .map_err(|_| AppLicenseError::Internal)?,
                force_broker_streaming: row
                    .try_get("force_broker_streaming")
                    .map_err(|_| AppLicenseError::Internal)?,
            });
        }
        Ok(out)
    }

    pub async fn list_download_access_logs_for_buyer(
        &self,
        buyer_id: Uuid,
        page: i64,
        page_size: i64,
    ) -> AppLicenseResult<Vec<DownloadAccessLogSummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;
        let rows = sqlx::query(
            r#"SELECT
                  id, session_id, grant_id, entitlement_id, asset_id, asset_version_id,
                  request_id, status, http_status, bytes_sent, deny_reason, failure_code, failure_message,
                  created_at, completed_at
               FROM delivery_download_access_logs
               WHERE buyer_id = $1
               ORDER BY created_at DESC
               LIMIT $2 OFFSET $3"#,
        )
        .bind(buyer_id)
        .bind(page_size)
        .bind(offset)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(DownloadAccessLogSummary {
                id: row.try_get("id").map_err(|_| AppLicenseError::Internal)?,
                session_id: row
                    .try_get("session_id")
                    .map_err(|_| AppLicenseError::Internal)?,
                grant_id: row
                    .try_get("grant_id")
                    .map_err(|_| AppLicenseError::Internal)?,
                entitlement_id: row
                    .try_get("entitlement_id")
                    .map_err(|_| AppLicenseError::Internal)?,
                asset_id: row
                    .try_get("asset_id")
                    .map_err(|_| AppLicenseError::Internal)?,
                asset_version_id: row
                    .try_get("asset_version_id")
                    .map_err(|_| AppLicenseError::Internal)?,
                request_id: row
                    .try_get("request_id")
                    .map_err(|_| AppLicenseError::Internal)?,
                status: row
                    .try_get("status")
                    .map_err(|_| AppLicenseError::Internal)?,
                http_status: row
                    .try_get("http_status")
                    .map_err(|_| AppLicenseError::Internal)?,
                bytes_sent: row
                    .try_get("bytes_sent")
                    .map_err(|_| AppLicenseError::Internal)?,
                deny_reason: row
                    .try_get("deny_reason")
                    .map_err(|_| AppLicenseError::Internal)?,
                failure_code: row
                    .try_get("failure_code")
                    .map_err(|_| AppLicenseError::Internal)?,
                failure_message: row
                    .try_get("failure_message")
                    .map_err(|_| AppLicenseError::Internal)?,
                created_at: row
                    .try_get("created_at")
                    .map_err(|_| AppLicenseError::Internal)?,
                completed_at: row
                    .try_get("completed_at")
                    .map_err(|_| AppLicenseError::Internal)?,
            });
        }
        Ok(out)
    }

    pub async fn issue_download_token(
        &self,
        buyer_id: Uuid,
        grant_id: Uuid,
        entitlement_id: Uuid,
        request_ip: Option<String>,
        user_agent: Option<String>,
        idempotency_key: Option<String>,
    ) -> AppLicenseResult<DownloadTokenIssueResponse> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppLicenseError::Internal)?;

        let row = sqlx::query(
            r#"SELECT
                  g.id AS grant_id,
                  g.buyer_id,
                  g.seller_id,
                  g.asset_id,
                  g.asset_version_id,
                  g.status::text AS grant_status,
                  g.valid_from AS grant_valid_from,
                  g.valid_until AS grant_valid_until,
                  l.id AS license_id,
                  l.status::text AS license_status,
                  l.valid_from AS license_valid_from,
                  l.valid_until AS license_valid_until,
                  e.id AS entitlement_id,
                  e.asset_file_id,
                  e.storage_bucket,
                  e.storage_object_key,
                  e.object_hash,
                  e.object_size_bytes,
                  e.status AS entitlement_status,
                  e.token_ttl_seconds,
                  e.allowed_ip_cidrs,
                  e.allow_range,
                  e.force_broker_streaming
               FROM access_grants g
               JOIN licenses l ON l.id = g.license_id
               JOIN download_entitlements e ON e.grant_id = g.id
               WHERE g.id = $1 AND e.id = $2
               FOR UPDATE"#,
        )
        .bind(grant_id)
        .bind(entitlement_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?
        .ok_or(AppLicenseError::NotFound)?;

        let grant_owner: Uuid = row
            .try_get("buyer_id")
            .map_err(|_| AppLicenseError::Internal)?;
        if grant_owner != buyer_id {
            return Err(AppLicenseError::Forbidden);
        }
        let grant_status: String = row
            .try_get("grant_status")
            .map_err(|_| AppLicenseError::Internal)?;
        let license_status: String = row
            .try_get("license_status")
            .map_err(|_| AppLicenseError::Internal)?;
        let entitlement_status: String = row
            .try_get("entitlement_status")
            .map_err(|_| AppLicenseError::Internal)?;
        if grant_status != "active" || license_status != "active" || entitlement_status != "active"
        {
            return Err(AppLicenseError::Unprocessable(
                "grant/license/entitlement not active".to_string(),
            ));
        }

        let now = OffsetDateTime::now_utc();
        let grant_valid_from: OffsetDateTime = row
            .try_get("grant_valid_from")
            .map_err(|_| AppLicenseError::Internal)?;
        let grant_valid_until: Option<OffsetDateTime> = row
            .try_get("grant_valid_until")
            .map_err(|_| AppLicenseError::Internal)?;
        let license_valid_from: OffsetDateTime = row
            .try_get("license_valid_from")
            .map_err(|_| AppLicenseError::Internal)?;
        let license_valid_until: Option<OffsetDateTime> = row
            .try_get("license_valid_until")
            .map_err(|_| AppLicenseError::Internal)?;
        if now < grant_valid_from || now < license_valid_from {
            return Err(AppLicenseError::Unprocessable(
                "grant not started".to_string(),
            ));
        }
        if grant_valid_until.is_some_and(|v| now >= v)
            || license_valid_until.is_some_and(|v| now >= v)
        {
            return Err(AppLicenseError::Unprocessable("grant expired".to_string()));
        }

        let allowed_ip_cidrs: Option<Vec<String>> = row
            .try_get("allowed_ip_cidrs")
            .map_err(|_| AppLicenseError::Internal)?;
        if let Some(c) = &allowed_ip_cidrs
            && !c.is_empty()
            && !ip_allowed(request_ip.as_deref(), c)
        {
            return Err(AppLicenseError::Forbidden);
        }

        let idempotency_key = idempotency_key
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if let Some(ref key) = idempotency_key {
            let existing = sqlx::query(
                r#"SELECT id
                   FROM delivery_download_sessions
                   WHERE buyer_id=$1
                     AND grant_id=$2
                     AND entitlement_id=$3
                     AND idempotency_key=$4
                   LIMIT 1
                   FOR UPDATE"#,
            )
            .bind(buyer_id)
            .bind(grant_id)
            .bind(entitlement_id)
            .bind(key)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            if existing.is_some() {
                return Err(AppLicenseError::Conflict(
                    "idempotency key already used for download token issuance".to_string(),
                ));
            }
        }

        let token_ttl_seconds: i32 = row
            .try_get("token_ttl_seconds")
            .map_err(|_| AppLicenseError::Internal)?;
        let raw = self.generate_download_token();
        let token_hash = self.hash_token(&raw).map_err(|e| {
            error!(error = ?e, "hash download token failed");
            e
        })?;
        let expires_at = now + time::Duration::seconds(i64::from(token_ttl_seconds.max(5)));
        let token_id = Uuid::now_v7();
        let token_prefix = raw.chars().take(18).collect::<String>();
        let seller_id: Uuid = row
            .try_get("seller_id")
            .map_err(|_| AppLicenseError::Internal)?;
        let asset_id: Uuid = row
            .try_get("asset_id")
            .map_err(|_| AppLicenseError::Internal)?;
        let asset_version_id: Uuid = row
            .try_get("asset_version_id")
            .map_err(|_| AppLicenseError::Internal)?;
        let asset_file_id: Option<Uuid> = row
            .try_get("asset_file_id")
            .map_err(|_| AppLicenseError::Internal)?;
        let storage_bucket: String = row
            .try_get("storage_bucket")
            .map_err(|_| AppLicenseError::Internal)?;
        let storage_object_key: String = row
            .try_get("storage_object_key")
            .map_err(|_| AppLicenseError::Internal)?;
        let object_hash: Option<String> = row
            .try_get("object_hash")
            .map_err(|_| AppLicenseError::Internal)?;
        let object_size_bytes: Option<i64> = row
            .try_get("object_size_bytes")
            .map_err(|_| AppLicenseError::Internal)?;
        let allow_range: bool = row
            .try_get("allow_range")
            .map_err(|_| AppLicenseError::Internal)?;
        let force_broker_streaming: bool = row
            .try_get("force_broker_streaming")
            .map_err(|_| AppLicenseError::Internal)?;
        let bind_ip = allowed_ip_cidrs.as_ref().is_some_and(|v| !v.is_empty());

        sqlx::query(
            r#"INSERT INTO delivery_download_sessions (
                  id, entitlement_id, grant_id, buyer_id, seller_id, asset_id, asset_version_id, asset_file_id,
                  storage_bucket, storage_object_key, object_hash, object_size_bytes,
                  token_prefix, token_hash, status, request_ip, user_agent, bind_ip,
                  allow_range, force_broker_streaming, expires_at, idempotency_key, created_at, updated_at
               ) VALUES (
                  $1,$2,$3,$4,$5,$6,$7,$8,
                  $9,$10,$11,$12,
                  $13,$14,'issued',$15::inet,$16,$17,
                  $18,$19,$20,$21,NOW(),NOW()
               )"#,
        )
        .bind(token_id)
        .bind(entitlement_id)
        .bind(grant_id)
        .bind(buyer_id)
        .bind(seller_id)
        .bind(asset_id)
        .bind(asset_version_id)
        .bind(asset_file_id)
        .bind(&storage_bucket)
        .bind(&storage_object_key)
        .bind(object_hash.as_deref())
        .bind(object_size_bytes)
        .bind(&token_prefix)
        .bind(&token_hash)
        .bind(request_ip.as_deref())
        .bind(user_agent.as_deref())
        .bind(bind_ip)
        .bind(allow_range)
        .bind(force_broker_streaming)
        .bind(expires_at)
        .bind(
            idempotency_key
                .clone()
                .unwrap_or_else(|| format!("download-token:{token_id}")),
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            error!(error = ?e, "insert download token failed");
            map_sqlx_error(e)
        })?;

        self.insert_audit_log_in_tx(
            &mut tx,
            Some(buyer_id),
            Some("buyer"),
            "download.token.issued",
            "download_token",
            Some(token_id),
            None,
            None,
            json!({
                "grant_id": grant_id,
                "entitlement_id": entitlement_id
            }),
            hash_event("download.token.issued", &[token_id.to_string()]),
        )
        .await?;
        self.insert_outbox_in_tx(
            &mut tx,
            "download.token.issued.v1",
            "download_token",
            Some(token_id),
            Some(buyer_id),
            None,
            None,
            json!({
                "download_token_id": token_id,
                "grant_id": grant_id,
                "entitlement_id": entitlement_id,
                "buyer_id": buyer_id,
                "expires_at": expires_at
            }),
        )
        .await?;
        tx.commit().await.map_err(|_| AppLicenseError::Internal)?;

        if let Some(redis) = &self.redis {
            let cache_key = format!("hermes:{}:delivery:download_token:{token_hash}", self.env);
            let cache_payload = json!({
                "session_id": token_id,
                "grant_id": grant_id,
                "entitlement_id": entitlement_id,
                "buyer_id": buyer_id,
                "asset_id": asset_id,
                "expires_at": expires_at,
                "bind_ip": bind_ip,
                "request_ip": request_ip,
                "status": "issued"
            });
            let _ = redis
                .set_json_ex(
                    &cache_key,
                    &cache_payload,
                    Duration::from_secs(u64::try_from(token_ttl_seconds.max(5)).unwrap_or(600)),
                )
                .await;
        }

        Ok(DownloadTokenIssueResponse {
            download_token: raw.clone(),
            expires_at,
            download_url: format!("/api/v1/delivery/downloads/{raw}"),
        })
    }

    pub async fn consume_download_token(
        &self,
        raw_token: &str,
        request_id: String,
        request_ip: Option<String>,
        user_agent: Option<String>,
        range_header: Option<String>,
    ) -> AppLicenseResult<DownloadDeliveryResult> {
        let token_hash = self.hash_token(raw_token).map_err(|e| {
            error!(error = ?e, "hash download token for consume failed");
            e
        })?;
        if let Some(redis) = &self.redis {
            let replay_key = format!(
                "hermes:{}:delivery:download_token_used:{token_hash}",
                self.env
            );
            match redis
                .set_nx_ex(&replay_key, &request_id, Duration::from_secs(24 * 60 * 60))
                .await
            {
                Ok(first_use) => {
                    if !first_use {
                        return Err(AppLicenseError::Conflict(
                            "download token replay detected".to_string(),
                        ));
                    }
                }
                Err(err) => {
                    warn!(error = ?err, "download replay guard redis unavailable; fallback to postgres");
                }
            }
        }

        let mut tx = self.pool.begin().await.map_err(|e| {
            error!(error = ?e, "begin consume_download_token transaction failed");
            AppLicenseError::Internal
        })?;

        let row = sqlx::query(
            r#"SELECT
                  t.id AS token_id,
                  t.entitlement_id,
                  t.grant_id,
                  t.buyer_id,
                  t.status AS token_status,
                  t.expires_at,
                  t.allow_range,
                  COALESCE(t.storage_bucket, e.storage_bucket) AS storage_bucket,
                  COALESCE(t.storage_object_key, e.storage_object_key) AS storage_object_key,
                  e.allowed_ip_cidrs,
                  e.status AS entitlement_status,
                  g.asset_id,
                  g.asset_version_id,
                  g.seller_id,
                  g.status::text AS grant_status,
                  l.id AS license_id,
                  l.status::text AS license_status
               FROM delivery_download_sessions t
               JOIN download_entitlements e ON e.id = t.entitlement_id
               JOIN access_grants g ON g.id = t.grant_id
               JOIN licenses l ON l.id = g.license_id
               WHERE t.token_hash = $1
               LIMIT 1
               FOR UPDATE"#,
        )
        .bind(token_hash)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| {
            error!(error = ?e, "load download session failed");
            AppLicenseError::Internal
        })?
        .ok_or(AppLicenseError::Unauthorized)?;

        let token_id: Uuid = row.try_get("token_id").map_err(|e| {
            error!(error = ?e, "decode token_id failed");
            AppLicenseError::Internal
        })?;
        let grant_id: Uuid = row.try_get("grant_id").map_err(|e| {
            error!(error = ?e, "decode grant_id failed");
            AppLicenseError::Internal
        })?;
        let entitlement_id: Uuid = row.try_get("entitlement_id").map_err(|e| {
            error!(error = ?e, "decode entitlement_id failed");
            AppLicenseError::Internal
        })?;
        if let Some(redis) = &self.redis {
            let lease_key = format!(
                "hermes:{}:delivery:download_session_lease:{}",
                self.env, token_id
            );
            match redis
                .set_nx_ex(&lease_key, &request_id, Duration::from_secs(900))
                .await
            {
                Ok(leased) => {
                    if !leased {
                        return Err(AppLicenseError::Conflict(
                            "download session is already in progress".to_string(),
                        ));
                    }
                }
                Err(err) => {
                    warn!(error = ?err, "download lease guard redis unavailable; fallback to postgres");
                }
            }
        }
        let buyer_id: Uuid = row.try_get("buyer_id").map_err(|e| {
            error!(error = ?e, "decode buyer_id failed");
            AppLicenseError::Internal
        })?;
        let expires_at: OffsetDateTime = row.try_get("expires_at").map_err(|e| {
            error!(error = ?e, "decode expires_at failed");
            AppLicenseError::Internal
        })?;
        let token_status: String = row.try_get("token_status").map_err(|e| {
            error!(error = ?e, "decode token_status failed");
            AppLicenseError::Internal
        })?;
        let entitlement_status: String = row.try_get("entitlement_status").map_err(|e| {
            error!(error = ?e, "decode entitlement_status failed");
            AppLicenseError::Internal
        })?;
        let grant_status: String = row.try_get("grant_status").map_err(|e| {
            error!(error = ?e, "decode grant_status failed");
            AppLicenseError::Internal
        })?;
        let license_status: String = row.try_get("license_status").map_err(|e| {
            error!(error = ?e, "decode license_status failed");
            AppLicenseError::Internal
        })?;
        let seller_id: Uuid = row.try_get("seller_id").map_err(|e| {
            error!(error = ?e, "decode seller_id failed");
            AppLicenseError::Internal
        })?;
        let asset_id: Uuid = row.try_get("asset_id").map_err(|e| {
            error!(error = ?e, "decode asset_id failed");
            AppLicenseError::Internal
        })?;
        let asset_version_id: Uuid = row.try_get("asset_version_id").map_err(|e| {
            error!(error = ?e, "decode asset_version_id failed");
            AppLicenseError::Internal
        })?;
        let request_causation = parse_uuid_opt(&request_id);
        if !matches!(token_status.as_str(), "issued" | "accepted")
            || entitlement_status != "active"
            || grant_status != "active"
            || license_status != "active"
        {
            sqlx::query(
                "UPDATE delivery_download_sessions SET status='failed', failure_code='status_invalid', failure_message='token/grant/license/entitlement invalid', updated_at=NOW() WHERE id=$1",
            )
            .bind(token_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            sqlx::query(
                r#"INSERT INTO delivery_download_access_logs (
                     id, session_id, grant_id, entitlement_id, token_id, buyer_id, seller_id,
                     asset_id, asset_version_id, request_id, request_ip, user_agent, method, path,
                     status, http_status, bytes_sent, deny_reason, failure_code, failure_message,
                     started_at, completed_at, latency_ms, created_at
                   ) VALUES (
                     $1,$2,$3,$4,$5,$6,$7,
                     $8,$9,$10,$11::inet,$12,'GET','/api/v1/delivery/downloads/{token}',
                     'denied',401,0,'status_invalid','status_invalid','token/grant/license/entitlement invalid',
                     NOW(),NOW(),0,NOW()
                   )"#,
            )
            .bind(Uuid::now_v7())
            .bind(token_id)
            .bind(grant_id)
            .bind(entitlement_id)
            .bind(token_id)
            .bind(buyer_id)
            .bind(seller_id)
            .bind(asset_id)
            .bind(asset_version_id)
            .bind(&request_id)
            .bind(request_ip.as_deref())
            .bind(user_agent.as_deref())
            .execute(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            self.insert_outbox_in_tx(
                &mut tx,
                "download.denied.v1",
                "download_session",
                Some(token_id),
                Some(buyer_id),
                Some(request_id.as_str()),
                request_causation,
                json!({
                    "download_session_id": token_id,
                    "grant_id": grant_id,
                    "entitlement_id": entitlement_id,
                    "request_id": request_id,
                    "deny_reason": "status_invalid"
                }),
            )
            .await?;
            tx.commit().await.map_err(|_| AppLicenseError::Internal)?;
            return Err(AppLicenseError::Unauthorized);
        }
        if OffsetDateTime::now_utc() >= expires_at {
            sqlx::query(
                "UPDATE delivery_download_sessions SET status='failed', failure_code='token_expired', failure_message='download token expired', updated_at=NOW() WHERE id=$1",
            )
            .bind(token_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| {
                error!(error = ?e, "update delivery_download_sessions for token_expired failed");
                AppLicenseError::Internal
            })?;
            sqlx::query(
                r#"INSERT INTO delivery_download_access_logs (
                     id, session_id, grant_id, entitlement_id, token_id, buyer_id, seller_id,
                     asset_id, asset_version_id, request_id, request_ip, user_agent, method, path,
                     status, http_status, bytes_sent, deny_reason, failure_code, failure_message,
                     started_at, completed_at, latency_ms, created_at
                   ) VALUES (
                     $1,$2,$3,$4,$5,$6,$7,
                     $8,$9,$10,$11::inet,$12,'GET','/api/v1/delivery/downloads/{token}',
                     'denied',401,0,'token_expired','token_expired','download token expired',
                     NOW(),NOW(),0,NOW()
                   )"#,
            )
            .bind(Uuid::now_v7())
            .bind(token_id)
            .bind(grant_id)
            .bind(entitlement_id)
            .bind(token_id)
            .bind(buyer_id)
            .bind(seller_id)
            .bind(asset_id)
            .bind(asset_version_id)
            .bind(&request_id)
            .bind(request_ip.as_deref())
            .bind(user_agent.as_deref())
            .execute(&mut *tx)
            .await
            .map_err(|e| {
                error!(error = ?e, "insert delivery_download_access_logs for token_expired failed");
                AppLicenseError::Internal
            })?;
            self.insert_outbox_in_tx(
                &mut tx,
                "download.denied.v1",
                "download_session",
                Some(token_id),
                Some(buyer_id),
                Some(request_id.as_str()),
                request_causation,
                json!({
                    "download_session_id": token_id,
                    "grant_id": grant_id,
                    "entitlement_id": entitlement_id,
                    "request_id": request_id,
                    "deny_reason": "token_expired"
                }),
            )
            .await?;
            tx.commit().await.map_err(|e| {
                error!(error = ?e, "commit token_expired denial failed");
                AppLicenseError::Internal
            })?;
            return Err(AppLicenseError::Unauthorized);
        }
        let allowed_ip_cidrs: Option<Vec<String>> =
            row.try_get("allowed_ip_cidrs").map_err(|e| {
                error!(error = ?e, "decode allowed_ip_cidrs failed");
                AppLicenseError::Internal
            })?;
        if let Some(c) = &allowed_ip_cidrs
            && !c.is_empty()
            && !ip_allowed(request_ip.as_deref(), c)
        {
            sqlx::query(
                "UPDATE delivery_download_sessions SET status='failed', failure_code='ip_not_allowed', failure_message='request ip is not allowed', updated_at=NOW() WHERE id=$1",
            )
            .bind(token_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            sqlx::query(
                r#"INSERT INTO delivery_download_access_logs (
                     id, session_id, grant_id, entitlement_id, token_id, buyer_id, seller_id,
                     asset_id, asset_version_id, request_id, request_ip, user_agent, method, path,
                     status, http_status, bytes_sent, deny_reason, failure_code, failure_message,
                     started_at, completed_at, latency_ms, created_at
                   ) VALUES (
                     $1,$2,$3,$4,$5,$6,$7,
                     $8,$9,$10,$11::inet,$12,'GET','/api/v1/delivery/downloads/{token}',
                     'denied',403,0,'ip_not_allowed','ip_not_allowed','request ip is not allowed',
                     NOW(),NOW(),0,NOW()
                   )"#,
            )
            .bind(Uuid::now_v7())
            .bind(token_id)
            .bind(grant_id)
            .bind(entitlement_id)
            .bind(token_id)
            .bind(buyer_id)
            .bind(seller_id)
            .bind(asset_id)
            .bind(asset_version_id)
            .bind(&request_id)
            .bind(request_ip.as_deref())
            .bind(user_agent.as_deref())
            .execute(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            self.insert_outbox_in_tx(
                &mut tx,
                "download.denied.v1",
                "download_session",
                Some(token_id),
                Some(buyer_id),
                Some(request_id.as_str()),
                request_causation,
                json!({
                    "download_session_id": token_id,
                    "grant_id": grant_id,
                    "entitlement_id": entitlement_id,
                    "request_id": request_id,
                    "deny_reason": "ip_not_allowed"
                }),
            )
            .await?;
            tx.commit().await.map_err(|_| AppLicenseError::Internal)?;
            return Err(AppLicenseError::Forbidden);
        }

        let reservation_request_id = format!("download:{request_id}");
        let reservation_id = match self
            .reserve_quota_in_tx(
                &mut tx,
                grant_id,
                "download",
                entitlement_id,
                "download_count",
                &reservation_request_id,
            )
            .await?
        {
            Some(id) => id,
            None => {
                sqlx::query(
                "UPDATE delivery_download_sessions SET status='failed', failure_code='quota_exhausted', failure_message='download quota exhausted', updated_at=NOW() WHERE id=$1",
            )
            .bind(token_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
                sqlx::query(
                    r#"INSERT INTO delivery_download_access_logs (
                     id, session_id, grant_id, entitlement_id, token_id, buyer_id, seller_id,
                     asset_id, asset_version_id, request_id, request_ip, user_agent, method, path,
                     status, http_status, bytes_sent, deny_reason, failure_code, failure_message,
                     started_at, completed_at, latency_ms, created_at
                   ) VALUES (
                     $1,$2,$3,$4,$5,$6,$7,
                     $8,$9,$10,$11::inet,$12,'GET','/api/v1/delivery/downloads/{token}',
                     'denied',429,0,'quota_exhausted','quota_exhausted','download quota exhausted',
                     NOW(),NOW(),0,NOW()
                   )"#,
                )
                .bind(Uuid::now_v7())
                .bind(token_id)
                .bind(grant_id)
                .bind(entitlement_id)
                .bind(token_id)
                .bind(buyer_id)
                .bind(seller_id)
                .bind(asset_id)
                .bind(asset_version_id)
                .bind(&request_id)
                .bind(request_ip.as_deref())
                .bind(user_agent.as_deref())
                .execute(&mut *tx)
                .await
                .map_err(|_| AppLicenseError::Internal)?;
                self.insert_outbox_in_tx(
                    &mut tx,
                    "quota.exhausted.v1",
                    "download_entitlement",
                    Some(entitlement_id),
                    Some(buyer_id),
                    Some(request_id.as_str()),
                    request_causation,
                    json!({
                        "download_session_id": token_id,
                        "grant_id": grant_id,
                        "entitlement_id": entitlement_id,
                        "request_id": request_id
                    }),
                )
                .await?;
                self.insert_outbox_in_tx(
                    &mut tx,
                    "download.denied.v1",
                    "download_session",
                    Some(token_id),
                    Some(buyer_id),
                    Some(request_id.as_str()),
                    request_causation,
                    json!({
                        "download_session_id": token_id,
                        "grant_id": grant_id,
                        "entitlement_id": entitlement_id,
                        "request_id": request_id,
                        "deny_reason": "quota_exhausted"
                    }),
                )
                .await?;
                tx.commit().await.map_err(|_| AppLicenseError::Internal)?;
                return Err(AppLicenseError::Unprocessable(
                    "download quota exhausted".to_string(),
                ));
            }
        };
        self.insert_outbox_in_tx(
            &mut tx,
            "quota.reserved.v1",
            "quota_reservation",
            Some(reservation_id),
            Some(buyer_id),
            Some(request_id.as_str()),
            request_causation,
            json!({
                "quota_reservation_id": reservation_id,
                "download_session_id": token_id,
                "grant_id": grant_id,
                "entitlement_id": entitlement_id,
                "quota_key": "download_count",
                "units": 1
            }),
        )
        .await?;

        sqlx::query(
            "UPDATE delivery_download_sessions SET status='accepted', accepted_at=NOW(), request_id=$2, updated_at=NOW() WHERE id=$1",
        )
        .bind(token_id)
        .bind(&request_id)
        .execute(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;
        self.insert_outbox_in_tx(
            &mut tx,
            "download.session.accepted.v1",
            "download_session",
            Some(token_id),
            Some(buyer_id),
            None,
            Some(request_id.as_str()).and_then(parse_uuid_opt),
            json!({
                "download_session_id": token_id,
                "grant_id": grant_id,
                "entitlement_id": entitlement_id,
                "request_id": request_id
            }),
        )
        .await?;

        let updated = sqlx::query(
            "UPDATE delivery_download_sessions SET status='consumed', consumed_at=NOW(), started_at=COALESCE(started_at, NOW()), updated_at=NOW() WHERE id=$1 AND status IN ('issued','accepted') AND consumed_at IS NULL RETURNING id",
        )
        .bind(token_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;
        if updated.is_none() {
            sqlx::query(
                "UPDATE delivery_download_sessions SET status='failed', failure_code='already_consumed', failure_message='download token already consumed', updated_at=NOW() WHERE id=$1",
            )
            .bind(token_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            sqlx::query(
                r#"INSERT INTO delivery_download_access_logs (
                     id, session_id, grant_id, entitlement_id, token_id, buyer_id, seller_id,
                     asset_id, asset_version_id, request_id, request_ip, user_agent, method, path,
                     status, http_status, bytes_sent, deny_reason, failure_code, failure_message,
                     started_at, completed_at, latency_ms, created_at
                   ) VALUES (
                     $1,$2,$3,$4,$5,$6,$7,
                     $8,$9,$10,$11::inet,$12,'GET','/api/v1/delivery/downloads/{token}',
                     'denied',401,0,'already_consumed','already_consumed','download token already consumed',
                     NOW(),NOW(),0,NOW()
                   )"#,
            )
            .bind(Uuid::now_v7())
            .bind(token_id)
            .bind(grant_id)
            .bind(entitlement_id)
            .bind(token_id)
            .bind(buyer_id)
            .bind(seller_id)
            .bind(asset_id)
            .bind(asset_version_id)
            .bind(&request_id)
            .bind(request_ip.as_deref())
            .bind(user_agent.as_deref())
            .execute(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            self.insert_outbox_in_tx(
                &mut tx,
                "download.denied.v1",
                "download_session",
                Some(token_id),
                Some(buyer_id),
                Some(request_id.as_str()),
                request_causation,
                json!({
                    "download_session_id": token_id,
                    "grant_id": grant_id,
                    "entitlement_id": entitlement_id,
                    "request_id": request_id,
                    "deny_reason": "already_consumed"
                }),
            )
            .await?;
            tx.commit().await.map_err(|_| AppLicenseError::Internal)?;
            return Err(AppLicenseError::Unauthorized);
        }
        self.insert_outbox_in_tx(
            &mut tx,
            "download.started.v1",
            "download_session",
            Some(token_id),
            Some(buyer_id),
            None,
            Some(request_id.as_str()).and_then(parse_uuid_opt),
            json!({
                "download_session_id": token_id,
                "grant_id": grant_id,
                "entitlement_id": entitlement_id,
                "request_id": request_id
            }),
        )
        .await?;

        let bucket: String = row.try_get("storage_bucket").map_err(|e| {
            error!(error = ?e, "decode download storage_bucket failed");
            AppLicenseError::Internal
        })?;
        let key: String = row.try_get("storage_object_key").map_err(|e| {
            error!(error = ?e, "decode download storage_object_key failed");
            AppLicenseError::Internal
        })?;
        let allow_range: bool = row
            .try_get("allow_range")
            .map_err(|_| AppLicenseError::Internal)?;
        let (content_type, bytes) = match fetch_object_bytes(&bucket, &key).await {
            Ok(v) => v,
            Err(err) => {
                let _ = self
                    .release_quota_in_tx(&mut tx, reservation_id, "upstream_failed")
                    .await;
                let _ = sqlx::query(
                    "UPDATE delivery_download_sessions SET status='failed', failure_code='object_fetch_failed', failure_message=$2, updated_at=NOW() WHERE id=$1",
                )
                .bind(token_id)
                .bind(err.to_string())
                .execute(&mut *tx)
                .await;
                let _ = sqlx::query(
                    r#"INSERT INTO delivery_download_access_logs (
                         id, session_id, grant_id, entitlement_id, token_id, buyer_id, seller_id,
                         asset_id, asset_version_id, request_id, request_ip, user_agent, method, path,
                         status, http_status, bytes_sent, failure_code, failure_message,
                         started_at, completed_at, latency_ms, created_at
                       ) VALUES (
                         $1,$2,$3,$4,$5,$6,$7,
                         $8,$9,$10,$11::inet,$12,'GET','/api/v1/delivery/downloads/{token}',
                         'failed',502,0,'object_fetch_failed',$13,
                         NOW(),NOW(),0,NOW()
                       )"#,
                )
                .bind(Uuid::now_v7())
                .bind(token_id)
                .bind(grant_id)
                .bind(entitlement_id)
                .bind(token_id)
                .bind(buyer_id)
                .bind(seller_id)
                .bind(asset_id)
                .bind(asset_version_id)
                .bind(&request_id)
                .bind(request_ip.as_deref())
                .bind(user_agent.as_deref())
                .bind(err.to_string())
                .execute(&mut *tx)
                .await;
                let _ = self
                    .insert_outbox_in_tx(
                        &mut tx,
                        "quota.released.v1",
                        "quota_reservation",
                        Some(reservation_id),
                        Some(buyer_id),
                        Some(request_id.as_str()),
                        request_causation,
                        json!({
                            "quota_reservation_id": reservation_id,
                            "download_session_id": token_id,
                            "grant_id": grant_id,
                            "entitlement_id": entitlement_id,
                            "quota_key": "download_count",
                            "units": 1,
                            "reason": "upstream_failed"
                        }),
                    )
                    .await;
                let _ = self
                    .insert_outbox_in_tx(
                        &mut tx,
                        "download.failed.v1",
                        "download_session",
                        Some(token_id),
                        Some(buyer_id),
                        Some(request_id.as_str()),
                        request_causation,
                        json!({
                            "download_session_id": token_id,
                            "grant_id": grant_id,
                            "entitlement_id": entitlement_id,
                            "request_id": request_id,
                            "failure_code": "object_fetch_failed",
                            "failure_message": err.to_string()
                        }),
                    )
                    .await;
                let _ = tx.commit().await;
                return Err(err);
            }
        };
        let (range_start, range_end, response_bytes, status_code, content_range) =
            match resolve_download_range(
                range_header.as_deref(),
                allow_range,
                &bytes,
                i64::try_from(bytes.len()).map_err(|_| AppLicenseError::Internal)?,
            ) {
                Ok(v) => v,
                Err(err) => {
                    let _ = self
                        .release_quota_in_tx(&mut tx, reservation_id, "invalid_range")
                        .await;
                    let _ = sqlx::query(
                        "UPDATE delivery_download_sessions SET status='failed', failure_code='invalid_range', failure_message=$2, updated_at=NOW() WHERE id=$1",
                    )
                    .bind(token_id)
                    .bind(err.to_string())
                    .execute(&mut *tx)
                    .await;
                    let _ = sqlx::query(
                        r#"INSERT INTO delivery_download_access_logs (
                             id, session_id, grant_id, entitlement_id, token_id, buyer_id, seller_id,
                             asset_id, asset_version_id, request_id, request_ip, user_agent, method, path,
                             status, http_status, bytes_sent, failure_code, failure_message,
                             started_at, completed_at, latency_ms, created_at
                           ) VALUES (
                             $1,$2,$3,$4,$5,$6,$7,
                             $8,$9,$10,$11::inet,$12,'GET','/api/v1/delivery/downloads/{token}',
                             'failed',416,0,'invalid_range',$13,
                             NOW(),NOW(),0,NOW()
                           )"#,
                    )
                    .bind(Uuid::now_v7())
                    .bind(token_id)
                    .bind(grant_id)
                    .bind(entitlement_id)
                    .bind(token_id)
                    .bind(buyer_id)
                    .bind(seller_id)
                    .bind(asset_id)
                    .bind(asset_version_id)
                    .bind(&request_id)
                    .bind(request_ip.as_deref())
                    .bind(user_agent.as_deref())
                    .bind(err.to_string())
                    .execute(&mut *tx)
                    .await;
                    let _ = self
                        .insert_outbox_in_tx(
                            &mut tx,
                            "quota.released.v1",
                            "quota_reservation",
                            Some(reservation_id),
                            Some(buyer_id),
                            Some(request_id.as_str()),
                            request_causation,
                            json!({
                                "quota_reservation_id": reservation_id,
                                "download_session_id": token_id,
                                "grant_id": grant_id,
                                "entitlement_id": entitlement_id,
                                "quota_key": "download_count",
                                "units": 1,
                                "reason": "invalid_range"
                            }),
                        )
                        .await;
                    let _ = self
                        .insert_outbox_in_tx(
                            &mut tx,
                            "download.failed.v1",
                            "download_session",
                            Some(token_id),
                            Some(buyer_id),
                            Some(request_id.as_str()),
                            request_causation,
                            json!({
                                "download_session_id": token_id,
                                "grant_id": grant_id,
                                "entitlement_id": entitlement_id,
                                "request_id": request_id,
                                "failure_code": "invalid_range",
                                "failure_message": err.to_string()
                            }),
                        )
                        .await;
                    let _ = tx.commit().await;
                    return Err(err);
                }
            };
        let bytes_len =
            i64::try_from(response_bytes.len()).map_err(|_| AppLicenseError::Internal)?;

        self.confirm_quota_in_tx(&mut tx, reservation_id).await?;
        self.insert_outbox_in_tx(
            &mut tx,
            "quota.confirmed.v1",
            "quota_reservation",
            Some(reservation_id),
            Some(buyer_id),
            Some(request_id.as_str()),
            request_causation,
            json!({
                "quota_reservation_id": reservation_id,
                "download_session_id": token_id,
                "grant_id": grant_id,
                "entitlement_id": entitlement_id,
                "quota_key": "download_count",
                "units": 1
            }),
        )
        .await?;

        let range_log_id = Uuid::now_v7();
        sqlx::query(
            r#"INSERT INTO delivery_download_ranges (
                 id, session_id, range_start, range_end, bytes_sent, status, started_at, completed_at
               ) VALUES (
                 $1,$2,$3,$4,$5,'completed',NOW(),NOW()
               )"#,
        )
        .bind(range_log_id)
        .bind(token_id)
        .bind(range_start)
        .bind(range_end)
        .bind(bytes_len)
        .execute(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;
        sqlx::query(
            r#"INSERT INTO delivery_download_access_logs (
                 id, session_id, grant_id, entitlement_id, token_id, buyer_id, seller_id,
                 asset_id, asset_version_id, request_id, request_ip, user_agent, method, path,
                 status, http_status, bytes_sent, started_at, completed_at, latency_ms, created_at
               ) VALUES (
                 $1,$2,$3,$4,$5,$6,$7,
                 $8,$9,$10,$11::inet,$12,'GET','/api/v1/delivery/downloads/{token}',
                 'completed',$13,$14,NOW(),NOW(),$15,NOW()
               )"#,
        )
        .bind(Uuid::now_v7())
        .bind(token_id)
        .bind(grant_id)
        .bind(entitlement_id)
        .bind(token_id)
        .bind(buyer_id)
        .bind(
            row.try_get::<Uuid, _>("seller_id")
                .map_err(|_| AppLicenseError::Internal)?,
        )
        .bind(asset_id)
        .bind(asset_version_id)
        .bind(&request_id)
        .bind(request_ip.as_deref())
        .bind(user_agent.as_deref())
        .bind(i32::from(status_code))
        .bind(bytes_len)
        .bind(0_i64)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            error!(error = ?e, "insert delivery_download_access_logs failed");
            AppLicenseError::Internal
        })?;

        self.insert_usage_event_in_tx(
            &mut tx,
            "download.completed",
            "download_entitlement",
            entitlement_id,
            Some(buyer_id),
            Some(
                row.try_get("seller_id")
                    .map_err(|_| AppLicenseError::Internal)?,
            ),
            Some(asset_id),
            Some(grant_id),
            "download_count",
            1,
            "delivery.download",
            Some(request_id.clone()),
            json!({
              "bytes_sent": bytes_len
            }),
        )
        .await
        .map_err(|e| {
            error!(error = ?e, "insert usage event for download failed");
            e
        })?;

        sqlx::query(
            "UPDATE delivery_download_sessions SET status='completed', started_at=COALESCE(started_at, NOW()), completed_at=NOW(), bytes_sent=$2, updated_at=NOW() WHERE id=$1",
        )
        .bind(token_id)
        .bind(bytes_len)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            error!(error = ?e, "update delivery_download_sessions completed failed");
            AppLicenseError::Internal
        })?;

        self.insert_outbox_in_tx(
            &mut tx,
            "download.completed.v1",
            "download_token",
            Some(token_id),
            Some(buyer_id),
            None,
            None,
            json!({
                "download_token_id": token_id,
                "grant_id": grant_id,
                "entitlement_id": entitlement_id,
                "bytes_sent": bytes_len,
                "request_id": request_id,
                "allow_range": allow_range,
                "range_start": range_start,
                "range_end": range_end
            }),
        )
        .await
        .map_err(|e| {
            error!(error = ?e, "insert outbox for download.completed.v1 failed");
            e
        })?;

        tx.commit().await.map_err(|e| {
            error!(error = ?e, "commit download consume transaction failed");
            AppLicenseError::Internal
        })?;
        Ok(DownloadDeliveryResult {
            request_id,
            filename: object_key_filename(&key),
            content_type,
            status_code,
            content_range,
            bytes: response_bytes,
        })
    }

}
