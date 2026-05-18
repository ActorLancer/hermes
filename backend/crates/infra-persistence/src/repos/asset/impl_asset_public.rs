    async fn list_public_assets(&self) -> AppAssetResult<Vec<PublicAssetSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT
                a.id, a.slug, a.title, a.description, a.category, a.tags,
                v.version_no,
                a.approved_at AS approved_at,
                qp.overall_score::double precision AS quality_overall_score
            FROM data_assets a
            LEFT JOIN data_asset_versions v ON v.id = a.current_version_id
            LEFT JOIN data_quality_profiles qp ON qp.asset_id = a.id AND qp.version_id = v.id
            WHERE a.status = 'approved'
              AND a.visibility = 'public'
            ORDER BY a.created_at DESC
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_public_asset_summary).collect()
    }

    async fn get_public_quality_summary(
        &self,
        slug: &str,
    ) -> AppAssetResult<Option<QualityProfileSummary>> {
        let row = sqlx::query(
            r#"
            SELECT
                qp.id,
                qp.table_id,
                qp.row_count,
                qp.column_count,
                qp.file_count,
                qp.parquet_size_bytes,
                qp.raw_size_bytes,
                qp.completeness_score::double precision AS completeness_score,
                qp.uniqueness_score::double precision AS uniqueness_score,
                qp.validity_score::double precision AS validity_score,
                qp.consistency_score::double precision AS consistency_score,
                qp.overall_score::double precision AS overall_score,
                qp.profile_json,
                qp.generated_at
            FROM data_quality_profiles qp
            JOIN data_assets a ON a.id = qp.asset_id
            JOIN data_asset_versions v ON v.id = a.current_version_id
            WHERE a.slug = $1 AND a.status='approved' AND a.visibility='public' AND qp.version_id=v.id
            ORDER BY qp.generated_at DESC
            LIMIT 1
            "#,
        )
        .bind(slug)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_profile_summary).transpose()
    }

    async fn get_public_schema_summary(
        &self,
        slug: &str,
    ) -> AppAssetResult<Option<Vec<TableSummary>>> {
        let rows = sqlx::query(
            r#"
            SELECT t.*
            FROM data_asset_tables t
            JOIN data_assets a ON a.id = t.asset_id
            WHERE a.slug = $1 AND a.status='approved' AND a.visibility='public'
              AND t.version_id = a.current_version_id
            ORDER BY t.table_name ASC
            "#,
        )
        .bind(slug)
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;

        if rows.is_empty() {
            return Ok(None);
        }
        let mut out = Vec::with_capacity(rows.len());
        for row in &rows {
            out.push(row_to_table_summary(row)?);
        }
        Ok(Some(out))
    }

