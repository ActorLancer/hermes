impl LicenseService {
    pub async fn list_api_access_keys_for_grant(
        &self,
        buyer_id: Uuid,
        grant_id: Uuid,
    ) -> AppLicenseResult<Vec<ApiAccessKeySummary>> {
        let models = ents::api_access_keys::Entity::find()
            .filter(ents::api_access_keys::Column::GrantId.eq(grant_id))
            .filter(ents::api_access_keys::Column::BuyerId.eq(buyer_id))
            .order_by_desc(ents::api_access_keys::Column::CreatedAt)
            .all(&self.orm)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
        Ok(models
            .into_iter()
            .map(|m| ApiAccessKeySummary {
                id: m.id,
                grant_id: m.grant_id,
                buyer_id: m.buyer_id,
                key_prefix: m.key_prefix,
                name: m.name,
                status: m.status,
                expires_at: m.expires_at,
                last_used_at: m.last_used_at,
                created_at: m.created_at,
                revoked_at: m.revoked_at,
            })
            .collect())
    }

    pub async fn create_api_access_key(
        &self,
        buyer_id: Uuid,
        grant_id: Uuid,
        name: String,
        expires_at: Option<OffsetDateTime>,
    ) -> AppLicenseResult<CreateApiAccessKeyResponse> {
        let grant = ents::access_grants::Entity::find_by_id(grant_id)
            .one(&self.orm)
            .await
            .map_err(|_| AppLicenseError::Internal)?
            .ok_or(AppLicenseError::NotFound)?;
        if grant.buyer_id != buyer_id {
            return Err(AppLicenseError::Forbidden);
        }
        let license = ents::licenses::Entity::find_by_id(grant.license_id)
            .one(&self.orm)
            .await
            .map_err(|_| AppLicenseError::Internal)?
            .ok_or(AppLicenseError::NotFound)?;
        if grant.status != DbAccessGrantStatus::Active || license.status != DbLicenseStatus::Active
        {
            return Err(AppLicenseError::Unprocessable(
                "grant/license not active".to_string(),
            ));
        }

        let raw = self.generate_api_key();
        let key_hash = self.hash_token(&raw)?;
        let prefix = raw.split('.').next().unwrap_or_default().to_string();
        let key_id = Uuid::now_v7();
        ents::api_access_keys::ActiveModel {
            id: Set(key_id),
            grant_id: Set(grant_id),
            buyer_id: Set(buyer_id),
            key_prefix: Set(prefix.clone()),
            key_hash: Set(key_hash),
            name: Set(name.clone()),
            status: Set("active".to_string()),
            expires_at: Set(expires_at),
            last_used_at: Set(None),
            created_at: Set(OffsetDateTime::now_utc()),
            revoked_at: Set(None),
        }
        .insert(&self.orm)
        .await
        .map_err(map_sea_error)?;

        if let Some(redis) = &self.redis {
            let _ = redis
                .set_string_ex(
                    &self.gateway_api_key_prefix_cache_key(&prefix),
                    &key_id.to_string(),
                    Duration::from_secs(300),
                )
                .await;
        }

        Ok(CreateApiAccessKeyResponse {
            id: key_id,
            name,
            key: raw,
            prefix,
            expires_at,
        })
    }

    pub async fn revoke_api_access_key(
        &self,
        buyer_id: Uuid,
        grant_id: Uuid,
        key_id: Uuid,
    ) -> AppLicenseResult<()> {
        let model = ents::api_access_keys::Entity::find()
            .filter(ents::api_access_keys::Column::Id.eq(key_id))
            .filter(ents::api_access_keys::Column::GrantId.eq(grant_id))
            .filter(ents::api_access_keys::Column::BuyerId.eq(buyer_id))
            .filter(ents::api_access_keys::Column::Status.eq("active"))
            .one(&self.orm)
            .await
            .map_err(|_| AppLicenseError::Internal)?
            .ok_or(AppLicenseError::NotFound)?;
        let key_hash = model.key_hash.clone();
        let key_prefix = model.key_prefix.clone();
        let mut am: ents::api_access_keys::ActiveModel = model.into();
        am.status = Set("revoked".to_string());
        am.revoked_at = Set(Some(OffsetDateTime::now_utc()));
        am.update(&self.orm)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
        self.bump_api_access_key_revocation_version_cache(key_id)
            .await;
        self.invalidate_api_key_auth_cache_by_hash(&key_hash).await;
        if let Some(redis) = &self.redis {
            let _ = redis
                .del(&self.gateway_api_key_prefix_cache_key(&key_prefix))
                .await;
        }
        Ok(())
    }

    pub async fn create_api_provider_connection_for_seller(
        &self,
        seller_id: Uuid,
        input: CreateApiProviderConnectionInput,
    ) -> AppLicenseResult<ApiProviderConnectionSummary> {
        let provider_mode = input.provider_mode.trim().to_ascii_lowercase();
        if provider_mode != "hosted" && provider_mode != "proxy" {
            return Err(AppLicenseError::InvalidInput(
                "provider_mode must be hosted or proxy".to_string(),
            ));
        }
        let auth_type = input
            .auth_type
            .unwrap_or_else(|| "none".to_string())
            .trim()
            .to_ascii_lowercase();
        if !matches!(
            auth_type.as_str(),
            "none" | "bearer" | "basic" | "api_key_header"
        ) {
            return Err(AppLicenseError::InvalidInput(
                "auth_type must be none/bearer/basic/api_key_header".to_string(),
            ));
        }
        let name = input.name.trim();
        if name.is_empty() {
            return Err(AppLicenseError::InvalidInput(
                "provider name is required".to_string(),
            ));
        }
        let base_url = input.base_url.as_deref().map(str::trim).and_then(|v| {
            if v.is_empty() {
                None
            } else {
                Some(v.to_string())
            }
        });
        if provider_mode == "proxy" && base_url.is_none() {
            return Err(AppLicenseError::InvalidInput(
                "proxy mode requires base_url".to_string(),
            ));
        }
        if let Some(url) = base_url.as_deref() {
            Url::parse(url).map_err(|_| {
                AppLicenseError::InvalidInput("base_url must be a valid url".to_string())
            })?;
        }

        let owner = ents::data_assets::Entity::find_by_id(input.asset_id)
            .filter(ents::data_assets::Column::DeletedAt.is_null())
            .one(&self.orm)
            .await
            .map_err(|_| AppLicenseError::Internal)?
            .map(|m| m.owner_user_id)
            .ok_or(AppLicenseError::NotFound)?;
        if owner != seller_id {
            return Err(AppLicenseError::Forbidden);
        }

        let encrypted_credentials = if auth_type == "none" {
            None
        } else {
            let plain = input.credentials.unwrap_or_else(|| json!({}));
            if !plain.is_object() {
                return Err(AppLicenseError::InvalidInput(
                    "credentials must be a json object".to_string(),
                ));
            }
            Some(encrypt_provider_credentials(
                &self.config.token.pepper,
                &plain,
            )?)
        };

        let provider_id = Uuid::now_v7();
        let now = OffsetDateTime::now_utc();
        let row = ents::api_provider_connections::ActiveModel {
            id: Set(provider_id),
            seller_id: Set(seller_id),
            asset_id: Set(input.asset_id),
            provider_mode: Set(provider_mode),
            name: Set(name.to_string()),
            base_url: Set(base_url),
            auth_type: Set(auth_type),
            encrypted_credentials: Set(encrypted_credentials),
            status: Set("active".to_string()),
            health_status: Set("healthy".to_string()),
            created_at: Set(now),
            updated_at: Set(now),
        }
        .insert(&self.orm)
        .await
        .map_err(map_sea_error)?;
        Ok(ApiProviderConnectionSummary {
            id: row.id,
            seller_id: row.seller_id,
            asset_id: row.asset_id,
            provider_mode: row.provider_mode,
            name: row.name,
            base_url: row.base_url,
            auth_type: row.auth_type,
            status: row.status,
            health_status: row.health_status,
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
    }

    pub async fn list_api_provider_connections_for_seller(
        &self,
        seller_id: Uuid,
        asset_id: Option<Uuid>,
    ) -> AppLicenseResult<Vec<ApiProviderConnectionSummary>> {
        let mut query = ents::api_provider_connections::Entity::find()
            .filter(ents::api_provider_connections::Column::SellerId.eq(seller_id));
        if let Some(v) = asset_id {
            query = query.filter(ents::api_provider_connections::Column::AssetId.eq(v));
        }
        let models = query
            .order_by_desc(ents::api_provider_connections::Column::CreatedAt)
            .all(&self.orm)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
        Ok(models
            .into_iter()
            .map(|m| ApiProviderConnectionSummary {
                id: m.id,
                seller_id: m.seller_id,
                asset_id: m.asset_id,
                provider_mode: m.provider_mode,
                name: m.name,
                base_url: m.base_url,
                auth_type: m.auth_type,
                status: m.status,
                health_status: m.health_status,
                created_at: m.created_at,
                updated_at: m.updated_at,
            })
            .collect())
    }

    pub async fn create_api_endpoint_spec_for_seller(
        &self,
        seller_id: Uuid,
        provider_connection_id: Uuid,
        input: CreateApiEndpointSpecInput,
    ) -> AppLicenseResult<ApiEndpointSpecSummary> {
        let provider = ents::api_provider_connections::Entity::find_by_id(provider_connection_id)
            .one(&self.orm)
            .await
            .map_err(|_| AppLicenseError::Internal)?
            .ok_or(AppLicenseError::NotFound)?;
        if provider.seller_id != seller_id {
            return Err(AppLicenseError::Forbidden);
        }
        if provider.status != "active" {
            return Err(AppLicenseError::Unprocessable(
                "provider connection is not active".to_string(),
            ));
        }
        let asset_id = provider.asset_id;
        let provider_mode = provider.provider_mode.clone();

        let endpoint_key = input.endpoint_key.trim();
        if endpoint_key.is_empty() {
            return Err(AppLicenseError::InvalidInput(
                "endpoint_key is required".to_string(),
            ));
        }
        let title = input.title.trim();
        if title.is_empty() {
            return Err(AppLicenseError::InvalidInput(
                "title is required".to_string(),
            ));
        }
        let public_path = input.public_path.trim();
        if public_path.is_empty() || !public_path.starts_with('/') {
            return Err(AppLicenseError::InvalidInput(
                "public_path must start with '/'".to_string(),
            ));
        }
        let method = input.method.trim().to_ascii_uppercase();
        if method != "GET" && method != "POST" {
            return Err(AppLicenseError::InvalidInput(
                "method must be GET or POST".to_string(),
            ));
        }
        let description = input.description.as_deref().map(str::trim).and_then(|v| {
            if v.is_empty() {
                None
            } else {
                Some(v.to_string())
            }
        });
        let upstream_path = input.upstream_path.as_deref().map(str::trim).and_then(|v| {
            if v.is_empty() {
                None
            } else {
                Some(v.to_string())
            }
        });
        let allowed_query_params = input.allowed_query_params.clone().unwrap_or_default();
        let hosted_query_template = input
            .hosted_query_template
            .as_deref()
            .map(str::trim)
            .and_then(|v| {
                if v.is_empty() {
                    None
                } else {
                    Some(v.to_string())
                }
            });
        let hosted_clickhouse_database = input
            .hosted_clickhouse_database
            .as_deref()
            .map(str::trim)
            .and_then(|v| {
                if v.is_empty() {
                    None
                } else {
                    Some(v.to_string())
                }
            });
        let hosted_clickhouse_view = input
            .hosted_clickhouse_view
            .as_deref()
            .map(str::trim)
            .and_then(|v| {
                if v.is_empty() {
                    None
                } else {
                    Some(v.to_string())
                }
            });
        if provider_mode == "proxy" {
            if upstream_path.is_none() {
                return Err(AppLicenseError::InvalidInput(
                    "proxy endpoint requires upstream_path".to_string(),
                ));
            }
        } else if hosted_query_template.is_none() {
            return Err(AppLicenseError::InvalidInput(
                "hosted endpoint requires hosted_query_template".to_string(),
            ));
        } else if hosted_clickhouse_database.is_none() || hosted_clickhouse_view.is_none() {
            return Err(AppLicenseError::InvalidInput(
                "hosted endpoint requires hosted_clickhouse_database and hosted_clickhouse_view"
                    .to_string(),
            ));
        }
        if input.max_rows_default.is_some_and(|v| v <= 0) {
            return Err(AppLicenseError::InvalidInput(
                "max_rows_default must be > 0".to_string(),
            ));
        }
        if input.max_response_bytes_default.is_some_and(|v| v <= 0) {
            return Err(AppLicenseError::InvalidInput(
                "max_response_bytes_default must be > 0".to_string(),
            ));
        }
        if input.timeout_ms.is_some_and(|v| v <= 0) {
            return Err(AppLicenseError::InvalidInput(
                "timeout_ms must be > 0".to_string(),
            ));
        }
        if input.max_request_bytes.is_some_and(|v| v <= 0) {
            return Err(AppLicenseError::InvalidInput(
                "max_request_bytes must be > 0".to_string(),
            ));
        }
        let request_schema = input.request_schema.clone();
        let response_schema = input.response_schema.clone();
        let allowed_headers = input.allowed_headers.clone().unwrap_or_default();
        let blocked_headers = if let Some(v) = input.blocked_headers {
            v
        } else {
            vec![
                "host".to_string(),
                "authorization".to_string(),
                "x-forwarded-for".to_string(),
                "x-real-ip".to_string(),
            ]
        };

        let tx = self.orm.begin().await.map_err(|_| AppLicenseError::Internal)?;
        let now = OffsetDateTime::now_utc();
        let endpoint_id = Uuid::now_v7();
        ents::api_endpoint_specs::ActiveModel {
            id: Set(endpoint_id),
            provider_connection_id: Set(provider_connection_id),
            asset_id: Set(asset_id),
            seller_id: Set(seller_id),
            endpoint_key: Set(endpoint_key.to_string()),
            title: Set(title.to_string()),
            description: Set(description.clone()),
            provider_mode: Set(provider_mode.clone()),
            public_path: Set(public_path.to_string()),
            method: Set(method.clone()),
            status: Set("active".to_string()),
            created_at: Set(now),
            updated_at: Set(now),
        }
        .insert(&tx)
        .await
        .map_err(map_sea_error)?;

        let mut active_template_id: Option<Uuid> = None;
        let mut active_template_version: Option<i32> = None;
        let mut active_policy_id: Option<Uuid> = None;
        let mut active_policy_version: Option<i32> = None;
        if provider_mode == "hosted" {
            let sql_template = input.hosted_query_template.clone().ok_or_else(|| {
                AppLicenseError::InvalidInput("missing hosted_query_template".to_string())
            })?;
            let clickhouse_database = hosted_clickhouse_database.clone().ok_or_else(|| {
                AppLicenseError::InvalidInput("missing hosted_clickhouse_database".to_string())
            })?;
            let clickhouse_view = hosted_clickhouse_view.clone().ok_or_else(|| {
                AppLicenseError::InvalidInput("missing hosted_clickhouse_view".to_string())
            })?;
            let template_id = Uuid::now_v7();
            let template_version = 1_i32;
            ents::api_hosted_query_templates::ActiveModel {
                id: Set(template_id),
                endpoint_id: Set(endpoint_id),
                template_version: Set(template_version),
                clickhouse_database: Set(clickhouse_database),
                clickhouse_view: Set(clickhouse_view),
                sql_template: Set(sql_template),
                parameter_schema: Set(request_schema.clone()),
                response_schema: Set(response_schema.clone()),
                allowed_columns: Set(Vec::<String>::new()),
                required_filters: Set(json!({})),
                max_rows: Set(input.max_rows_default.unwrap_or(1000)),
                max_response_bytes: Set(input.max_response_bytes_default.unwrap_or(10 * 1024 * 1024)),
                max_execution_time_ms: Set(input.timeout_ms.unwrap_or(10_000)),
                status: Set("active".to_string()),
                created_by: Set(seller_id),
                reviewed_by: Set(Some(seller_id)),
                reviewed_at: Set(Some(now)),
                created_at: Set(now),
                updated_at: Set(now),
            }
            .insert(&tx)
            .await
            .map_err(map_sea_error)?;
            active_template_id = Some(template_id);
            active_template_version = Some(template_version);
        } else if provider_mode == "proxy" {
            let policy_id = Uuid::now_v7();
            let policy_version = 1_i32;
            let retry_policy = input
                .retry_policy
                .clone()
                .unwrap_or_else(|| json!({"enabled": false}));
            let circuit_breaker_policy = input
                .circuit_breaker_policy
                .clone()
                .unwrap_or_else(|| json!({"enabled": false}));
            ents::api_proxy_policies::ActiveModel {
                id: Set(policy_id),
                endpoint_id: Set(endpoint_id),
                policy_version: Set(policy_version),
                provider_connection_id: Set(provider_connection_id),
                upstream_method: Set(method.clone()),
                upstream_path: Set(input.upstream_path.clone().unwrap_or_default()),
                request_schema: Set(request_schema),
                response_schema: Set(response_schema),
                allowed_query_params: Set(allowed_query_params),
                allowed_request_headers: Set(allowed_headers),
                blocked_request_headers: Set(blocked_headers),
                timeout_ms: Set(input.timeout_ms.unwrap_or(10_000)),
                max_request_bytes: Set(input.max_request_bytes.unwrap_or(1_048_576)),
                max_response_bytes: Set(input.max_response_bytes_default.unwrap_or(10 * 1024 * 1024)),
                retry_policy: Set(retry_policy),
                circuit_breaker_policy: Set(circuit_breaker_policy),
                status: Set("active".to_string()),
                created_by: Set(seller_id),
                reviewed_by: Set(Some(seller_id)),
                reviewed_at: Set(Some(now)),
                created_at: Set(now),
                updated_at: Set(now),
            }
            .insert(&tx)
            .await
            .map_err(map_sea_error)?;
            active_policy_id = Some(policy_id);
            active_policy_version = Some(policy_version);
        }

        tx.commit().await.map_err(|_| AppLicenseError::Internal)?;

        Ok(ApiEndpointSpecSummary {
            id: endpoint_id,
            provider_connection_id,
            asset_id,
            seller_id,
            endpoint_key: endpoint_key.to_string(),
            title: title.to_string(),
            description,
            provider_mode,
            public_path: public_path.to_string(),
            method,
            active_template_id,
            active_template_version,
            active_policy_id,
            active_policy_version,
            status: "active".to_string(),
            created_at: now,
            updated_at: now,
        })
    }

    pub async fn list_api_endpoint_specs_for_seller(
        &self,
        seller_id: Uuid,
        provider_connection_id: Uuid,
    ) -> AppLicenseResult<Vec<ApiEndpointSpecSummary>> {
        let provider = ents::api_provider_connections::Entity::find_by_id(provider_connection_id)
            .one(&self.orm)
            .await
            .map_err(|_| AppLicenseError::Internal)?
            .ok_or(AppLicenseError::NotFound)?;
        if provider.seller_id != seller_id {
            return Err(AppLicenseError::Forbidden);
        }
        let models = ents::api_endpoint_specs::Entity::find()
            .filter(
                ents::api_endpoint_specs::Column::ProviderConnectionId.eq(provider_connection_id),
            )
            .order_by_desc(ents::api_endpoint_specs::Column::CreatedAt)
            .all(&self.orm)
            .await
            .map_err(|_| AppLicenseError::Internal)?;

        let mut out = Vec::with_capacity(models.len());
        for m in models {
            let active_template = ents::api_hosted_query_templates::Entity::find()
                .filter(ents::api_hosted_query_templates::Column::EndpointId.eq(m.id))
                .filter(ents::api_hosted_query_templates::Column::Status.eq("active"))
                .order_by_desc(ents::api_hosted_query_templates::Column::TemplateVersion)
                .one(&self.orm)
                .await
                .map_err(|_| AppLicenseError::Internal)?;
            let active_policy = ents::api_proxy_policies::Entity::find()
                .filter(ents::api_proxy_policies::Column::EndpointId.eq(m.id))
                .filter(ents::api_proxy_policies::Column::Status.eq("active"))
                .order_by_desc(ents::api_proxy_policies::Column::PolicyVersion)
                .one(&self.orm)
                .await
                .map_err(|_| AppLicenseError::Internal)?;
            out.push(ApiEndpointSpecSummary {
                id: m.id,
                provider_connection_id: m.provider_connection_id,
                asset_id: m.asset_id,
                seller_id: m.seller_id,
                endpoint_key: m.endpoint_key,
                title: m.title,
                description: m.description,
                provider_mode: m.provider_mode,
                public_path: m.public_path,
                method: m.method,
                active_template_id: active_template.as_ref().map(|t| t.id),
                active_template_version: active_template.as_ref().map(|t| t.template_version),
                active_policy_id: active_policy.as_ref().map(|p| p.id),
                active_policy_version: active_policy.as_ref().map(|p| p.policy_version),
                status: m.status,
                created_at: m.created_at,
                updated_at: m.updated_at,
            });
        }
        Ok(out)
    }

    pub async fn list_api_call_access_logs_admin(
        &self,
        page: i64,
        page_size: i64,
        grant_id: Option<Uuid>,
        endpoint_id: Option<Uuid>,
        buyer_id: Option<Uuid>,
        seller_id: Option<Uuid>,
        status: Option<String>,
    ) -> AppLicenseResult<Vec<ApiCallAccessLogSummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;
        let mut query = ents::api_call_access_logs::Entity::find();
        if let Some(v) = grant_id {
            query = query.filter(ents::api_call_access_logs::Column::GrantId.eq(v));
        }
        if let Some(v) = endpoint_id {
            query = query.filter(ents::api_call_access_logs::Column::EndpointId.eq(v));
        }
        if let Some(v) = buyer_id {
            query = query.filter(ents::api_call_access_logs::Column::BuyerId.eq(v));
        }
        if let Some(v) = seller_id {
            query = query.filter(ents::api_call_access_logs::Column::SellerId.eq(v));
        }
        if let Some(v) = status {
            query = query.filter(ents::api_call_access_logs::Column::Status.eq(v));
        }
        let models = query
            .order_by_desc(ents::api_call_access_logs::Column::CreatedAt)
            .limit(page_size as u64)
            .offset(offset as u64)
            .all(&self.orm)
            .await
            .map_err(|_| AppLicenseError::Internal)?;

        Ok(models
            .into_iter()
            .map(|m| ApiCallAccessLogSummary {
                id: m.id,
                request_id: m.request_id,
                gateway_request_id: m.gateway_request_id,
                grant_id: m.grant_id,
                entitlement_id: m.entitlement_id,
                endpoint_id: m.endpoint_id,
                buyer_id: m.buyer_id,
                seller_id: m.seller_id,
                asset_id: m.asset_id,
                provider_mode: m.provider_mode,
                method: m.method,
                path: m.path,
                status: m.status,
                http_status: m.http_status,
                provider_http_status: m.provider_http_status,
                charged: m.charged,
                charge_units: m.charge_units,
                rows_returned: m.rows_returned,
                bytes_returned: m.bytes_returned,
                latency_ms: m.latency_ms,
                provider_latency_ms: m.provider_latency_ms,
                deny_reason: m.deny_reason,
                failure_code: m.failure_code,
                failure_message: m.failure_message,
                trace_id: m.trace_id,
                created_at: m.created_at,
                completed_at: m.completed_at,
            })
            .collect())
    }

    pub async fn list_usage_events_admin(
        &self,
        page: i64,
        page_size: i64,
        grant_id: Option<Uuid>,
        buyer_id: Option<Uuid>,
        seller_id: Option<Uuid>,
        asset_id: Option<Uuid>,
        event_type: Option<String>,
    ) -> AppLicenseResult<Vec<UsageEventSummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;
        let mut query = ents::usage_events::Entity::find();
        if let Some(v) = grant_id {
            query = query.filter(ents::usage_events::Column::GrantId.eq(v));
        }
        if let Some(v) = buyer_id {
            query = query.filter(ents::usage_events::Column::BuyerId.eq(v));
        }
        if let Some(v) = seller_id {
            query = query.filter(ents::usage_events::Column::SellerId.eq(v));
        }
        if let Some(v) = asset_id {
            query = query.filter(ents::usage_events::Column::AssetId.eq(v));
        }
        if let Some(v) = event_type {
            query = query.filter(ents::usage_events::Column::EventType.eq(v));
        }
        let models = query
            .order_by_desc(ents::usage_events::Column::OccurredAt)
            .limit(page_size as u64)
            .offset(offset as u64)
            .all(&self.orm)
            .await
            .map_err(|_| AppLicenseError::Internal)?;

        Ok(models
            .into_iter()
            .map(|m| UsageEventSummary {
                id: m.id,
                event_id: m.event_id,
                event_type: m.event_type,
                subject_type: m.subject_type,
                subject_id: m.subject_id,
                buyer_id: m.buyer_id,
                seller_id: m.seller_id,
                asset_id: m.asset_id,
                grant_id: m.grant_id,
                usage_unit: m.usage_unit,
                usage_value: m.usage_value,
                source: m.source,
                request_id: m.request_id,
                occurred_at: m.occurred_at,
                payload: m.payload,
                exported_to_metering: m.exported_to_metering,
                exported_at: m.exported_at,
                created_at: m.created_at,
            })
            .collect())
    }

    pub async fn check_access(
        &self,
        buyer_id: Uuid,
        input: AccessCheckInput,
    ) -> AppLicenseResult<AccessCheckResult> {
        let decision = self
            .get_access_grant_for_buyer(buyer_id, input.grant_id)
            .await
            .map(|g| g.status)
            .unwrap_or_else(|_| "not_found".to_string());
        if decision == "not_found" {
            return Ok(AccessCheckResult {
                allowed: false,
                reason: "GRANT_NOT_FOUND".to_string(),
                remaining: json!({}),
            });
        }
        let row = sqlx::query(
            r#"SELECT g.status::text AS grant_status, l.status::text AS license_status,
                      g.valid_from AS grant_valid_from, g.valid_until AS grant_valid_until,
                      l.valid_from AS license_valid_from, l.valid_until AS license_valid_until
               FROM access_grants g
               JOIN licenses l ON l.id = g.license_id
               WHERE g.id=$1 AND g.buyer_id=$2
               LIMIT 1"#,
        )
        .bind(input.grant_id)
        .bind(buyer_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?
        .ok_or(AppLicenseError::NotFound)?;

        let grant_status: String = row
            .try_get("grant_status")
            .map_err(|_| AppLicenseError::Internal)?;
        let license_status: String = row
            .try_get("license_status")
            .map_err(|_| AppLicenseError::Internal)?;
        if license_status != "active" {
            return Ok(AccessCheckResult {
                allowed: false,
                reason: "LICENSE_NOT_ACTIVE".to_string(),
                remaining: json!({}),
            });
        }
        if grant_status == "revoked" {
            return Ok(AccessCheckResult {
                allowed: false,
                reason: "GRANT_REVOKED".to_string(),
                remaining: json!({}),
            });
        }
        if grant_status != "active" {
            return Ok(AccessCheckResult {
                allowed: false,
                reason: "GRANT_NOT_ACTIVE".to_string(),
                remaining: json!({}),
            });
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
            return Ok(AccessCheckResult {
                allowed: false,
                reason: "GRANT_NOT_STARTED".to_string(),
                remaining: json!({}),
            });
        }
        if grant_valid_until.is_some_and(|v| now >= v)
            || license_valid_until.is_some_and(|v| now >= v)
        {
            return Ok(AccessCheckResult {
                allowed: false,
                reason: "GRANT_EXPIRED".to_string(),
                remaining: json!({}),
            });
        }
        Ok(AccessCheckResult {
            allowed: true,
            reason: "OK".to_string(),
            remaining: json!({}),
        })
    }

    pub async fn invoke_gateway(
        &self,
        raw_api_key: &str,
        input: GatewayInvokeInput,
    ) -> AppLicenseResult<GatewayCallResult> {
        let request_id = input
            .request_id
            .clone()
            .unwrap_or_else(|| Uuid::now_v7().to_string());
        let (key_id, buyer_id, grant_id) = self.lookup_api_key(raw_api_key).await?;
        let entry = self
            .load_gateway_entry(grant_id, &input.endpoint_key, &input.method)
            .await?;
        let idempotency_key = input
            .idempotency_key
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned);
        let query_hash = (!input.query.is_null())
            .then(|| hash_json_value(&input.query))
            .map(Some)
            .unwrap_or(None);
        let body_hash = (!input.body.is_null())
            .then(|| hash_json_value(&input.body))
            .map(Some)
            .unwrap_or(None);
        let gateway_request_id = Uuid::now_v7();
        let method_upper = input.method.to_ascii_uppercase();
        let request_causation = parse_uuid_opt(&request_id);

        let mut initial_tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppLicenseError::Internal)?;
        sqlx::query(
            r#"INSERT INTO api_gateway_requests (
                 id, request_id, idempotency_key, api_key_id, grant_id, entitlement_id, endpoint_id,
                 buyer_id, seller_id, asset_id, asset_version_id, provider_mode, method, path,
                 query_hash, body_hash, request_ip, user_agent, status, charge_policy,
                 charged, charge_units, created_at
               ) VALUES (
                 $1,$2,$3,$4,$5,$6,$7,
                 $8,$9,$10,$11,$12,$13,$14,
                 $15,$16,$17::inet,$18,'accepted',$19,
                 false,0,NOW()
               )"#,
        )
        .bind(gateway_request_id)
        .bind(&request_id)
        .bind(idempotency_key.as_deref())
        .bind(key_id)
        .bind(grant_id)
        .bind(entry.entitlement_id)
        .bind(entry.endpoint_id)
        .bind(buyer_id)
        .bind(entry.seller_id)
        .bind(entry.asset_id)
        .bind(entry.asset_version_id)
        .bind(&entry.provider_mode)
        .bind(&method_upper)
        .bind(&entry.public_path)
        .bind(query_hash.as_deref())
        .bind(body_hash.as_deref())
        .bind(input.request_ip.as_deref())
        .bind(input.user_agent.as_deref())
        .bind(&entry.charge_policy)
        .execute(&mut *initial_tx)
        .await
        .map_err(map_sqlx_error)?;
        self.insert_outbox_in_tx(
            &mut initial_tx,
            "api.request.accepted.v1",
            "api_gateway_request",
            Some(gateway_request_id),
            Some(buyer_id),
            Some(request_id.as_str()),
            request_causation,
            json!({
                "gateway_request_id": gateway_request_id,
                "request_id": request_id,
                "grant_id": grant_id,
                "entitlement_id": entry.entitlement_id,
                "endpoint_id": entry.endpoint_id,
                "provider_mode": entry.provider_mode
            }),
        )
        .await?;
        initial_tx
            .commit()
            .await
            .map_err(|_| AppLicenseError::Internal)?;

        if let Err(err) = self
            .enforce_gateway_prechecks(&entry, input.request_ip.as_deref())
            .await
        {
            let (deny_reason, http_status) = match &err {
                AppLicenseError::Forbidden => ("forbidden", 403_i32),
                AppLicenseError::Conflict(msg) if msg.contains("rate limited") => {
                    ("rate_limited", 429_i32)
                }
                AppLicenseError::Conflict(_) => ("conflict", 409_i32),
                AppLicenseError::Unprocessable(_) => ("unprocessable", 422_i32),
                _ => ("denied", 403_i32),
            };
            let mut deny_tx = self
                .pool
                .begin()
                .await
                .map_err(|_| AppLicenseError::Internal)?;
            sqlx::query(
                "UPDATE api_gateway_requests SET status='denied', deny_reason=$2, failure_code=$3, failure_message=$4, completed_at=NOW() WHERE id=$1",
            )
            .bind(gateway_request_id)
            .bind(deny_reason)
            .bind(deny_reason)
            .bind(err.to_string())
            .execute(&mut *deny_tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            sqlx::query(
                r#"INSERT INTO api_call_access_logs (
                     id, gateway_request_id, request_id, grant_id, entitlement_id, endpoint_id, api_key_id,
                     buyer_id, seller_id, asset_id, provider_mode, method, path, request_ip, user_agent,
                     status, http_status, deny_reason, charged, charge_units, latency_ms, failure_code,
                     failure_message, created_at, completed_at
                   ) VALUES (
                     $1,$2,$3,$4,$5,$6,$7,
                     $8,$9,$10,$11,$12,$13,$14::inet,$15,
                     'denied',$16,$17,false,0,0,$18,
                     $19,NOW(),NOW()
                   )"#,
            )
            .bind(Uuid::now_v7())
            .bind(gateway_request_id)
            .bind(&request_id)
            .bind(grant_id)
            .bind(entry.entitlement_id)
            .bind(entry.endpoint_id)
            .bind(key_id)
            .bind(buyer_id)
            .bind(entry.seller_id)
            .bind(entry.asset_id)
            .bind(&entry.provider_mode)
            .bind(&method_upper)
            .bind(&entry.public_path)
            .bind(input.request_ip.as_deref())
            .bind(input.user_agent.as_deref())
            .bind(http_status)
            .bind(deny_reason)
            .bind(deny_reason)
            .bind(err.to_string())
            .execute(&mut *deny_tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            self.insert_outbox_in_tx(
                &mut deny_tx,
                "api.request.denied.v1",
                "api_gateway_request",
                Some(gateway_request_id),
                Some(buyer_id),
                Some(request_id.as_str()),
                request_causation,
                json!({
                    "gateway_request_id": gateway_request_id,
                    "request_id": request_id,
                    "grant_id": grant_id,
                    "entitlement_id": entry.entitlement_id,
                    "endpoint_id": entry.endpoint_id,
                    "deny_reason": deny_reason
                }),
            )
            .await?;
            deny_tx
                .commit()
                .await
                .map_err(|_| AppLicenseError::Internal)?;
            return Err(err);
        }

        let call_started_at = std::time::Instant::now();
        let usage_units = 1i64;
        let mut reserve_tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppLicenseError::Internal)?;
        let reservation_request_id = format!("api:{request_id}");
        let reservation_id: Uuid = match self
            .reserve_quota_in_tx(
                &mut reserve_tx,
                grant_id,
                "api",
                entry.entitlement_id,
                "api_call",
                &reservation_request_id,
            )
            .await?
        {
            Some(id) => id,
            None => {
                sqlx::query(
                    "UPDATE api_gateway_requests SET status='denied', deny_reason='quota_exhausted', failure_code='quota_exhausted', completed_at=NOW() WHERE id=$1",
                )
                .bind(gateway_request_id)
                .execute(&mut *reserve_tx)
                .await
                .map_err(|_| AppLicenseError::Internal)?;
                sqlx::query(
                    r#"INSERT INTO api_call_access_logs (
                         id, gateway_request_id, request_id, grant_id, entitlement_id, endpoint_id, api_key_id,
                         buyer_id, seller_id, asset_id, provider_mode, method, path, request_ip, user_agent,
                         status, http_status, deny_reason, charged, charge_units, latency_ms, failure_code,
                         failure_message, created_at, completed_at
                       ) VALUES (
                         $1,$2,$3,$4,$5,$6,$7,
                         $8,$9,$10,$11,$12,$13,$14::inet,$15,
                         'denied',429,'quota_exhausted',false,0,0,'quota_exhausted',
                         'api quota exhausted',NOW(),NOW()
                       )"#,
                )
                .bind(Uuid::now_v7())
                .bind(gateway_request_id)
                .bind(&request_id)
                .bind(grant_id)
                .bind(entry.entitlement_id)
                .bind(entry.endpoint_id)
                .bind(key_id)
                .bind(buyer_id)
                .bind(entry.seller_id)
                .bind(entry.asset_id)
                .bind(&entry.provider_mode)
                .bind(&method_upper)
                .bind(&entry.public_path)
                .bind(input.request_ip.as_deref())
                .bind(input.user_agent.as_deref())
                .execute(&mut *reserve_tx)
                .await
                .map_err(|_| AppLicenseError::Internal)?;
                self.insert_outbox_in_tx(
                    &mut reserve_tx,
                    "quota.exhausted.v1",
                    "api_entitlement",
                    Some(entry.entitlement_id),
                    Some(buyer_id),
                    Some(request_id.as_str()),
                    request_causation,
                    json!({
                        "gateway_request_id": gateway_request_id,
                        "grant_id": grant_id,
                        "entitlement_id": entry.entitlement_id,
                        "endpoint_id": entry.endpoint_id
                    }),
                )
                .await?;
                self.insert_outbox_in_tx(
                    &mut reserve_tx,
                    "api.request.denied.v1",
                    "api_gateway_request",
                    Some(gateway_request_id),
                    Some(buyer_id),
                    Some(request_id.as_str()),
                    request_causation,
                    json!({
                        "gateway_request_id": gateway_request_id,
                        "request_id": request_id,
                        "grant_id": grant_id,
                        "entitlement_id": entry.entitlement_id,
                        "endpoint_id": entry.endpoint_id,
                        "deny_reason": "quota_exhausted"
                    }),
                )
                .await?;
                reserve_tx
                    .commit()
                    .await
                    .map_err(|_| AppLicenseError::Internal)?;
                return Err(AppLicenseError::Unprocessable(
                    "api quota exhausted".to_string(),
                ));
            }
        };

        sqlx::query(
            "UPDATE api_gateway_requests SET status='quota_reserved', quota_reservation_id=$2 WHERE id=$1",
        )
        .bind(gateway_request_id)
        .bind(reservation_id)
        .execute(&mut *reserve_tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;
        self.insert_outbox_in_tx(
            &mut reserve_tx,
            "quota.reserved.v1",
            "quota_reservation",
            Some(reservation_id),
            Some(buyer_id),
            Some(request_id.as_str()),
            request_causation,
            json!({
                "quota_reservation_id": reservation_id,
                "gateway_request_id": gateway_request_id,
                "grant_id": grant_id,
                "entitlement_id": entry.entitlement_id,
                "endpoint_id": entry.endpoint_id,
                "quota_key": "api_call",
                "units": 1
            }),
        )
        .await?;
        self.insert_outbox_in_tx(
            &mut reserve_tx,
            "api.call.started.v1",
            "api_gateway_request",
            Some(gateway_request_id),
            Some(buyer_id),
            Some(request_id.as_str()),
            request_causation,
            json!({
                "gateway_request_id": gateway_request_id,
                "request_id": request_id,
                "grant_id": grant_id,
                "entitlement_id": entry.entitlement_id,
                "endpoint_id": entry.endpoint_id,
                "provider_mode": entry.provider_mode
            }),
        )
        .await?;
        reserve_tx
            .commit()
            .await
            .map_err(|_| AppLicenseError::Internal)?;

        let invoke_result = if entry.provider_mode == "hosted" {
            self.invoke_hosted_query(&entry, &input, &request_id).await
        } else {
            self.invoke_proxy_provider(&entry, &input, &request_id)
                .await
        };

        let mut failure_code: Option<String> = None;
        let mut failure_message: Option<String> = None;
        let mut deny_reason: Option<String> = None;
        let mut provider_http_status: Option<i32> = None;

        let (status_code, response_body, response_content_type, provider_responded) =
            match invoke_result {
                Ok((code, body, content_type, provider_responded)) => {
                    provider_http_status = Some(i32::from(code));
                    (code, body, content_type, provider_responded)
                }
                Err(err) => {
                    let msg = err.to_string();
                    failure_code = Some(msg.clone());
                    failure_message = Some(msg.clone());
                    (
                        502,
                        json!({"error": msg}),
                        "application/json".to_string(),
                        false,
                    )
                }
            };

        let charged = match entry.charge_policy.as_str() {
            "on_request_accepted" => true,
            "on_provider_response" => provider_responded,
            _ => (200..300).contains(&status_code),
        };

        // Current quota finalization policy is single-side confirmation.
        // Dual-end confirmation remains intentionally disabled unless product policy enables it.
        let rows_returned = response_body
            .get("data")
            .and_then(|v| v.as_array())
            .map(|a| i64::try_from(a.len()).unwrap_or(0));
        let bytes_returned =
            i64::try_from(serde_json::to_vec(&response_body).unwrap_or_default().len())
                .unwrap_or(0);
        let latency_ms = i64::try_from(call_started_at.elapsed().as_millis()).unwrap_or(0);
        let status_text = if charged { "completed" } else { "failed" };

        let mut finalize_tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppLicenseError::Internal)?;
        if charged {
            self.confirm_quota_in_tx(&mut finalize_tx, reservation_id)
                .await?;
            self.insert_outbox_in_tx(
                &mut finalize_tx,
                "quota.confirmed.v1",
                "quota_reservation",
                Some(reservation_id),
                Some(buyer_id),
                Some(request_id.as_str()),
                request_causation,
                json!({
                    "quota_reservation_id": reservation_id,
                    "gateway_request_id": gateway_request_id,
                    "grant_id": grant_id,
                    "entitlement_id": entry.entitlement_id,
                    "endpoint_id": entry.endpoint_id,
                    "quota_key": "api_call",
                    "units": usage_units
                }),
            )
            .await?;
        } else {
            let release_reason = if failure_code.is_some() {
                "upstream_failed"
            } else {
                "not_chargeable"
            };
            self.release_quota_in_tx(&mut finalize_tx, reservation_id, release_reason)
                .await?;
            self.insert_outbox_in_tx(
                &mut finalize_tx,
                "quota.released.v1",
                "quota_reservation",
                Some(reservation_id),
                Some(buyer_id),
                Some(request_id.as_str()),
                request_causation,
                json!({
                    "quota_reservation_id": reservation_id,
                    "gateway_request_id": gateway_request_id,
                    "grant_id": grant_id,
                    "entitlement_id": entry.entitlement_id,
                    "endpoint_id": entry.endpoint_id,
                    "quota_key": "api_call",
                    "units": usage_units,
                    "reason": release_reason
                }),
            )
            .await?;
            if failure_code.is_none() {
                deny_reason = Some("not_chargeable".to_string());
            }
        }

        sqlx::query(
            r#"INSERT INTO api_call_access_logs (
                 id, gateway_request_id, request_id, grant_id, entitlement_id, endpoint_id, api_key_id,
                 buyer_id, seller_id, asset_id, provider_mode, method, path, request_ip, user_agent,
                 status, http_status, provider_http_status, provider_latency_ms, deny_reason,
                 charged, charge_units, rows_returned, bytes_returned, latency_ms, failure_code,
                 failure_message, created_at, completed_at
               ) VALUES (
                 $1,$2,$3,$4,$5,$6,$7,
                 $8,$9,$10,$11,$12,$13,$14::inet,$15,
                 $16,$17,$18,$19,$20,
                 $21,$22,$23,$24,$25,$26,
                 $27,NOW(),NOW()
               )"#,
        )
        .bind(Uuid::now_v7())
        .bind(gateway_request_id)
        .bind(&request_id)
        .bind(grant_id)
        .bind(entry.entitlement_id)
        .bind(entry.endpoint_id)
        .bind(key_id)
        .bind(buyer_id)
        .bind(entry.seller_id)
        .bind(entry.asset_id)
        .bind(&entry.provider_mode)
        .bind(&method_upper)
        .bind(&entry.public_path)
        .bind(input.request_ip.as_deref())
        .bind(input.user_agent.as_deref())
        .bind(status_text)
        .bind(i32::from(status_code))
        .bind(provider_http_status)
        .bind(Some(latency_ms))
        .bind(deny_reason.as_deref())
        .bind(charged)
        .bind(if charged { usage_units } else { 0 })
        .bind(rows_returned)
        .bind(Some(bytes_returned))
        .bind(latency_ms)
        .bind(failure_code.as_deref())
        .bind(failure_message.as_deref())
        .execute(&mut *finalize_tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        let final_status = if failure_code.is_some() {
            "failed"
        } else {
            "completed"
        };
        sqlx::query(
            "UPDATE api_gateway_requests SET status=$2, charged=$3, charge_units=$4, deny_reason=$5, failure_code=$6, failure_message=$7, completed_at=NOW() WHERE id=$1",
        )
        .bind(gateway_request_id)
        .bind(final_status)
        .bind(charged)
        .bind(if charged { usage_units } else { 0 })
        .bind(deny_reason.as_deref())
        .bind(failure_code.as_deref())
        .bind(failure_message.as_deref())
        .execute(&mut *finalize_tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        if charged {
            sqlx::query("UPDATE api_access_keys SET last_used_at=NOW() WHERE id=$1")
                .bind(key_id)
                .execute(&mut *finalize_tx)
                .await
                .map_err(|_| AppLicenseError::Internal)?;
            self.insert_usage_event_in_tx(
                &mut finalize_tx,
                "api.call.completed",
                "api_entitlement",
                entry.entitlement_id,
                Some(buyer_id),
                Some(entry.seller_id),
                Some(entry.asset_id),
                Some(grant_id),
                "api_call",
                1,
                "gateway.api",
                Some(request_id.clone()),
                json!({
                  "endpoint_id": entry.endpoint_id,
                  "endpoint_key": entry.endpoint_key,
                  "provider_mode": entry.provider_mode,
                  "rows_returned": rows_returned,
                  "bytes_returned": bytes_returned,
                  "latency_ms": latency_ms
                }),
            )
            .await?;
        }
        self.insert_outbox_in_tx(
            &mut finalize_tx,
            if failure_code.is_some() || !charged {
                "api.call.failed.v1"
            } else {
                "api.call.completed.v1"
            },
            "api_gateway_request",
            Some(gateway_request_id),
            Some(buyer_id),
            Some(request_id.as_str()),
            request_causation,
            json!({
                "gateway_request_id": gateway_request_id,
                "request_id": request_id,
                "grant_id": grant_id,
                "entitlement_id": entry.entitlement_id,
                "endpoint_id": entry.endpoint_id,
                "provider_mode": entry.provider_mode,
                "status_code": status_code,
                "charged": charged,
                "rows_returned": rows_returned,
                "bytes_returned": bytes_returned,
                "latency_ms": latency_ms,
                "failure_code": failure_code,
                "failure_message": failure_message
            }),
        )
        .await?;
        finalize_tx
            .commit()
            .await
            .map_err(|_| AppLicenseError::Internal)?;

        Ok(GatewayCallResult {
            request_id,
            status_code,
            body: response_body,
            content_type: response_content_type,
        })
    }

    async fn lookup_api_key(&self, raw_api_key: &str) -> AppLicenseResult<(Uuid, Uuid, Uuid)> {
        let key_hash = self.hash_token(raw_api_key)?;
        let cache_key = self.api_key_auth_cache_key_by_hash(&key_hash);
        if let Some(redis) = &self.redis
            && let Ok(Some(cached)) = redis.get_json::<ApiKeyAuthCacheEntry>(&cache_key).await
        {
            if self.is_api_key_cache_entry_valid(redis, &cached).await {
                return Ok((cached.key_id, cached.buyer_id, cached.grant_id));
            }
            let _ = redis.del(&cache_key).await;
        }

        let prefix = raw_api_key
            .split('.')
            .next()
            .ok_or(AppLicenseError::Unauthorized)?
            .to_string();
        let rows = ents::api_access_keys::Entity::find()
            .filter(ents::api_access_keys::Column::KeyPrefix.eq(prefix.clone()))
            .order_by_desc(ents::api_access_keys::Column::CreatedAt)
            .all(&self.orm)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
        let now = OffsetDateTime::now_utc();
        for row in rows {
            let stored_hash = row.key_hash.clone();
            let expires_at = row.expires_at;
            if row.status != "active" {
                continue;
            }
            if expires_at.is_some_and(|v| now >= v) {
                continue;
            }
            if stored_hash
                .as_bytes()
                .ct_eq(key_hash.as_bytes())
                .unwrap_u8()
                == 1
            {
                let id = row.id;
                let grant_id = row.grant_id;
                let buyer_id = row.buyer_id;
                let grant = ents::access_grants::Entity::find_by_id(grant_id)
                    .one(&self.orm)
                    .await
                    .map_err(|_| AppLicenseError::Internal)?
                    .ok_or(AppLicenseError::Unauthorized)?;
                let license_id = grant.license_id;
                if let Some(redis) = &self.redis {
                    let license_revocation_version = self
                        .read_cache_version(redis, &self.revocation_version_key(license_id))
                        .await;
                    let grant_revocation_version = self
                        .read_cache_version(redis, &self.grant_revocation_version_key(grant_id))
                        .await;
                    let api_key_revocation_version = self
                        .read_cache_version(redis, &self.api_access_key_revocation_version_key(id))
                        .await;
                    let cache = ApiKeyAuthCacheEntry {
                        key_id: id,
                        buyer_id,
                        grant_id,
                        license_id,
                        expires_at,
                        license_revocation_version,
                        grant_revocation_version,
                        api_key_revocation_version,
                    };
                    let _ = redis
                        .set_json_ex(&cache_key, &cache, Duration::from_secs(30))
                        .await;
                    let _ = redis
                        .set_string_ex(
                            &self.gateway_api_key_prefix_cache_key(&prefix),
                            &id.to_string(),
                            Duration::from_secs(300),
                        )
                        .await;
                }
                return Ok((id, buyer_id, grant_id));
            }
        }
        Err(AppLicenseError::Unauthorized)
    }

    async fn load_gateway_entry(
        &self,
        grant_id: Uuid,
        endpoint_key: &str,
        method: &str,
    ) -> AppLicenseResult<GatewayEntry> {
        let row = sqlx::query(
            r#"SELECT
                  e.id AS entitlement_id,
                  e.endpoint_id,
                  e.provider_mode,
                  e.rate_limit_per_minute,
                  e.rate_limit_per_hour,
                  e.max_rows_per_call,
                  e.max_response_bytes,
                  e.timeout_ms,
                  e.charge_policy,
                  e.allowed_ip_cidrs,
                  e.status AS entitlement_status,
                  s.endpoint_key,
                  s.public_path,
                  s.method,
                  s.provider_mode AS endpoint_provider_mode,
                  s.status AS endpoint_status,
                  c.base_url,
                  c.auth_type,
                  c.encrypted_credentials,
                  c.status AS connection_status,
                  ht.id AS hosted_template_id,
                  ht.sql_template AS hosted_sql_template,
                  ht.clickhouse_database AS hosted_database,
                  ht.clickhouse_view AS hosted_view,
                  ht.parameter_schema AS hosted_parameter_schema,
                  ht.response_schema AS hosted_response_schema,
                  ht.max_rows AS hosted_max_rows,
                  ht.max_response_bytes AS hosted_max_response_bytes,
                  ht.max_execution_time_ms AS hosted_max_execution_time_ms,
                  pp.id AS proxy_policy_id,
                  pp.policy_version AS proxy_policy_version,
                  pp.upstream_method,
                  pp.upstream_path AS policy_upstream_path,
                  pp.request_schema AS proxy_request_schema,
                  pp.response_schema AS proxy_response_schema,
                  pp.allowed_query_params,
                  pp.allowed_request_headers,
                  pp.blocked_request_headers,
                  pp.timeout_ms AS proxy_timeout_ms,
                  pp.max_request_bytes,
                  pp.max_response_bytes AS proxy_max_response_bytes,
                  pp.retry_policy,
                  pp.circuit_breaker_policy,
                  g.seller_id,
                  g.asset_id,
                  g.asset_version_id,
                  g.status::text AS grant_status,
                  l.status::text AS license_status
               FROM api_entitlements e
               JOIN api_endpoint_specs s ON s.id = e.endpoint_id
               JOIN api_provider_connections c ON c.id = s.provider_connection_id
               JOIN access_grants g ON g.id = e.grant_id
               JOIN licenses l ON l.id = g.license_id
               LEFT JOIN LATERAL (
                 SELECT
                   t.id,
                   t.template_version,
                   t.sql_template,
                   t.clickhouse_database,
                   t.clickhouse_view,
                   t.parameter_schema,
                   t.response_schema,
                   t.max_rows,
                   t.max_response_bytes,
                   t.max_execution_time_ms
                 FROM api_hosted_query_templates t
                 WHERE t.endpoint_id = s.id
                   AND t.status = 'active'
                 ORDER BY t.template_version DESC, t.updated_at DESC
                 LIMIT 1
               ) ht ON TRUE
               LEFT JOIN api_proxy_policies pp
                 ON pp.endpoint_id = s.id
                AND pp.status = 'active'
               WHERE e.grant_id = $1
                 AND s.endpoint_key = $2
                 AND s.method = $3
               LIMIT 1"#,
        )
        .bind(grant_id)
        .bind(endpoint_key)
        .bind(method.to_ascii_uppercase())
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?
        .ok_or(AppLicenseError::NotFound)?;

        let entitlement_status: String = row
            .try_get("entitlement_status")
            .map_err(|_| AppLicenseError::Internal)?;
        let endpoint_status: String = row
            .try_get("endpoint_status")
            .map_err(|_| AppLicenseError::Internal)?;
        let connection_status: String = row
            .try_get("connection_status")
            .map_err(|_| AppLicenseError::Internal)?;
        let grant_status: String = row
            .try_get("grant_status")
            .map_err(|_| AppLicenseError::Internal)?;
        let license_status: String = row
            .try_get("license_status")
            .map_err(|_| AppLicenseError::Internal)?;
        if entitlement_status != "active"
            || endpoint_status != "active"
            || connection_status != "active"
            || grant_status != "active"
            || license_status != "active"
        {
            return Err(AppLicenseError::Forbidden);
        }

        let provider_mode: String = row
            .try_get("provider_mode")
            .map_err(|_| AppLicenseError::Internal)?;
        let hosted_template_id: Option<Uuid> = row
            .try_get("hosted_template_id")
            .map_err(|_| AppLicenseError::Internal)?;
        let proxy_policy_id: Option<Uuid> = row
            .try_get("proxy_policy_id")
            .map_err(|_| AppLicenseError::Internal)?;
        let proxy_policy_version: Option<i32> = row
            .try_get("proxy_policy_version")
            .map_err(|_| AppLicenseError::Internal)?;
        if provider_mode == "hosted" && hosted_template_id.is_none() {
            return Err(AppLicenseError::Unprocessable(
                "hosted template is not active".to_string(),
            ));
        }
        if provider_mode == "proxy" && proxy_policy_id.is_none() {
            return Err(AppLicenseError::Unprocessable(
                "proxy policy is not active".to_string(),
            ));
        }

        let request_schema = if provider_mode == "hosted" {
            row.try_get("hosted_parameter_schema")
                .map_err(|_| AppLicenseError::Internal)?
        } else {
            row.try_get("proxy_request_schema")
                .map_err(|_| AppLicenseError::Internal)?
        };
        let response_schema = if provider_mode == "hosted" {
            row.try_get("hosted_response_schema")
                .map_err(|_| AppLicenseError::Internal)?
        } else {
            row.try_get("proxy_response_schema")
                .map_err(|_| AppLicenseError::Internal)?
        };

        let is_proxy_mode = provider_mode == "proxy";
        let entry = GatewayEntry {
            grant_id,
            entitlement_id: row
                .try_get("entitlement_id")
                .map_err(|_| AppLicenseError::Internal)?,
            endpoint_id: row
                .try_get("endpoint_id")
                .map_err(|_| AppLicenseError::Internal)?,
            endpoint_key: row
                .try_get("endpoint_key")
                .map_err(|_| AppLicenseError::Internal)?,
            provider_mode,
            charge_policy: row
                .try_get("charge_policy")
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
            public_path: row
                .try_get("public_path")
                .map_err(|_| AppLicenseError::Internal)?,
            method: row
                .try_get("method")
                .map_err(|_| AppLicenseError::Internal)?,
            request_schema,
            response_schema,
            hosted_query_template: row
                .try_get("hosted_sql_template")
                .map_err(|_| AppLicenseError::Internal)?,
            hosted_clickhouse_database: row
                .try_get("hosted_database")
                .map_err(|_| AppLicenseError::Internal)?,
            hosted_clickhouse_view: row
                .try_get("hosted_view")
                .map_err(|_| AppLicenseError::Internal)?,
            base_url: row
                .try_get("base_url")
                .map_err(|_| AppLicenseError::Internal)?,
            proxy_policy_version,
            upstream_path: row
                .try_get("policy_upstream_path")
                .map_err(|_| AppLicenseError::Internal)?,
            upstream_method: row
                .try_get("upstream_method")
                .map_err(|_| AppLicenseError::Internal)?,
            allowed_query_params: row
                .try_get("allowed_query_params")
                .map_err(|_| AppLicenseError::Internal)?,
            allowed_request_headers: row
                .try_get("allowed_request_headers")
                .map_err(|_| AppLicenseError::Internal)?,
            blocked_request_headers: row
                .try_get("blocked_request_headers")
                .map_err(|_| AppLicenseError::Internal)?,
            max_request_bytes: row
                .try_get("max_request_bytes")
                .map_err(|_| AppLicenseError::Internal)?,
            retry_policy: row
                .try_get("retry_policy")
                .map_err(|_| AppLicenseError::Internal)?,
            circuit_breaker_policy: row
                .try_get("circuit_breaker_policy")
                .map_err(|_| AppLicenseError::Internal)?,
            auth_type: row
                .try_get("auth_type")
                .map_err(|_| AppLicenseError::Internal)?,
            encrypted_credentials: row
                .try_get("encrypted_credentials")
                .map_err(|_| AppLicenseError::Internal)?,
            timeout_ms: if is_proxy_mode {
                row.try_get("proxy_timeout_ms")
                    .map_err(|_| AppLicenseError::Internal)?
            } else {
                row.try_get("hosted_max_execution_time_ms")
                    .map_err(|_| AppLicenseError::Internal)?
            },
            rate_limit_per_minute: row
                .try_get("rate_limit_per_minute")
                .map_err(|_| AppLicenseError::Internal)?,
            rate_limit_per_hour: row
                .try_get("rate_limit_per_hour")
                .map_err(|_| AppLicenseError::Internal)?,
            max_rows_per_call: row
                .try_get::<Option<i32>, _>("max_rows_per_call")
                .map_err(|_| AppLicenseError::Internal)?
                .or_else(|| {
                    row.try_get::<Option<i32>, _>("hosted_max_rows")
                        .ok()
                        .flatten()
                }),
            max_response_bytes: if is_proxy_mode {
                row.try_get("proxy_max_response_bytes")
                    .map_err(|_| AppLicenseError::Internal)?
            } else {
                row.try_get::<Option<i64>, _>("hosted_max_response_bytes")
                    .map_err(|_| AppLicenseError::Internal)?
            },
            allowed_ip_cidrs: row
                .try_get("allowed_ip_cidrs")
                .map_err(|_| AppLicenseError::Internal)?,
        };

        if let Some(redis) = &self.redis {
            let _ = redis
                .set_string_ex(
                    &self.gateway_endpoint_cache_key(&entry.endpoint_key, &entry.method),
                    &entry.endpoint_id.to_string(),
                    Duration::from_secs(60),
                )
                .await;
        }

        Ok(entry)
    }

    async fn enforce_gateway_prechecks(
        &self,
        entry: &GatewayEntry,
        request_ip: Option<&str>,
    ) -> AppLicenseResult<()> {
        if let Some(c) = &entry.allowed_ip_cidrs
            && !c.is_empty()
            && !ip_allowed(request_ip, c)
        {
            return Err(AppLicenseError::Forbidden);
        }
        if let Some(limit) = entry.rate_limit_per_minute
            && limit > 0
        {
            let key = format!(
                "hermes:{}:rl:api:{}:{}:m:{}",
                self.env,
                entry.grant_id,
                entry.endpoint_id,
                current_window_string("%Y%m%d%H%M")
            );
            let current = self
                .redis_incr_with_ttl(&key, Duration::from_secs(60))
                .await?;
            if current > i64::from(limit) {
                return Err(AppLicenseError::Conflict(
                    "rate limited by minute".to_string(),
                ));
            }
        }
        if let Some(limit) = entry.rate_limit_per_hour
            && limit > 0
        {
            let key = format!(
                "hermes:{}:rl:api:{}:{}:h:{}",
                self.env,
                entry.grant_id,
                entry.endpoint_id,
                current_window_string("%Y%m%d%H")
            );
            let current = self
                .redis_incr_with_ttl(&key, Duration::from_secs(3600))
                .await?;
            if current > i64::from(limit) {
                return Err(AppLicenseError::Conflict(
                    "rate limited by hour".to_string(),
                ));
            }
        }
        Ok(())
    }

    async fn reserve_quota_in_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        grant_id: Uuid,
        entitlement_type: &str,
        entitlement_id: Uuid,
        quota_key: &str,
        request_id: &str,
    ) -> AppLicenseResult<Option<Uuid>> {
        let quota = sqlx::query(
            r#"SELECT id, limit_value, used_value, reserved_value
               FROM access_grant_quotas
               WHERE grant_id=$1 AND quota_key=$2
               LIMIT 1
               FOR UPDATE"#,
        )
        .bind(grant_id)
        .bind(quota_key)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?
        .ok_or_else(|| {
            AppLicenseError::Unprocessable(format!("quota {quota_key} not configured for grant"))
        })?;

        let limit_value: Option<i64> = quota
            .try_get("limit_value")
            .map_err(|_| AppLicenseError::Internal)?;
        let used_value: i64 = quota
            .try_get("used_value")
            .map_err(|_| AppLicenseError::Internal)?;
        let reserved_value: i64 = quota
            .try_get("reserved_value")
            .map_err(|_| AppLicenseError::Internal)?;
        let units = 1_i64;
        if let Some(limit) = limit_value
            && used_value
                .saturating_add(reserved_value)
                .saturating_add(units)
                > limit
        {
            return Ok(None);
        }

        sqlx::query(
            "UPDATE access_grant_quotas SET reserved_value = reserved_value + $3, updated_at=NOW() WHERE grant_id=$1 AND quota_key=$2",
        )
        .bind(grant_id)
        .bind(quota_key)
        .bind(units)
        .execute(&mut **tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        let reservation_id = Uuid::now_v7();
        sqlx::query(
            r#"INSERT INTO quota_reservations (
                 id, grant_id, entitlement_type, entitlement_id, quota_key, units, status,
                 reason, request_id, reserved_at, expires_at, created_at, updated_at
               ) VALUES (
                 $1, $2, $3, $4, $5, $6, 'reserved',
                 NULL, $7, NOW(), NOW() + INTERVAL '5 minutes', NOW(), NOW()
               )"#,
        )
        .bind(reservation_id)
        .bind(grant_id)
        .bind(entitlement_type)
        .bind(entitlement_id)
        .bind(quota_key)
        .bind(units)
        .bind(request_id)
        .execute(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
        Ok(Some(reservation_id))
    }

    async fn confirm_quota_in_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        reservation_id: Uuid,
    ) -> AppLicenseResult<()> {
        let reservation = sqlx::query(
            r#"UPDATE quota_reservations
               SET status='confirmed', confirmed_at=NOW(), finalized_at=NOW(), updated_at=NOW()
               WHERE id=$1 AND status='reserved'
               RETURNING grant_id, quota_key, units"#,
        )
        .bind(reservation_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;
        let Some(row) = reservation else {
            return Ok(());
        };
        let grant_id: Uuid = row
            .try_get("grant_id")
            .map_err(|_| AppLicenseError::Internal)?;
        let quota_key: String = row
            .try_get("quota_key")
            .map_err(|_| AppLicenseError::Internal)?;
        let units: i64 = row
            .try_get("units")
            .map_err(|_| AppLicenseError::Internal)?;
        sqlx::query(
            "UPDATE access_grant_quotas SET reserved_value = GREATEST(reserved_value - $3, 0), used_value = used_value + $3, updated_at=NOW() WHERE grant_id=$1 AND quota_key=$2",
        )
        .bind(grant_id)
        .bind(quota_key)
        .bind(units)
        .execute(&mut **tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;
        Ok(())
    }

    async fn release_quota_in_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        reservation_id: Uuid,
        reason: &str,
    ) -> AppLicenseResult<()> {
        let reservation = sqlx::query(
            r#"UPDATE quota_reservations
               SET status='released', released_at=NOW(), finalized_at=NOW(), reason=$2, updated_at=NOW()
               WHERE id=$1 AND status='reserved'
               RETURNING grant_id, quota_key, units, entitlement_type, entitlement_id"#,
        )
        .bind(reservation_id)
        .bind(reason)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;
        let Some(row) = reservation else {
            return Ok(());
        };
        let grant_id: Uuid = row
            .try_get("grant_id")
            .map_err(|_| AppLicenseError::Internal)?;
        let quota_key: String = row
            .try_get("quota_key")
            .map_err(|_| AppLicenseError::Internal)?;
        let units: i64 = row
            .try_get("units")
            .map_err(|_| AppLicenseError::Internal)?;
        let entitlement_type: String = row
            .try_get("entitlement_type")
            .map_err(|_| AppLicenseError::Internal)?;
        let entitlement_id: Uuid = row
            .try_get("entitlement_id")
            .map_err(|_| AppLicenseError::Internal)?;
        sqlx::query(
            "UPDATE access_grant_quotas SET reserved_value = GREATEST(reserved_value - $3, 0), updated_at=NOW() WHERE grant_id=$1 AND quota_key=$2",
        )
        .bind(grant_id)
        .bind(quota_key)
        .bind(units)
        .execute(&mut **tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;
        self.release_quota_cache(&entitlement_type, grant_id, entitlement_id)
            .await;
        Ok(())
    }

    async fn release_quota_cache(
        &self,
        entitlement_type: &str,
        grant_id: Uuid,
        entitlement_id: Uuid,
    ) {
        let Some(redis) = &self.redis else {
            return;
        };
        let key = if entitlement_type == "api" {
            match sqlx::query_scalar::<_, Option<Uuid>>(
                "SELECT endpoint_id FROM api_entitlements WHERE id=$1 LIMIT 1",
            )
            .bind(entitlement_id)
            .fetch_optional(&self.pool)
            .await
            {
                Ok(Some(Some(endpoint_id))) => {
                    format!(
                        "hermes:{}:quota:api_call:{}:{}",
                        self.env, grant_id, endpoint_id
                    )
                }
                _ => {
                    format!(
                        "hermes:{}:quota:api_call:{}:{}",
                        self.env, grant_id, entitlement_id
                    )
                }
            }
        } else {
            format!(
                "hermes:{}:quota:download:{}:{}",
                self.env, grant_id, entitlement_id
            )
        };
        if let Err(err) = redis.release_quota_floor_zero(&key).await {
            warn!(error = ?err, "quota cache release failed");
        }
    }

    async fn invoke_hosted_query(
        &self,
        entry: &GatewayEntry,
        input: &GatewayInvokeInput,
        request_id: &str,
    ) -> AppLicenseResult<(u16, Value, String, bool)> {
        let params = if input.method.eq_ignore_ascii_case("GET") {
            input.query.clone()
        } else {
            input.body.clone()
        };
        validate_json_schema(&entry.request_schema, &params)?;

        let mut sql = entry.hosted_query_template.clone().ok_or_else(|| {
            AppLicenseError::Unprocessable("hosted query template missing".to_string())
        })?;
        if let Some(view) = entry
            .hosted_clickhouse_view
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            && !sql.to_ascii_lowercase().contains(" from ")
        {
            sql = format!("SELECT * FROM {view} WHERE 1=1 AND ({sql})");
        }
        sql = render_sql_template(&sql, &params)?;
        if let Some(max_rows) = entry.max_rows_per_call.or(Some(1000))
            && max_rows > 0
        {
            let lowered = sql.to_ascii_lowercase();
            if !lowered.contains(" limit ") && !lowered.contains(" format ") {
                sql = format!("{sql} LIMIT {max_rows}");
            }
        }
        let timeout_ms = entry.timeout_ms.max(1000);
        let cfg = AppConfig::load().map_err(|_| AppLicenseError::Internal)?;
        let endpoint = cfg.lakehouse.clickhouse_url.trim_end_matches('/');
        let mut url = format!(
            "{endpoint}/?query={}&max_execution_time={}&max_result_rows={}&max_result_bytes={}",
            urlencoding::encode(&sql),
            timeout_ms / 1000,
            entry
                .max_rows_per_call
                .map(i64::from)
                .unwrap_or(cfg.gateway.max_rows_default),
            entry
                .max_response_bytes
                .unwrap_or(cfg.gateway.max_response_bytes_default)
        );
        if let Some(database) = entry
            .hosted_clickhouse_database
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            url.push_str("&database=");
            url.push_str(&urlencoding::encode(database));
        }
        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .map_err(|_| AppLicenseError::Internal)?;
        let mut req = client
            .get(url)
            .timeout(Duration::from_millis(timeout_ms as u64))
            .header("X-ClickHouse-Query-Id", request_id);
        let ch_user = cfg.lakehouse.clickhouse_user.trim();
        let ch_password_raw = cfg.lakehouse.clickhouse_password.expose_secret().trim();
        let ch_password_is_placeholder =
            ch_password_raw.starts_with("${") && ch_password_raw.ends_with('}');
        let ch_password = if ch_password_is_placeholder {
            std::env::var("CLICKHOUSE_PASSWORD")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .or_else(|| Some("clickhouse".to_string()))
        } else if ch_password_raw.is_empty() {
            None
        } else {
            Some(ch_password_raw.to_string())
        };
        if !ch_user.is_empty() {
            req = req.basic_auth(ch_user.to_string(), ch_password);
        }
        let resp = req.send().await.map_err(|_| AppLicenseError::Internal)?;
        let status = resp.status().as_u16();
        let text = resp.text().await.map_err(|_| AppLicenseError::Internal)?;
        if let Some(max_bytes) = entry.max_response_bytes
            && i64::try_from(text.len()).unwrap_or(i64::MAX) > max_bytes
        {
            return Err(AppLicenseError::Unprocessable(
                "hosted response too large".to_string(),
            ));
        }
        let body = serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!({"raw": text}));
        validate_json_schema(&entry.response_schema, &body)?;
        Ok((status, body, "application/json".to_string(), true))
    }

    async fn invoke_proxy_provider(
        &self,
        entry: &GatewayEntry,
        input: &GatewayInvokeInput,
        request_id: &str,
    ) -> AppLicenseResult<(u16, Value, String, bool)> {
        let body_or_query = if input.method.eq_ignore_ascii_case("GET") {
            input.query.clone()
        } else {
            input.body.clone()
        };
        validate_json_schema(&entry.request_schema, &body_or_query)?;
        let base = entry
            .base_url
            .clone()
            .ok_or_else(|| AppLicenseError::Unprocessable("proxy base_url missing".to_string()))?;
        let upstream_path = entry.upstream_path.clone().ok_or_else(|| {
            AppLicenseError::Unprocessable("proxy upstream_path missing".to_string())
        })?;
        let url = format!(
            "{}/{}",
            base.trim_end_matches('/'),
            upstream_path.trim_start_matches('/')
        );
        let method_raw = entry.upstream_method.as_deref().unwrap_or(&entry.method);
        let method = Method::from_str(method_raw).map_err(|_| AppLicenseError::Internal)?;
        let http_client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .map_err(|_| AppLicenseError::Internal)?;

        let retry_cfg = ProxyRetryPolicy::from_json(entry.retry_policy.as_ref());
        let circuit_cfg = ProxyCircuitBreakerPolicy::from_json(entry.circuit_breaker_policy.as_ref());
        let circuit_key = if circuit_cfg.enabled {
            Some(
                self.proxy_circuit_key(
                    entry.endpoint_id,
                    entry.proxy_policy_version.unwrap_or(1),
                ),
            )
        } else {
            None
        };

        if let (Some(redis), Some(key)) = (&self.redis, circuit_key.as_ref())
            && circuit_cfg.enabled
        {
            let is_open = redis
                .get_string(key)
                .await
                .map_err(|_| AppLicenseError::Internal)?
                .is_some();
            if is_open {
                return Err(AppLicenseError::Conflict(
                    "proxy circuit breaker is open".to_string(),
                ));
            }
        }

        let mut query_pairs: Vec<(String, String)> = Vec::new();
        let mut encoded_body: Option<Vec<u8>> = None;
        if method_raw.eq_ignore_ascii_case("GET") {
            if let Some(map) = body_or_query.as_object() {
                let allowlist = entry.allowed_query_params.as_ref().and_then(|list| {
                    if list.is_empty() {
                        None
                    } else {
                        Some(
                            list.iter()
                                .map(|v| v.trim().to_ascii_lowercase())
                                .collect::<std::collections::HashSet<_>>(),
                        )
                    }
                });
                query_pairs = Vec::with_capacity(map.len());
                for (k, v) in map {
                    if let Some(allow) = &allowlist
                        && !allow.contains(&k.to_ascii_lowercase())
                    {
                        continue;
                    }
                    query_pairs.push((k.to_string(), json_value_to_string(v)));
                }
            }
        } else {
            let encoded =
                serde_json::to_vec(&body_or_query).map_err(|_| AppLicenseError::Internal)?;
            if let Some(max_bytes) = entry.max_request_bytes
                && i64::try_from(encoded.len()).unwrap_or(i64::MAX) > max_bytes
            {
                return Err(AppLicenseError::Unprocessable(
                    "proxy request body too large".to_string(),
                ));
            }
            encoded_body = Some(encoded);
        }

        let mut blocked_headers: std::collections::HashSet<String> = [
            "host",
            "authorization",
            "proxy-authorization",
            "x-forwarded-for",
            "x-real-ip",
            "x-hermes-internal",
            "x-api-key",
        ]
        .iter()
        .map(|v| v.to_string())
        .collect();
        if let Some(blocked) = &entry.blocked_request_headers {
            for h in blocked {
                blocked_headers.insert(h.trim().to_ascii_lowercase());
            }
        }
        let allowed_headers = entry.allowed_request_headers.as_ref().and_then(|list| {
            if list.is_empty() {
                None
            } else {
                Some(
                    list.iter()
                        .map(|v| v.trim().to_ascii_lowercase())
                        .collect::<std::collections::HashSet<_>>(),
                )
            }
        });
        let mut proxy_headers = HeaderMap::new();
        for (name_raw, value_raw) in &input.request_headers {
            let lowered = name_raw.trim().to_ascii_lowercase();
            if blocked_headers.contains(&lowered) {
                continue;
            }
            if let Some(allow) = &allowed_headers
                && !allow.contains(&lowered)
            {
                continue;
            }
            if let (Ok(name), Ok(value)) = (
                HeaderName::from_bytes(lowered.as_bytes()),
                HeaderValue::from_str(value_raw),
            ) {
                proxy_headers.append(name, value);
            }
        }
        let auth = if let Some(creds) = &entry.encrypted_credentials {
            Some(decrypt_provider_credentials(&self.config.token.pepper, creds)?)
        } else {
            None
        };

        let attempts = retry_cfg.max_attempts.max(1);
        let method_for_retry = method.clone();
        let can_retry_method = method_for_retry == Method::GET || retry_cfg.retry_non_idempotent;
        let mut last_err: Option<String> = None;

        for attempt in 1..=attempts {
            let mut req = http_client
                .request(method.clone(), &url)
                .timeout(Duration::from_millis(entry.timeout_ms.max(1000) as u64));

            if method_raw.eq_ignore_ascii_case("GET") {
                if !query_pairs.is_empty() {
                    req = req.query(&query_pairs);
                }
            } else if let Some(body) = &encoded_body {
                req = req
                    .header("content-type", "application/json")
                    .body(body.clone());
            }

            if !proxy_headers.is_empty() {
                req = req.headers(proxy_headers.clone());
            }

            if let Some(decrypted) = auth.as_ref() {
                if entry.auth_type == "bearer" {
                    if let Some(token) = decrypted.get("token").and_then(|v| v.as_str()) {
                        req = req.bearer_auth(token);
                    }
                } else if entry.auth_type == "basic" {
                    let username = decrypted
                        .get("username")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string();
                    let password = decrypted
                        .get("password")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string();
                    req = req.basic_auth(username, Some(password));
                } else if entry.auth_type == "api_key_header" {
                    let header_name = decrypted
                        .get("header")
                        .and_then(|v| v.as_str())
                        .unwrap_or("X-API-Key");
                    let header_value = decrypted
                        .get("value")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default();
                    if is_blocked_proxy_header(header_name) {
                        return Err(AppLicenseError::InvalidInput(
                            "provider auth header is blocked".to_string(),
                        ));
                    }
                    if let (Ok(name), Ok(value)) = (
                        HeaderName::from_bytes(header_name.as_bytes()),
                        HeaderValue::from_str(header_value),
                    ) {
                        req = req.header(name, value);
                    }
                }
            }

            req = req.header("x-hermes-request-id", request_id);

            match req.send().await {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    let content_type = resp
                        .headers()
                        .get("content-type")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("application/json")
                        .to_string();
                    let bytes = resp.bytes().await.map_err(|_| AppLicenseError::Internal)?;

                    if let Some(max_bytes) = entry.max_response_bytes
                        && i64::try_from(bytes.len()).unwrap_or(i64::MAX) > max_bytes
                    {
                        return Err(AppLicenseError::Unprocessable(
                            "proxy response too large".to_string(),
                        ));
                    }

                    let retryable_status = retry_cfg.retry_statuses.contains(&status);
                    if retry_cfg.enabled
                        && can_retry_method
                        && attempt < attempts
                        && retryable_status
                    {
                        let sleep_ms = retry_cfg.backoff_ms.saturating_mul(u64::from(attempt));
                        if sleep_ms > 0 {
                            tokio::time::sleep(Duration::from_millis(sleep_ms)).await;
                        }
                        continue;
                    }

                    if status >= 500 {
                        self.proxy_circuit_record_failure(
                            circuit_cfg,
                            circuit_key.as_deref(),
                            entry,
                        )
                        .await;
                    } else {
                        self.proxy_circuit_record_success(circuit_key.as_deref()).await;
                    }

                    let body = serde_json::from_slice::<Value>(&bytes).unwrap_or_else(|_| {
                        json!({
                            "raw": String::from_utf8_lossy(&bytes).to_string()
                        })
                    });
                    validate_json_schema(&entry.response_schema, &body)?;
                    return Ok((status, body, content_type, true));
                }
                Err(err) => {
                    let timeout_retry = err.is_timeout() && retry_cfg.retry_on_timeout;
                    if retry_cfg.enabled
                        && can_retry_method
                        && attempt < attempts
                        && timeout_retry
                    {
                        let sleep_ms = retry_cfg.backoff_ms.saturating_mul(u64::from(attempt));
                        if sleep_ms > 0 {
                            tokio::time::sleep(Duration::from_millis(sleep_ms)).await;
                        }
                        last_err = Some(err.to_string());
                        continue;
                    }

                    self.proxy_circuit_record_failure(circuit_cfg, circuit_key.as_deref(), entry)
                        .await;
                    last_err = Some(err.to_string());
                    break;
                }
            }
        }

        Err(AppLicenseError::Unprocessable(format!(
            "proxy provider request failed: {}",
            last_err.unwrap_or_else(|| "unknown".to_string())
        )))
    }

    fn proxy_circuit_key(&self, endpoint_id: Uuid, policy_version: i32) -> String {
        format!(
            "hermes:{}:gateway:circuit:{}:{}",
            self.env,
            endpoint_id,
            policy_version.max(1)
        )
    }

    async fn proxy_circuit_record_success(&self, circuit_key: Option<&str>) {
        let Some(redis) = &self.redis else {
            return;
        };
        let Some(key) = circuit_key else {
            return;
        };
        let _ = redis.del(key).await;
        let _ = redis.del(&format!("{key}:fail")).await;
    }

    async fn proxy_circuit_record_failure(
        &self,
        cfg: ProxyCircuitBreakerPolicy,
        circuit_key: Option<&str>,
        _entry: &GatewayEntry,
    ) {
        if !cfg.enabled {
            return;
        }
        let Some(redis) = &self.redis else {
            return;
        };
        let Some(base_key) = circuit_key else {
            return;
        };

        let fail_key = format!("{base_key}:fail");
        let ttl_secs = u64::from(cfg.window_seconds.max(5));
        let failures = match redis
            .incr_with_ttl(&fail_key, Duration::from_secs(ttl_secs))
            .await
        {
            Ok(v) => v,
            Err(_) => return,
        };
        if failures >= i64::from(cfg.failure_threshold.max(1)) {
            let _ = redis
                .set_string_ex(
                    base_key,
                    "open",
                    Duration::from_secs(u64::from(cfg.open_seconds.max(1))),
                )
                .await;
        }
    }

    async fn redis_incr_with_ttl(&self, key: &str, ttl: Duration) -> AppLicenseResult<i64> {
        if let Some(redis) = &self.redis {
            let value = redis
                .incr_with_ttl(key, ttl)
                .await
                .map_err(|_| AppLicenseError::Internal)?;
            return Ok(value);
        }
        Ok(1)
    }

    #[allow(clippy::too_many_arguments)]
    async fn insert_usage_event_in_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        event_type: &str,
        subject_type: &str,
        subject_id: Uuid,
        buyer_id: Option<Uuid>,
        seller_id: Option<Uuid>,
        asset_id: Option<Uuid>,
        grant_id: Option<Uuid>,
        usage_unit: &str,
        usage_value: i64,
        source: &str,
        request_id: Option<String>,
        payload: Value,
    ) -> AppLicenseResult<()> {
        let usage_event_id = Uuid::now_v7();
        let event_id = format!(
            "{}:{}:{}:{}",
            event_type,
            subject_type,
            subject_id,
            Uuid::now_v7()
        );
        sqlx::query(
            r#"INSERT INTO usage_events (
                 id, event_id, event_type, subject_type, subject_id, buyer_id, seller_id, asset_id, grant_id,
                 usage_unit, usage_value, source, request_id, occurred_at, payload, created_at
               ) VALUES (
                 $1,$2,$3,$4,$5,$6,$7,$8,$9,
                 $10,$11,$12,$13,NOW(),$14,NOW()
               )"#,
        )
        .bind(usage_event_id)
        .bind(event_id)
        .bind(event_type)
        .bind(subject_type)
        .bind(subject_id)
        .bind(buyer_id)
        .bind(seller_id)
        .bind(asset_id)
        .bind(grant_id)
        .bind(usage_unit)
        .bind(usage_value)
        .bind(source)
        .bind(&request_id)
        .bind(payload)
        .execute(&mut **tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        let provider = AppConfig::load()
            .ok()
            .map(|cfg| cfg.metering.provider.to_ascii_lowercase())
            .filter(|v| matches!(v.as_str(), "openmeter" | "lago" | "noop"))
            .unwrap_or_else(|| "noop".to_string());
        sqlx::query(
            r#"INSERT INTO metering_export_jobs (
                 id, usage_event_id, provider, status, attempts, next_retry_at, provider_event_id, failure_message, created_at, updated_at
               ) VALUES (
                 $1,$2,$3,'pending',0,NULL,NULL,NULL,NOW(),NOW()
               )
               ON CONFLICT (usage_event_id, provider) DO NOTHING"#,
        )
        .bind(Uuid::now_v7())
        .bind(usage_event_id)
        .bind(provider)
        .execute(&mut **tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        self.insert_outbox_in_tx(
            tx,
            "usage.recorded.v1",
            subject_type,
            Some(subject_id),
            buyer_id,
            None,
            request_id.as_deref().and_then(parse_uuid_opt),
            json!({
                "usage_event_id": usage_event_id,
                "event_type": event_type,
                "usage_unit": usage_unit,
                "usage_value": usage_value,
                "grant_id": grant_id,
                "asset_id": asset_id
            }),
        )
        .await?;

        self.insert_outbox_in_tx(
            tx,
            "metering.export.requested.v1",
            "usage_event",
            Some(usage_event_id),
            buyer_id,
            None,
            request_id.as_deref().and_then(parse_uuid_opt),
            json!({
                "usage_event_id": usage_event_id
            }),
        )
        .await?;
        Ok(())
    }

    fn generate_api_key(&self) -> String {
        let env_prefix = if self.env.contains("prod") {
            "hm_live"
        } else {
            "hm_test"
        };
        let mut prefix_bytes = [0u8; 6];
        OsRng.fill_bytes(&mut prefix_bytes);
        let prefix = Base64UrlUnpadded::encode_string(&prefix_bytes);
        let mut secret_bytes = [0u8; 24];
        OsRng.fill_bytes(&mut secret_bytes);
        let secret = Base64UrlUnpadded::encode_string(&secret_bytes);
        format!("{env_prefix}_{prefix}.{secret}")
    }

    fn generate_download_token(&self) -> String {
        let env_prefix = if self.env.contains("prod") {
            "dl_live"
        } else {
            "dl_test"
        };
        let mut bytes = [0u8; 24];
        OsRng.fill_bytes(&mut bytes);
        let body = Base64UrlUnpadded::encode_string(&bytes);
        format!("{env_prefix}_{body}")
    }
}

#[derive(Debug, Clone, Copy)]
struct ProxyRetryPolicy {
    enabled: bool,
    max_attempts: u32,
    backoff_ms: u64,
    retry_on_timeout: bool,
    retry_non_idempotent: bool,
    retry_statuses: [u16; 5],
}

impl ProxyRetryPolicy {
    fn from_json(value: Option<&Value>) -> Self {
        let mut out = Self {
            enabled: false,
            max_attempts: 1,
            backoff_ms: 0,
            retry_on_timeout: true,
            retry_non_idempotent: false,
            retry_statuses: [429, 500, 502, 503, 504],
        };
        let Some(v) = value else {
            return out;
        };
        out.enabled = v.get("enabled").and_then(Value::as_bool).unwrap_or(false);
        out.max_attempts = v
            .get("max_attempts")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(1)
            .clamp(1, 5);
        out.backoff_ms = v
            .get("backoff_ms")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(10_000);
        out.retry_on_timeout = v
            .get("retry_on_timeout")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        out.retry_non_idempotent = v
            .get("retry_non_idempotent")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if let Some(arr) = v.get("retry_statuses").and_then(Value::as_array) {
            let mut statuses = Vec::new();
            for item in arr {
                if let Some(n) = item.as_u64().and_then(|m| u16::try_from(m).ok()) {
                    statuses.push(n);
                }
            }
            if !statuses.is_empty() {
                for (idx, val) in statuses.into_iter().take(5).enumerate() {
                    out.retry_statuses[idx] = val;
                }
            }
        }
        out
    }
}

#[derive(Debug, Clone, Copy)]
struct ProxyCircuitBreakerPolicy {
    enabled: bool,
    failure_threshold: u32,
    window_seconds: u32,
    open_seconds: u32,
}

impl ProxyCircuitBreakerPolicy {
    fn from_json(value: Option<&Value>) -> Self {
        let Some(v) = value else {
            return Self {
                enabled: false,
                failure_threshold: 5,
                window_seconds: 60,
                open_seconds: 30,
            };
        };
        Self {
            enabled: v.get("enabled").and_then(Value::as_bool).unwrap_or(false),
            failure_threshold: v
                .get("failure_threshold")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(5)
                .clamp(1, 100),
            window_seconds: v
                .get("window_seconds")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(60)
                .clamp(5, 3600),
            open_seconds: v
                .get("open_seconds")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(30)
                .clamp(1, 3600),
        }
    }
}
