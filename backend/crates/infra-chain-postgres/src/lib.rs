use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgPool, Postgres, Row, Transaction};
use thiserror::Error;
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum ChainPgError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("invalid state transition: {0}")]
    InvalidState(String),
    #[error("not found: {0}")]
    NotFound(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainAnchorJobStatus {
    Pending,
    Locked,
    Submitted,
    Confirmed,
    Retrying,
    Failed,
    Dead,
    Cancelled,
}

impl ChainAnchorJobStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Locked => "locked",
            Self::Submitted => "submitted",
            Self::Confirmed => "confirmed",
            Self::Retrying => "retrying",
            Self::Failed => "failed",
            Self::Dead => "dead",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChainAnchorJobRow {
    pub id: Uuid,
    pub anchor_id: Option<Uuid>,
    pub network_id: Uuid,
    pub job_type: String,
    pub priority: i32,
    pub status: String,
    pub payload: Value,
    pub idempotency_key: String,
    pub scheduled_at: OffsetDateTime,
    pub locked_by: Option<String>,
    pub locked_until: Option<OffsetDateTime>,
    pub attempts: i32,
    pub max_attempts: i32,
    pub next_retry_at: Option<OffsetDateTime>,
    pub last_error: Option<String>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChainTransactionRow {
    pub id: Uuid,
    pub anchor_id: Option<Uuid>,
    pub job_id: Option<Uuid>,
    pub network_id: Uuid,
    pub from_address: String,
    pub to_address: String,
    pub nonce: i64,
    pub tx_hash: String,
    pub method_name: String,
    pub status: String,
    pub block_number: Option<i64>,
    pub block_hash: Option<String>,
    pub revert_reason: Option<String>,
    pub submitted_at: Option<OffsetDateTime>,
    pub confirmed_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChainAnchorRow {
    pub id: Uuid,
    pub anchor_type: String,
    pub subject_type: String,
    pub subject_id: Uuid,
    pub status: String,
    pub tx_hash: Option<String>,
    pub network_id: Uuid,
    pub contract_method: String,
    pub contract_address: String,
}

#[derive(Debug, Clone)]
pub struct CreateAnchorInput {
    pub network_id: Uuid,
    pub anchor_type: String,
    pub subject_type: String,
    pub subject_id: Uuid,
    pub subject_uid_hash: String,
    pub payload_hash: String,
    pub merkle_root: Option<String>,
    pub manifest_hash: Option<String>,
    pub contract_key: String,
    pub contract_address: String,
    pub contract_method: String,
    pub idempotency_key: String,
}

#[derive(Debug, Clone)]
pub struct CreateAnchorJobInput {
    pub anchor_id: Option<Uuid>,
    pub network_id: Uuid,
    pub job_type: String,
    pub priority: i32,
    pub payload: Value,
    pub idempotency_key: String,
    pub scheduled_at: OffsetDateTime,
    pub max_attempts: i32,
}

#[derive(Debug, Clone)]
pub struct CreateTransactionInput {
    pub network_id: Uuid,
    pub anchor_id: Option<Uuid>,
    pub job_id: Option<Uuid>,
    pub from_address: String,
    pub to_address: String,
    pub nonce: i64,
    pub tx_hash: String,
    pub method_name: String,
    pub calldata_hash: String,
    pub value_wei: String,
}

#[derive(Debug, Clone)]
pub struct CreateMerkleBatchInput {
    pub network_id: Uuid,
    pub batch_type: String,
    pub period_start: OffsetDateTime,
    pub period_end: OffsetDateTime,
    pub source_table: String,
    pub source_filter: Value,
    pub source_filter_hash: String,
    pub leaf_count: i32,
    pub merkle_root: String,
    pub manifest_hash: String,
}

#[derive(Debug, Clone)]
pub struct CreateMerkleLeafInput {
    pub batch_id: Uuid,
    pub leaf_index: i32,
    pub leaf_hash: String,
    pub source_table: String,
    pub source_id: Uuid,
    pub source_event_id: Option<String>,
    pub canonical_payload: Value,
    pub proof: Value,
}

#[derive(Debug, Clone)]
pub struct InsertContractEventInput {
    pub network_id: Uuid,
    pub contract_address: String,
    pub contract_key: String,
    pub event_name: String,
    pub event_signature: String,
    pub tx_hash: String,
    pub block_number: i64,
    pub block_hash: String,
    pub log_index: i64,
    pub decoded_args: Value,
    pub raw_log: Value,
}

#[derive(Debug, Clone)]
pub struct CreateLicenseProofInput {
    pub license_id: Uuid,
    pub subject_version: i64,
    pub proof_type: String,
    pub proof_hash: String,
    pub payload_hash: String,
    pub idempotency_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChainProofRecord {
    pub id: Uuid,
    pub domain: String,
    pub subject_id: Uuid,
    pub subject_version: i64,
    pub proof_type: String,
    pub proof_hash: String,
    pub payload_hash: String,
    pub status: String,
    pub chain_id: Option<i64>,
    pub contract_address: Option<String>,
    pub tx_hash: Option<String>,
    pub block_number: Option<i64>,
    pub block_hash: Option<String>,
    pub confirmations: i32,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub retry_count: i32,
    pub idempotency_key: String,
    pub created_at: OffsetDateTime,
    pub submitted_at: Option<OffsetDateTime>,
    pub confirmed_at: Option<OffsetDateTime>,
    pub failed_at: Option<OffsetDateTime>,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChainAutomationActionRow {
    pub id: Uuid,
    pub network_id: Uuid,
    pub action_type: String,
    pub target_type: String,
    pub target_id: Uuid,
    pub target_uid_hash: String,
    pub payload: Value,
    pub payload_hash: String,
    pub status: String,
    pub executable_after: OffsetDateTime,
    pub expires_at: Option<OffsetDateTime>,
    pub anchor_id: Option<Uuid>,
    pub tx_hash: Option<String>,
    pub idempotency_key: String,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MerkleSourceRow {
    pub source_id: Uuid,
    pub source_event_id: Option<String>,
    pub occurred_at: OffsetDateTime,
    pub canonical_payload: Value,
}

impl ChainProofRecord {
    fn from_row(row: sqlx::postgres::PgRow) -> Result<Self, ChainPgError> {
        Ok(Self {
            id: row.try_get("id")?,
            domain: row.try_get("domain")?,
            subject_id: row.try_get("subject_id")?,
            subject_version: row.try_get("subject_version")?,
            proof_type: row.try_get("proof_type")?,
            proof_hash: row.try_get("proof_hash")?,
            payload_hash: row.try_get("payload_hash")?,
            status: row.try_get("status")?,
            chain_id: row.try_get("chain_id")?,
            contract_address: row.try_get("contract_address")?,
            tx_hash: row.try_get("tx_hash")?,
            block_number: row.try_get("block_number")?,
            block_hash: row.try_get("block_hash")?,
            confirmations: row.try_get("confirmations")?,
            error_code: row.try_get("error_code")?,
            error_message: row.try_get("error_message")?,
            retry_count: row.try_get("retry_count")?,
            idempotency_key: row.try_get("idempotency_key")?,
            created_at: row.try_get("created_at")?,
            submitted_at: row.try_get("submitted_at")?,
            confirmed_at: row.try_get("confirmed_at")?,
            failed_at: row.try_get("failed_at")?,
            updated_at: row.try_get("updated_at")?,
        })
    }
}

#[derive(Clone)]
pub struct ChainPostgresRepository {
    pool: PgPool,
}

impl fmt::Debug for ChainPostgresRepository {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChainPostgresRepository")
            .finish_non_exhaustive()
    }
}

impl ChainPostgresRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub async fn create_anchor(&self, input: &CreateAnchorInput) -> Result<Uuid, ChainPgError> {
        let row = sqlx::query(
            r#"
            INSERT INTO chain_anchors (
                network_id, anchor_type, subject_type, subject_id,
                subject_uid_hash, payload_hash, merkle_root, manifest_hash,
                contract_key, contract_address, contract_method,
                status, idempotency_key, created_at, updated_at
            ) VALUES (
                $1,$2,$3,$4,
                $5,$6,$7,$8,
                $9,$10,$11,
                'pending',$12,NOW(),NOW()
            )
            ON CONFLICT (idempotency_key)
            DO UPDATE SET updated_at = NOW()
            RETURNING id
            "#,
        )
        .bind(input.network_id)
        .bind(&input.anchor_type)
        .bind(&input.subject_type)
        .bind(input.subject_id)
        .bind(&input.subject_uid_hash)
        .bind(&input.payload_hash)
        .bind(&input.merkle_root)
        .bind(&input.manifest_hash)
        .bind(&input.contract_key)
        .bind(&input.contract_address)
        .bind(&input.contract_method)
        .bind(&input.idempotency_key)
        .fetch_one(&self.pool)
        .await?;

        Ok(row.try_get("id")?)
    }

    pub async fn create_anchor_job(
        &self,
        input: &CreateAnchorJobInput,
    ) -> Result<Uuid, ChainPgError> {
        let row = sqlx::query(
            r#"
            INSERT INTO chain_anchor_jobs (
                anchor_id, network_id, job_type, priority, status,
                payload, idempotency_key, scheduled_at,
                attempts, max_attempts, created_at, updated_at
            ) VALUES (
                $1,$2,$3,$4,'pending',
                $5,$6,$7,
                0,$8,NOW(),NOW()
            )
            ON CONFLICT (idempotency_key)
            DO UPDATE SET updated_at = NOW()
            RETURNING id
            "#,
        )
        .bind(input.anchor_id)
        .bind(input.network_id)
        .bind(&input.job_type)
        .bind(input.priority)
        .bind(&input.payload)
        .bind(&input.idempotency_key)
        .bind(input.scheduled_at)
        .bind(input.max_attempts)
        .fetch_one(&self.pool)
        .await?;

        Ok(row.try_get("id")?)
    }

    pub async fn lock_next_job(
        &self,
        worker_id: &str,
        lock_seconds: i64,
    ) -> Result<Option<ChainAnchorJobRow>, ChainPgError> {
        let row = sqlx::query(
            r#"
            WITH next_job AS (
                SELECT id
                FROM chain_anchor_jobs
                WHERE status IN ('pending', 'retrying')
                  AND scheduled_at <= NOW()
                  AND (next_retry_at IS NULL OR next_retry_at <= NOW())
                ORDER BY priority ASC, scheduled_at ASC
                FOR UPDATE SKIP LOCKED
                LIMIT 1
            )
            UPDATE chain_anchor_jobs j
            SET status='locked',
                locked_by=$1,
                locked_until=NOW() + ($2::text || ' seconds')::interval,
                attempts=j.attempts + 1,
                updated_at=NOW()
            FROM next_job
            WHERE j.id = next_job.id
            RETURNING j.*
            "#,
        )
        .bind(worker_id)
        .bind(lock_seconds.to_string())
        .fetch_optional(&self.pool)
        .await?;

        row.map(parse_chain_anchor_job_row).transpose()
    }

    pub async fn mark_job_status(
        &self,
        job_id: Uuid,
        status: ChainAnchorJobStatus,
        last_error: Option<&str>,
        next_retry_after_seconds: Option<i64>,
    ) -> Result<(), ChainPgError> {
        let next_retry_expr = next_retry_after_seconds
            .map(|v| format!("NOW() + ('{v} seconds')::interval"))
            .unwrap_or_else(|| "NULL".to_string());

        let query = format!(
            r#"
            UPDATE chain_anchor_jobs
            SET status = $2,
                last_error = $3,
                next_retry_at = {next_retry_expr},
                locked_by = NULL,
                locked_until = NULL,
                updated_at = NOW()
            WHERE id = $1
            "#,
        );

        sqlx::query(&query)
            .bind(job_id)
            .bind(status.as_str())
            .bind(last_error)
            .execute(&self.pool)
            .await?;

        Ok(())
    }

    pub async fn get_job(&self, job_id: Uuid) -> Result<Option<ChainAnchorJobRow>, ChainPgError> {
        let row = sqlx::query("SELECT * FROM chain_anchor_jobs WHERE id=$1")
            .bind(job_id)
            .fetch_optional(&self.pool)
            .await?;
        row.map(parse_chain_anchor_job_row).transpose()
    }

    pub async fn create_transaction(
        &self,
        input: &CreateTransactionInput,
    ) -> Result<Uuid, ChainPgError> {
        let row = sqlx::query(
            r#"
            INSERT INTO chain_transactions (
                network_id, anchor_id, job_id,
                from_address, to_address, nonce,
                tx_hash, method_name, calldata_hash,
                value_wei, status,
                created_at, updated_at
            ) VALUES (
                $1,$2,$3,
                $4,$5,$6,
                $7,$8,$9,
                $10::numeric,'created',
                NOW(),NOW()
            )
            RETURNING id
            "#,
        )
        .bind(input.network_id)
        .bind(input.anchor_id)
        .bind(input.job_id)
        .bind(&input.from_address)
        .bind(&input.to_address)
        .bind(input.nonce)
        .bind(&input.tx_hash)
        .bind(&input.method_name)
        .bind(&input.calldata_hash)
        .bind(&input.value_wei)
        .fetch_one(&self.pool)
        .await?;

        Ok(row.try_get("id")?)
    }

    pub async fn get_transaction_by_hash(
        &self,
        tx_hash: &str,
    ) -> Result<Option<ChainTransactionRow>, ChainPgError> {
        let row = sqlx::query("SELECT * FROM chain_transactions WHERE tx_hash = $1")
            .bind(tx_hash)
            .fetch_optional(&self.pool)
            .await?;
        row.map(parse_chain_transaction_row).transpose()
    }

    pub async fn mark_transaction_submitted(&self, tx_hash: &str) -> Result<(), ChainPgError> {
        sqlx::query(
            "UPDATE chain_transactions SET status='submitted', submitted_at=NOW(), updated_at=NOW() WHERE tx_hash=$1",
        )
        .bind(tx_hash)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn create_transaction_attempt(
        &self,
        transaction_id: Uuid,
        tx_hash: &str,
    ) -> Result<(), ChainPgError> {
        sqlx::query(
            r#"
            INSERT INTO chain_transaction_attempts (
                transaction_id, attempt_no, tx_hash, status, submitted_at
            ) VALUES (
                $1,
                (
                    SELECT COALESCE(MAX(attempt_no), 0) + 1
                    FROM chain_transaction_attempts
                    WHERE transaction_id = $1
                ),
                $2,
                'submitted',
                NOW()
            )
            ON CONFLICT (tx_hash)
            DO UPDATE SET
                status = 'submitted',
                error_message = NULL,
                submitted_at = NOW()
            "#,
        )
        .bind(transaction_id)
        .bind(tx_hash)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn mark_transaction_attempt_confirmed(
        &self,
        tx_hash: &str,
    ) -> Result<(), ChainPgError> {
        sqlx::query(
            r#"
            UPDATE chain_transaction_attempts
            SET status='confirmed',
                confirmed_at=NOW(),
                error_message=NULL
            WHERE tx_hash=$1
            "#,
        )
        .bind(tx_hash)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn mark_transaction_attempt_failed(
        &self,
        tx_hash: &str,
        error_message: &str,
    ) -> Result<(), ChainPgError> {
        sqlx::query(
            r#"
            UPDATE chain_transaction_attempts
            SET status='failed',
                error_message=$2
            WHERE tx_hash=$1
            "#,
        )
        .bind(tx_hash)
        .bind(error_message)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn list_submitted_transactions(
        &self,
        limit: i64,
    ) -> Result<Vec<ChainTransactionRow>, ChainPgError> {
        let rows = sqlx::query(
            r#"
            SELECT *
            FROM chain_transactions
            WHERE status='submitted'
            ORDER BY submitted_at ASC NULLS LAST, created_at ASC
            LIMIT $1
            "#,
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;

        rows.into_iter().map(parse_chain_transaction_row).collect()
    }

    pub async fn mark_transaction_confirmed(
        &self,
        tx_hash: &str,
        block_number: i64,
        block_hash: Option<&str>,
        receipt: &Value,
    ) -> Result<(), ChainPgError> {
        sqlx::query(
            r#"
            UPDATE chain_transactions
            SET status='confirmed',
                block_number=$2,
                block_hash=$3,
                receipt=$4,
                confirmed_at=NOW(),
                updated_at=NOW()
            WHERE tx_hash=$1
            "#,
        )
        .bind(tx_hash)
        .bind(block_number)
        .bind(block_hash)
        .bind(receipt)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn mark_transaction_failed(
        &self,
        tx_hash: &str,
        revert_reason: &str,
    ) -> Result<(), ChainPgError> {
        sqlx::query(
            "UPDATE chain_transactions SET status='failed', revert_reason=$2, updated_at=NOW() WHERE tx_hash=$1",
        )
        .bind(tx_hash)
        .bind(revert_reason)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn mark_anchor_submitted(
        &self,
        anchor_id: Uuid,
        tx_hash: &str,
    ) -> Result<(), ChainPgError> {
        sqlx::query(
            "UPDATE chain_anchors SET status='submitted', tx_hash=$2, updated_at=NOW() WHERE id=$1",
        )
        .bind(anchor_id)
        .bind(tx_hash)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn get_anchor(
        &self,
        anchor_id: Uuid,
    ) -> Result<Option<ChainAnchorRow>, ChainPgError> {
        let row = sqlx::query(
            "SELECT id, anchor_type, subject_type, subject_id, status, tx_hash, network_id, contract_method, contract_address FROM chain_anchors WHERE id=$1",
        )
        .bind(anchor_id)
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        Ok(Some(ChainAnchorRow {
            id: row.try_get("id")?,
            anchor_type: row.try_get("anchor_type")?,
            subject_type: row.try_get("subject_type")?,
            subject_id: row.try_get("subject_id")?,
            status: row.try_get("status")?,
            tx_hash: row.try_get("tx_hash")?,
            network_id: row.try_get("network_id")?,
            contract_method: row.try_get("contract_method")?,
            contract_address: row.try_get("contract_address")?,
        }))
    }

    pub async fn mark_anchor_confirmed(
        &self,
        anchor_id: Uuid,
        tx_hash: &str,
        block_number: i64,
        block_hash: Option<&str>,
        log_index: Option<i64>,
        confirmations: i32,
    ) -> Result<(), ChainPgError> {
        sqlx::query(
            r#"
            UPDATE chain_anchors
            SET status='confirmed',
                tx_hash=$2,
                block_number=$3,
                block_hash=$4,
                log_index=$5,
                confirmations=$6,
                anchored_at=NOW(),
                updated_at=NOW()
            WHERE id=$1
            "#,
        )
        .bind(anchor_id)
        .bind(tx_hash)
        .bind(block_number)
        .bind(block_hash)
        .bind(log_index)
        .bind(confirmations)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn mark_anchor_failed(
        &self,
        anchor_id: Uuid,
        failure_code: &str,
        failure_message: &str,
    ) -> Result<(), ChainPgError> {
        sqlx::query(
            "UPDATE chain_anchors SET status='failed', failure_code=$2, failure_message=$3, updated_at=NOW() WHERE id=$1",
        )
        .bind(anchor_id)
        .bind(failure_code)
        .bind(failure_message)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn insert_contract_event(
        &self,
        input: &InsertContractEventInput,
    ) -> Result<(), ChainPgError> {
        sqlx::query(
            r#"
            INSERT INTO chain_contract_events (
                network_id, contract_address, contract_key,
                event_name, event_signature,
                tx_hash, block_number, block_hash,
                log_index, decoded_args, raw_log,
                created_at
            ) VALUES (
                $1,$2,$3,
                $4,$5,
                $6,$7,$8,
                $9,$10,$11,
                NOW()
            )
            ON CONFLICT (network_id, tx_hash, log_index)
            DO NOTHING
            "#,
        )
        .bind(input.network_id)
        .bind(&input.contract_address)
        .bind(&input.contract_key)
        .bind(&input.event_name)
        .bind(&input.event_signature)
        .bind(&input.tx_hash)
        .bind(input.block_number)
        .bind(&input.block_hash)
        .bind(input.log_index)
        .bind(&input.decoded_args)
        .bind(&input.raw_log)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn create_merkle_batch(
        &self,
        input: &CreateMerkleBatchInput,
    ) -> Result<Uuid, ChainPgError> {
        let row = sqlx::query(
            r#"
            INSERT INTO chain_merkle_batches (
                network_id, batch_type,
                period_start, period_end,
                source_table, source_filter, source_filter_hash,
                leaf_count, merkle_root, manifest_hash,
                status, created_at
            ) VALUES (
                $1,$2,
                $3,$4,
                $5,$6,$7,
                $8,$9,$10,
                'created',NOW()
            )
            ON CONFLICT (batch_type, period_start, period_end, source_filter_hash)
            DO UPDATE SET updated_at = NOW()
            RETURNING id
            "#,
        )
        .bind(input.network_id)
        .bind(&input.batch_type)
        .bind(input.period_start)
        .bind(input.period_end)
        .bind(&input.source_table)
        .bind(&input.source_filter)
        .bind(&input.source_filter_hash)
        .bind(input.leaf_count)
        .bind(&input.merkle_root)
        .bind(&input.manifest_hash)
        .fetch_one(&self.pool)
        .await?;

        Ok(row.try_get("id")?)
    }

    pub async fn insert_merkle_leaf(
        &self,
        input: &CreateMerkleLeafInput,
    ) -> Result<(), ChainPgError> {
        sqlx::query(
            r#"
            INSERT INTO chain_merkle_leaves (
                batch_id, leaf_index, leaf_hash,
                source_table, source_id, source_event_id,
                canonical_payload, proof, created_at
            ) VALUES (
                $1,$2,$3,
                $4,$5,$6,
                $7,$8,NOW()
            )
            ON CONFLICT (batch_id, leaf_index)
            DO UPDATE SET
                leaf_hash = EXCLUDED.leaf_hash,
                source_table = EXCLUDED.source_table,
                source_id = EXCLUDED.source_id,
                source_event_id = EXCLUDED.source_event_id,
                canonical_payload = EXCLUDED.canonical_payload,
                proof = EXCLUDED.proof
            "#,
        )
        .bind(input.batch_id)
        .bind(input.leaf_index)
        .bind(&input.leaf_hash)
        .bind(&input.source_table)
        .bind(input.source_id)
        .bind(&input.source_event_id)
        .bind(&input.canonical_payload)
        .bind(&input.proof)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn mark_merkle_batch_status(
        &self,
        batch_id: Uuid,
        status: &str,
        anchor_id: Option<Uuid>,
    ) -> Result<(), ChainPgError> {
        sqlx::query(
            r#"
            UPDATE chain_merkle_batches
            SET status=$2,
                anchor_id=COALESCE($3, anchor_id),
                updated_at=NOW()
            WHERE id=$1
            "#,
        )
        .bind(batch_id)
        .bind(status)
        .bind(anchor_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn mark_merkle_batch_anchored_by_anchor(
        &self,
        anchor_id: Uuid,
    ) -> Result<(), ChainPgError> {
        sqlx::query(
            r#"
            UPDATE chain_merkle_batches
            SET status='anchored',
                anchored_at=NOW(),
                updated_at=NOW()
            WHERE anchor_id=$1
            "#,
        )
        .bind(anchor_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn mark_merkle_batch_failed_by_anchor(
        &self,
        anchor_id: Uuid,
    ) -> Result<(), ChainPgError> {
        sqlx::query(
            r#"
            UPDATE chain_merkle_batches
            SET status='failed',
                updated_at=NOW()
            WHERE anchor_id=$1
            "#,
        )
        .bind(anchor_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn load_usage_merkle_source_rows(
        &self,
        period_start: OffsetDateTime,
        period_end: OffsetDateTime,
        max_rows: i64,
    ) -> Result<Vec<MerkleSourceRow>, ChainPgError> {
        let rows = sqlx::query(
            r#"
            SELECT
              id AS source_id,
              event_id AS source_event_id,
              occurred_at,
              jsonb_build_object(
                'event_id', event_id,
                'event_type', event_type,
                'subject_type', subject_type,
                'subject_id', subject_id,
                'usage_unit', usage_unit,
                'usage_value', usage_value,
                'source', source,
                'request_id', request_id,
                'occurred_at', occurred_at,
                'payload', payload
              ) AS canonical_payload
            FROM usage_events
            WHERE occurred_at >= $1
              AND occurred_at < $2
            ORDER BY occurred_at ASC, id ASC
            LIMIT $3
            "#,
        )
        .bind(period_start)
        .bind(period_end)
        .bind(max_rows)
        .fetch_all(&self.pool)
        .await?;

        rows.into_iter().map(parse_merkle_source_row).collect()
    }

    pub async fn load_download_usage_merkle_source_rows(
        &self,
        period_start: OffsetDateTime,
        period_end: OffsetDateTime,
        max_rows: i64,
    ) -> Result<Vec<MerkleSourceRow>, ChainPgError> {
        let rows = sqlx::query(
            r#"
            SELECT
              id AS source_id,
              request_id AS source_event_id,
              COALESCE(completed_at, created_at) AS occurred_at,
              jsonb_build_object(
                'session_id', id,
                'grant_id', grant_id,
                'asset_id', asset_id,
                'asset_version_id', asset_version_id,
                'buyer_id', buyer_id,
                'seller_id', seller_id,
                'status', status,
                'bytes_sent', bytes_sent,
                'completed_at', completed_at,
                'request_id', request_id
              ) AS canonical_payload
            FROM delivery_download_sessions
            WHERE COALESCE(completed_at, created_at) >= $1
              AND COALESCE(completed_at, created_at) < $2
            ORDER BY COALESCE(completed_at, created_at) ASC, id ASC
            LIMIT $3
            "#,
        )
        .bind(period_start)
        .bind(period_end)
        .bind(max_rows)
        .fetch_all(&self.pool)
        .await?;

        rows.into_iter().map(parse_merkle_source_row).collect()
    }

    pub async fn load_payment_proof_merkle_source_rows(
        &self,
        period_start: OffsetDateTime,
        period_end: OffsetDateTime,
        max_rows: i64,
    ) -> Result<Vec<MerkleSourceRow>, ChainPgError> {
        let rows = sqlx::query(
            r#"
            SELECT
              id AS source_id,
              payment_no AS source_event_id,
              COALESCE(paid_at, updated_at, created_at) AS occurred_at,
              jsonb_build_object(
                'payment_id', id,
                'payment_no', payment_no,
                'order_id', order_id,
                'buyer_id', buyer_id,
                'seller_id', seller_id,
                'status', status,
                'amount', amount,
                'currency', currency,
                'paid_at', paid_at
              ) AS canonical_payload
            FROM payments
            WHERE COALESCE(paid_at, updated_at, created_at) >= $1
              AND COALESCE(paid_at, updated_at, created_at) < $2
            ORDER BY COALESCE(paid_at, updated_at, created_at) ASC, id ASC
            LIMIT $3
            "#,
        )
        .bind(period_start)
        .bind(period_end)
        .bind(max_rows)
        .fetch_all(&self.pool)
        .await?;

        rows.into_iter().map(parse_merkle_source_row).collect()
    }

    pub async fn load_license_state_merkle_source_rows(
        &self,
        period_start: OffsetDateTime,
        period_end: OffsetDateTime,
        max_rows: i64,
    ) -> Result<Vec<MerkleSourceRow>, ChainPgError> {
        let rows = sqlx::query(
            r#"
            SELECT
              id AS source_id,
              license_no AS source_event_id,
              COALESCE(updated_at, created_at) AS occurred_at,
              jsonb_build_object(
                'license_id', id,
                'order_id', order_id,
                'asset_id', asset_id,
                'asset_version_id', asset_version_id,
                'buyer_id', buyer_id,
                'seller_id', seller_id,
                'status', status,
                'chain_status', chain_status,
                'valid_from', valid_from,
                'valid_until', valid_until
              ) AS canonical_payload
            FROM licenses
            WHERE COALESCE(updated_at, created_at) >= $1
              AND COALESCE(updated_at, created_at) < $2
            ORDER BY COALESCE(updated_at, created_at) ASC, id ASC
            LIMIT $3
            "#,
        )
        .bind(period_start)
        .bind(period_end)
        .bind(max_rows)
        .fetch_all(&self.pool)
        .await?;

        rows.into_iter().map(parse_merkle_source_row).collect()
    }

    pub async fn load_audit_merkle_source_rows(
        &self,
        period_start: OffsetDateTime,
        period_end: OffsetDateTime,
        max_rows: i64,
    ) -> Result<Vec<MerkleSourceRow>, ChainPgError> {
        let rows = sqlx::query(
            r#"
            SELECT
              id AS source_id,
              event_hash AS source_event_id,
              created_at AS occurred_at,
              jsonb_build_object(
                'action', action,
                'resource_type', resource_type,
                'resource_id', resource_id,
                'request_id', request_id,
                'correlation_id', correlation_id,
                'event_hash', event_hash,
                'created_at', created_at,
                'payload', payload
              ) AS canonical_payload
            FROM audit_logs
            WHERE created_at >= $1
              AND created_at < $2
            ORDER BY created_at ASC, id ASC
            LIMIT $3
            "#,
        )
        .bind(period_start)
        .bind(period_end)
        .bind(max_rows)
        .fetch_all(&self.pool)
        .await?;

        rows.into_iter().map(parse_merkle_source_row).collect()
    }

    pub async fn create_license_proof(
        &self,
        input: &CreateLicenseProofInput,
    ) -> Result<Uuid, ChainPgError> {
        let mut tx = self.pool.begin().await?;
        let previous_proof_id: Option<Uuid> = sqlx::query_scalar(
            "SELECT current_chain_proof_id FROM licenses WHERE id = $1 FOR UPDATE",
        )
        .bind(input.license_id)
        .fetch_optional(&mut *tx)
        .await?
        .flatten();
        let proof_id = create_license_proof_tx(&mut tx, input).await?;

        sqlx::query(
            r#"
            UPDATE licenses
            SET chain_status = 'pending'::license_chain_status,
                current_chain_proof_id = $2,
                chain_status_updated_at = NOW(),
                chain_status_version = chain_status_version + 1,
                updated_at = NOW()
            WHERE id = $1
            "#,
        )
        .bind(input.license_id)
        .bind(proof_id)
        .execute(&mut *tx)
        .await?;

        if let Some(previous_proof_id) = previous_proof_id
            && previous_proof_id != proof_id
        {
            self.mark_proof_superseded_tx(
                &mut tx,
                previous_proof_id,
                "replaced_by_new_proof",
                Some("newer license proof superseded this proof"),
            )
            .await?;
        }

        tx.commit().await?;
        Ok(proof_id)
    }

    pub async fn lock_next_automation_action(
        &self,
    ) -> Result<Option<ChainAutomationActionRow>, ChainPgError> {
        let row = sqlx::query(
            r#"
            WITH candidate AS (
                SELECT id
                FROM chain_automation_actions
                WHERE status IN ('scheduled', 'failed')
                  AND executable_after <= NOW()
                  AND (expires_at IS NULL OR expires_at > NOW())
                ORDER BY executable_after ASC, created_at ASC
                FOR UPDATE SKIP LOCKED
                LIMIT 1
            )
            UPDATE chain_automation_actions a
            SET status='submitted',
                updated_at=NOW()
            FROM candidate
            WHERE a.id = candidate.id
              AND a.status IN ('scheduled', 'failed')
            RETURNING a.*
            "#,
        )
        .fetch_optional(&self.pool)
        .await?;

        row.map(parse_chain_automation_action_row).transpose()
    }

    pub async fn get_automation_action(
        &self,
        action_id: Uuid,
    ) -> Result<Option<ChainAutomationActionRow>, ChainPgError> {
        let row = sqlx::query("SELECT * FROM chain_automation_actions WHERE id=$1")
            .bind(action_id)
            .fetch_optional(&self.pool)
            .await?;
        row.map(parse_chain_automation_action_row).transpose()
    }

    pub async fn mark_automation_action_executed(
        &self,
        action_id: Uuid,
        tx_hash: &str,
    ) -> Result<(), ChainPgError> {
        sqlx::query(
            r#"
            UPDATE chain_automation_actions
            SET status='executed',
                tx_hash=$2,
                updated_at=NOW()
            WHERE id=$1
              AND status='submitted'
            "#,
        )
        .bind(action_id)
        .bind(tx_hash)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn mark_automation_action_failed(
        &self,
        action_id: Uuid,
        tx_hash: Option<&str>,
    ) -> Result<(), ChainPgError> {
        sqlx::query(
            r#"
            UPDATE chain_automation_actions
            SET status='failed',
                tx_hash=COALESCE($2, tx_hash),
                updated_at=NOW()
            WHERE id=$1
              AND status IN ('submitted', 'scheduled')
            "#,
        )
        .bind(action_id)
        .bind(tx_hash)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn get_chain_proof(&self, proof_id: Uuid) -> Result<ChainProofRecord, ChainPgError> {
        let row = sqlx::query(
            r#"
            SELECT
                id, domain, subject_id, subject_version,
                proof_type, proof_hash, payload_hash, status,
                chain_id, contract_address, tx_hash,
                block_number, block_hash, confirmations,
                error_code, error_message, retry_count,
                idempotency_key, created_at,
                submitted_at, confirmed_at, failed_at, updated_at
            FROM chain_proof_records
            WHERE id = $1
            "#,
        )
        .bind(proof_id)
        .fetch_one(&self.pool)
        .await?;

        ChainProofRecord::from_row(row)
    }

    pub async fn get_latest_license_proof(
        &self,
        license_id: Uuid,
    ) -> Result<Option<ChainProofRecord>, ChainPgError> {
        let row = sqlx::query(
            r#"
            SELECT
                id, domain, subject_id, subject_version,
                proof_type, proof_hash, payload_hash, status,
                chain_id, contract_address, tx_hash,
                block_number, block_hash, confirmations,
                error_code, error_message, retry_count,
                idempotency_key, created_at,
                submitted_at, confirmed_at, failed_at, updated_at
            FROM chain_proof_records
            WHERE domain = 'license'
              AND subject_id = $1
            ORDER BY created_at DESC
            LIMIT 1
            "#,
        )
        .bind(license_id)
        .fetch_optional(&self.pool)
        .await?;

        row.map(ChainProofRecord::from_row).transpose()
    }

    pub async fn mark_proof_submitted(
        &self,
        proof_id: Uuid,
        chain_id: i64,
        contract_address: &str,
        tx_hash: &str,
    ) -> Result<(), ChainPgError> {
        let mut tx = self.pool.begin().await?;
        self.update_proof_status_tx(
            &mut tx,
            proof_id,
            Some("pending"),
            "submitted",
            None,
            None,
            Some(serde_json::json!({"tx_hash": tx_hash})),
        )
        .await?;

        sqlx::query(
            r#"
            UPDATE chain_proof_records
            SET chain_id = $2,
                contract_address = $3,
                tx_hash = $4,
                submitted_at = NOW(),
                updated_at = NOW()
            WHERE id = $1
            "#,
        )
        .bind(proof_id)
        .bind(chain_id)
        .bind(contract_address)
        .bind(tx_hash)
        .execute(&mut *tx)
        .await?;

        self.update_license_projection_status_tx(&mut tx, proof_id, "submitted")
            .await?;

        tx.commit().await?;
        Ok(())
    }

    pub async fn mark_proof_confirmed(
        &self,
        proof_id: Uuid,
        block_number: i64,
        block_hash: Option<&str>,
        confirmations: i32,
    ) -> Result<(), ChainPgError> {
        let mut tx = self.pool.begin().await?;
        self.update_proof_status_tx(
            &mut tx,
            proof_id,
            Some("submitted"),
            "confirmed",
            None,
            None,
            Some(serde_json::json!({
                "block_number": block_number,
                "block_hash": block_hash,
                "confirmations": confirmations,
            })),
        )
        .await?;

        sqlx::query(
            r#"
            UPDATE chain_proof_records
            SET block_number = $2,
                block_hash = $3,
                confirmations = $4,
                confirmed_at = NOW(),
                updated_at = NOW()
            WHERE id = $1
            "#,
        )
        .bind(proof_id)
        .bind(block_number)
        .bind(block_hash)
        .bind(confirmations)
        .execute(&mut *tx)
        .await?;

        self.update_license_projection_status_tx(&mut tx, proof_id, "confirmed")
            .await?;

        tx.commit().await?;
        Ok(())
    }

    pub async fn mark_proof_failed(
        &self,
        proof_id: Uuid,
        error_code: &str,
        error_message: &str,
    ) -> Result<(), ChainPgError> {
        let mut tx = self.pool.begin().await?;
        self.update_proof_status_tx(
            &mut tx,
            proof_id,
            None,
            "failed",
            Some(error_code),
            Some(error_message),
            Some(serde_json::json!({
                "error_code": error_code,
                "error_message": error_message,
            })),
        )
        .await?;

        sqlx::query(
            r#"
            UPDATE chain_proof_records
            SET error_code = $2,
                error_message = $3,
                failed_at = NOW(),
                retry_count = retry_count + 1,
                updated_at = NOW()
            WHERE id = $1
            "#,
        )
        .bind(proof_id)
        .bind(error_code)
        .bind(error_message)
        .execute(&mut *tx)
        .await?;

        self.update_license_projection_status_tx(&mut tx, proof_id, "failed")
            .await?;

        tx.commit().await?;
        Ok(())
    }

    pub async fn mark_proof_reorged(
        &self,
        proof_id: Uuid,
        reason: &str,
        message: Option<&str>,
    ) -> Result<(), ChainPgError> {
        let mut tx = self.pool.begin().await?;
        self.mark_proof_reorged_tx(&mut tx, proof_id, reason, message)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn mark_proof_superseded(
        &self,
        proof_id: Uuid,
        reason: &str,
        message: Option<&str>,
    ) -> Result<(), ChainPgError> {
        let mut tx = self.pool.begin().await?;
        self.mark_proof_superseded_tx(&mut tx, proof_id, reason, message)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn apply_license_chain_projection_event(
        &self,
        event_id: Uuid,
        event_type: &str,
        license_id: Uuid,
        proof_id: Option<Uuid>,
        chain_status: &str,
        payload: &Value,
    ) -> Result<bool, ChainPgError> {
        let mut tx = self.pool.begin().await?;

        let inserted = sqlx::query_scalar::<_, Uuid>(
            r#"
            INSERT INTO license_chain_projection_events (
                id, event_id, event_type, license_id, proof_id, chain_status, payload,
                applied, skipped_reason, processed_at, created_at
            ) VALUES (
                gen_random_uuid(), $1, $2, $3, $4, $5::license_chain_status, $6,
                false, NULL, NOW(), NOW()
            )
            ON CONFLICT (event_id) DO NOTHING
            RETURNING id
            "#,
        )
        .bind(event_id)
        .bind(event_type)
        .bind(license_id)
        .bind(proof_id)
        .bind(chain_status)
        .bind(payload)
        .fetch_optional(&mut *tx)
        .await?;

        if inserted.is_none() {
            tx.commit().await?;
            return Ok(false);
        }

        let license_row = sqlx::query(
            r#"
            SELECT current_chain_proof_id, chain_status::text AS chain_status
            FROM licenses
            WHERE id = $1
            FOR UPDATE
            "#,
        )
        .bind(license_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(license_row) = license_row else {
            return Err(ChainPgError::NotFound(format!(
                "license {license_id} not found"
            )));
        };

        let current_proof: Option<Uuid> = license_row.try_get("current_chain_proof_id")?;
        let current_status: String = license_row.try_get("chain_status")?;

        if let (Some(existing), Some(incoming)) = (current_proof, proof_id)
            && existing != incoming
        {
            sqlx::query(
                r#"
                UPDATE license_chain_projection_events
                SET applied = false, skipped_reason = 'proof_mismatch', processed_at = NOW()
                WHERE event_id = $1
                "#,
            )
            .bind(event_id)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            return Ok(true);
        }

        let target_proof = proof_id.or(current_proof);
        let changed = current_status != chain_status || current_proof != target_proof;

        sqlx::query(
            r#"
            UPDATE licenses
            SET chain_status = $2::license_chain_status,
                current_chain_proof_id = $3,
                chain_status_updated_at = CASE WHEN $4 THEN NOW() ELSE chain_status_updated_at END,
                chain_status_version = chain_status_version + CASE WHEN $4 THEN 1 ELSE 0 END,
                updated_at = CASE WHEN $4 THEN NOW() ELSE updated_at END
            WHERE id = $1
            "#,
        )
        .bind(license_id)
        .bind(chain_status)
        .bind(target_proof)
        .bind(changed)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            r#"
            UPDATE license_chain_projection_events
            SET applied = true,
                skipped_reason = CASE WHEN $2 THEN NULL ELSE 'noop_same_state' END,
                processed_at = NOW()
            WHERE event_id = $1
            "#,
        )
        .bind(event_id)
        .bind(changed)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(true)
    }

    async fn update_proof_status_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        proof_id: Uuid,
        from_status: Option<&str>,
        to_status: &str,
        error_code: Option<&str>,
        error_message: Option<&str>,
        metadata: Option<Value>,
    ) -> Result<(), ChainPgError> {
        let rows = if let Some(from_status) = from_status {
            sqlx::query(
                "UPDATE chain_proof_records SET status=$2, updated_at=NOW() WHERE id=$1 AND status=$3",
            )
            .bind(proof_id)
            .bind(to_status)
            .bind(from_status)
            .execute(&mut **tx)
            .await?
            .rows_affected()
        } else {
            sqlx::query("UPDATE chain_proof_records SET status=$2, updated_at=NOW() WHERE id=$1")
                .bind(proof_id)
                .bind(to_status)
                .execute(&mut **tx)
                .await?
                .rows_affected()
        };

        if rows == 0 {
            return Err(ChainPgError::InvalidState(format!(
                "proof {proof_id} cannot transition to {to_status}"
            )));
        }

        sqlx::query(
            r#"
            INSERT INTO chain_proof_status_events (
                id, proof_id, from_status, to_status, reason, metadata, created_at
            ) VALUES (
                gen_random_uuid(), $1, $2, $3, $4, $5, NOW()
            )
            "#,
        )
        .bind(proof_id)
        .bind(from_status)
        .bind(to_status)
        .bind(error_code.or(error_message))
        .bind(metadata)
        .execute(&mut **tx)
        .await?;

        Ok(())
    }

    async fn mark_proof_reorged_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        proof_id: Uuid,
        reason: &str,
        message: Option<&str>,
    ) -> Result<(), ChainPgError> {
        let from_status = self.current_proof_status_tx(tx, proof_id).await?;
        let Some(from_status) = from_status else {
            return Err(ChainPgError::NotFound(format!(
                "proof {proof_id} not found"
            )));
        };
        if from_status == "reorged" {
            return Ok(());
        }

        let detail = message.unwrap_or(reason);
        self.update_proof_status_tx(
            tx,
            proof_id,
            Some(from_status.as_str()),
            "reorged",
            Some(reason),
            Some(detail),
            Some(serde_json::json!({
                "error_code": reason,
                "error_message": detail,
            })),
        )
        .await?;

        sqlx::query(
            r#"
            UPDATE chain_proof_records
            SET error_code = $2,
                error_message = $3,
                failed_at = NOW(),
                updated_at = NOW()
            WHERE id = $1
            "#,
        )
        .bind(proof_id)
        .bind(reason)
        .bind(detail)
        .execute(&mut **tx)
        .await?;

        self.update_license_projection_status_tx(tx, proof_id, "reorged")
            .await?;
        Ok(())
    }

    async fn mark_proof_superseded_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        proof_id: Uuid,
        reason: &str,
        message: Option<&str>,
    ) -> Result<(), ChainPgError> {
        let from_status = self.current_proof_status_tx(tx, proof_id).await?;
        let Some(from_status) = from_status else {
            return Err(ChainPgError::NotFound(format!(
                "proof {proof_id} not found"
            )));
        };
        if from_status == "superseded" {
            return Ok(());
        }

        self.update_proof_status_tx(
            tx,
            proof_id,
            Some(from_status.as_str()),
            "superseded",
            Some(reason),
            message,
            Some(serde_json::json!({
                "reason": reason,
                "message": message,
            })),
        )
        .await?;

        sqlx::query(
            r#"
            UPDATE chain_proof_records
            SET updated_at = NOW()
            WHERE id = $1
            "#,
        )
        .bind(proof_id)
        .execute(&mut **tx)
        .await?;

        self.update_license_projection_status_tx(tx, proof_id, "superseded")
            .await?;
        Ok(())
    }

    async fn current_proof_status_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        proof_id: Uuid,
    ) -> Result<Option<String>, ChainPgError> {
        let status =
            sqlx::query_scalar::<_, String>("SELECT status FROM chain_proof_records WHERE id = $1")
                .bind(proof_id)
                .fetch_optional(&mut **tx)
                .await?;
        Ok(status)
    }

    async fn update_license_projection_status_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        proof_id: Uuid,
        chain_status: &str,
    ) -> Result<(), ChainPgError> {
        sqlx::query(
            r#"
            UPDATE licenses
            SET chain_status = $2::license_chain_status,
                chain_status_updated_at = NOW(),
                chain_status_version = chain_status_version + 1,
                updated_at = NOW()
            WHERE current_chain_proof_id = $1
            "#,
        )
        .bind(proof_id)
        .bind(chain_status)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }
}

fn parse_chain_anchor_job_row(
    row: sqlx::postgres::PgRow,
) -> Result<ChainAnchorJobRow, ChainPgError> {
    Ok(ChainAnchorJobRow {
        id: row.try_get("id")?,
        anchor_id: row.try_get("anchor_id")?,
        network_id: row.try_get("network_id")?,
        job_type: row.try_get("job_type")?,
        priority: row.try_get("priority")?,
        status: row.try_get("status")?,
        payload: row.try_get("payload")?,
        idempotency_key: row.try_get("idempotency_key")?,
        scheduled_at: row.try_get("scheduled_at")?,
        locked_by: row.try_get("locked_by")?,
        locked_until: row.try_get("locked_until")?,
        attempts: row.try_get("attempts")?,
        max_attempts: row.try_get("max_attempts")?,
        next_retry_at: row.try_get("next_retry_at")?,
        last_error: row.try_get("last_error")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn parse_chain_transaction_row(
    row: sqlx::postgres::PgRow,
) -> Result<ChainTransactionRow, ChainPgError> {
    Ok(ChainTransactionRow {
        id: row.try_get("id")?,
        anchor_id: row.try_get("anchor_id")?,
        job_id: row.try_get("job_id")?,
        network_id: row.try_get("network_id")?,
        from_address: row.try_get("from_address")?,
        to_address: row.try_get("to_address")?,
        nonce: row.try_get("nonce")?,
        tx_hash: row.try_get("tx_hash")?,
        method_name: row.try_get("method_name")?,
        status: row.try_get("status")?,
        block_number: row.try_get("block_number")?,
        block_hash: row.try_get("block_hash")?,
        revert_reason: row.try_get("revert_reason")?,
        submitted_at: row.try_get("submitted_at")?,
        confirmed_at: row.try_get("confirmed_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn parse_chain_automation_action_row(
    row: sqlx::postgres::PgRow,
) -> Result<ChainAutomationActionRow, ChainPgError> {
    Ok(ChainAutomationActionRow {
        id: row.try_get("id")?,
        network_id: row.try_get("network_id")?,
        action_type: row.try_get("action_type")?,
        target_type: row.try_get("target_type")?,
        target_id: row.try_get("target_id")?,
        target_uid_hash: row.try_get("target_uid_hash")?,
        payload: row.try_get("payload")?,
        payload_hash: row.try_get("payload_hash")?,
        status: row.try_get("status")?,
        executable_after: row.try_get("executable_after")?,
        expires_at: row.try_get("expires_at")?,
        anchor_id: row.try_get("anchor_id")?,
        tx_hash: row.try_get("tx_hash")?,
        idempotency_key: row.try_get("idempotency_key")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn parse_merkle_source_row(row: sqlx::postgres::PgRow) -> Result<MerkleSourceRow, ChainPgError> {
    Ok(MerkleSourceRow {
        source_id: row.try_get("source_id")?,
        source_event_id: row.try_get("source_event_id")?,
        occurred_at: row.try_get("occurred_at")?,
        canonical_payload: row.try_get("canonical_payload")?,
    })
}

async fn create_license_proof_tx(
    tx: &mut Transaction<'_, Postgres>,
    input: &CreateLicenseProofInput,
) -> Result<Uuid, ChainPgError> {
    let row = sqlx::query(
        r#"
        INSERT INTO chain_proof_records (
            domain, subject_id, subject_version,
            proof_type, proof_hash, payload_hash,
            status, idempotency_key,
            created_at, updated_at
        ) VALUES (
            'license', $1, $2,
            $3, $4, $5,
            'pending', $6,
            NOW(), NOW()
        )
        ON CONFLICT (idempotency_key)
        DO UPDATE SET updated_at = NOW()
        RETURNING id
        "#,
    )
    .bind(input.license_id)
    .bind(input.subject_version)
    .bind(&input.proof_type)
    .bind(&input.proof_hash)
    .bind(&input.payload_hash)
    .bind(&input.idempotency_key)
    .fetch_one(&mut **tx)
    .await?;
    let proof_id: Uuid = row.try_get("id")?;

    sqlx::query(
        r#"
        INSERT INTO chain_proof_status_events (
            id, proof_id, from_status, to_status, reason, metadata, created_at
        ) VALUES (
            gen_random_uuid(), $1, NULL, 'pending', NULL, '{}'::jsonb, NOW()
        )
        "#,
    )
    .bind(proof_id)
    .execute(&mut **tx)
    .await?;

    Ok(proof_id)
}

#[cfg(test)]
mod tests {
    use super::ChainAnchorJobStatus;

    #[test]
    fn chain_job_status_values_are_stable() {
        assert_eq!(ChainAnchorJobStatus::Pending.as_str(), "pending");
        assert_eq!(ChainAnchorJobStatus::Locked.as_str(), "locked");
        assert_eq!(ChainAnchorJobStatus::Submitted.as_str(), "submitted");
        assert_eq!(ChainAnchorJobStatus::Confirmed.as_str(), "confirmed");
        assert_eq!(ChainAnchorJobStatus::Retrying.as_str(), "retrying");
        assert_eq!(ChainAnchorJobStatus::Failed.as_str(), "failed");
        assert_eq!(ChainAnchorJobStatus::Dead.as_str(), "dead");
        assert_eq!(ChainAnchorJobStatus::Cancelled.as_str(), "cancelled");
    }
}
