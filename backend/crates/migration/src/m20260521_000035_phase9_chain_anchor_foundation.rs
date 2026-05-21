use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            CREATE TABLE IF NOT EXISTS chain_networks (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                chain_key TEXT NOT NULL UNIQUE,
                chain_id BIGINT NOT NULL UNIQUE,
                name TEXT NOT NULL,
                rpc_url TEXT NOT NULL,
                explorer_base_url TEXT NULL,
                environment TEXT NOT NULL CHECK (environment IN ('local','testnet','mainnet')),
                status TEXT NOT NULL CHECK (status IN ('active','disabled')),
                finality_confirmations INT NOT NULL DEFAULT 1,
                tx_timeout_seconds INT NOT NULL DEFAULT 120,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );

            CREATE TABLE IF NOT EXISTS chain_contracts (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                contract_key TEXT NOT NULL UNIQUE,
                contract_name TEXT NOT NULL,
                contract_version TEXT NOT NULL,
                abi_json JSONB NOT NULL,
                bytecode_hash TEXT NULL,
                source_hash TEXT NULL,
                compiler_version TEXT NULL,
                status TEXT NOT NULL CHECK (status IN ('draft','active','deprecated')),
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );

            CREATE TABLE IF NOT EXISTS chain_contract_deployments (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                network_id UUID NOT NULL REFERENCES chain_networks(id),
                contract_id UUID NOT NULL REFERENCES chain_contracts(id),
                address TEXT NOT NULL,
                deployer_address TEXT NOT NULL,
                deploy_tx_hash TEXT NOT NULL,
                deploy_block_number BIGINT NULL,
                constructor_args JSONB NOT NULL DEFAULT '{}'::jsonb,
                deployment_artifact JSONB NOT NULL DEFAULT '{}'::jsonb,
                status TEXT NOT NULL CHECK (status IN ('pending','deployed','verified','failed','deprecated')),
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                UNIQUE (network_id, contract_id, address)
            );
            CREATE INDEX IF NOT EXISTS idx_chain_contract_deployments_network
              ON chain_contract_deployments(network_id, status);

            CREATE TABLE IF NOT EXISTS chain_anchors (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                network_id UUID NOT NULL REFERENCES chain_networks(id),
                anchor_type TEXT NOT NULL CHECK (anchor_type IN (
                    'data_asset','data_version','quality_profile','order_payment','license',
                    'access_grant','download_delivery','api_usage_batch','download_usage_batch',
                    'audit_batch','dispute_evidence','automation_action'
                )),
                subject_type TEXT NOT NULL,
                subject_id UUID NOT NULL,
                subject_uid_hash TEXT NOT NULL,
                payload_hash TEXT NOT NULL,
                merkle_root TEXT NULL,
                manifest_hash TEXT NULL,
                contract_key TEXT NOT NULL,
                contract_address TEXT NOT NULL,
                contract_method TEXT NOT NULL,
                status TEXT NOT NULL CHECK (status IN ('pending','submitted','confirmed','failed','superseded','skipped')),
                tx_hash TEXT NULL,
                block_number BIGINT NULL,
                block_hash TEXT NULL,
                log_index BIGINT NULL,
                confirmations INT NOT NULL DEFAULT 0,
                anchored_at TIMESTAMPTZ NULL,
                failure_code TEXT NULL,
                failure_message TEXT NULL,
                idempotency_key TEXT NOT NULL UNIQUE,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );
            CREATE INDEX IF NOT EXISTS idx_chain_anchors_subject ON chain_anchors(subject_type, subject_id);
            CREATE INDEX IF NOT EXISTS idx_chain_anchors_type_status ON chain_anchors(anchor_type, status);
            CREATE INDEX IF NOT EXISTS idx_chain_anchors_tx_hash ON chain_anchors(tx_hash);

            CREATE TABLE IF NOT EXISTS chain_anchor_jobs (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                anchor_id UUID NULL REFERENCES chain_anchors(id),
                network_id UUID NOT NULL REFERENCES chain_networks(id),
                job_type TEXT NOT NULL CHECK (job_type IN (
                    'anchor_data_asset','anchor_data_version','anchor_quality_profile','anchor_license',
                    'anchor_access_grant','anchor_download_proof','anchor_usage_batch','anchor_audit_batch',
                    'anchor_dispute_evidence','execute_automation_action','sync_receipt','sync_contract_events'
                )),
                priority INT NOT NULL DEFAULT 100,
                status TEXT NOT NULL CHECK (status IN ('pending','locked','submitted','confirmed','retrying','failed','dead','cancelled')),
                payload JSONB NOT NULL,
                idempotency_key TEXT NOT NULL UNIQUE,
                scheduled_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                locked_by TEXT NULL,
                locked_until TIMESTAMPTZ NULL,
                attempts INT NOT NULL DEFAULT 0,
                max_attempts INT NOT NULL DEFAULT 10,
                next_retry_at TIMESTAMPTZ NULL,
                last_error TEXT NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );
            CREATE INDEX IF NOT EXISTS idx_chain_anchor_jobs_ready
              ON chain_anchor_jobs(status, scheduled_at, priority);
            CREATE INDEX IF NOT EXISTS idx_chain_anchor_jobs_retry
              ON chain_anchor_jobs(status, next_retry_at);

            CREATE TABLE IF NOT EXISTS chain_transactions (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                network_id UUID NOT NULL REFERENCES chain_networks(id),
                anchor_id UUID NULL REFERENCES chain_anchors(id),
                job_id UUID NULL REFERENCES chain_anchor_jobs(id),
                from_address TEXT NOT NULL,
                to_address TEXT NOT NULL,
                nonce BIGINT NOT NULL,
                tx_hash TEXT NOT NULL UNIQUE,
                method_name TEXT NOT NULL,
                calldata_hash TEXT NOT NULL,
                value_wei NUMERIC(78, 0) NOT NULL DEFAULT 0,
                gas_limit NUMERIC(78, 0) NULL,
                max_fee_per_gas NUMERIC(78, 0) NULL,
                max_priority_fee_per_gas NUMERIC(78, 0) NULL,
                status TEXT NOT NULL CHECK (status IN ('created','submitted','confirmed','failed','replaced','dropped','timeout')),
                block_number BIGINT NULL,
                block_hash TEXT NULL,
                transaction_index BIGINT NULL,
                receipt JSONB NULL,
                revert_reason TEXT NULL,
                submitted_at TIMESTAMPTZ NULL,
                confirmed_at TIMESTAMPTZ NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                UNIQUE (network_id, from_address, nonce)
            );
            CREATE INDEX IF NOT EXISTS idx_chain_transactions_status
              ON chain_transactions(status, created_at);
            CREATE INDEX IF NOT EXISTS idx_chain_transactions_anchor
              ON chain_transactions(anchor_id);

            CREATE TABLE IF NOT EXISTS chain_transaction_attempts (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                transaction_id UUID NOT NULL REFERENCES chain_transactions(id) ON DELETE CASCADE,
                attempt_no INT NOT NULL,
                tx_hash TEXT NOT NULL UNIQUE,
                gas_limit NUMERIC(78, 0) NULL,
                max_fee_per_gas NUMERIC(78, 0) NULL,
                max_priority_fee_per_gas NUMERIC(78, 0) NULL,
                status TEXT NOT NULL CHECK (status IN ('submitted','confirmed','failed','replaced','dropped')),
                error_message TEXT NULL,
                submitted_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                confirmed_at TIMESTAMPTZ NULL,
                UNIQUE (transaction_id, attempt_no)
            );

            CREATE TABLE IF NOT EXISTS chain_contract_events (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                network_id UUID NOT NULL REFERENCES chain_networks(id),
                contract_address TEXT NOT NULL,
                contract_key TEXT NOT NULL,
                event_name TEXT NOT NULL,
                event_signature TEXT NOT NULL,
                tx_hash TEXT NOT NULL,
                block_number BIGINT NOT NULL,
                block_hash TEXT NOT NULL,
                log_index BIGINT NOT NULL,
                decoded_args JSONB NOT NULL,
                raw_log JSONB NOT NULL,
                matched_anchor_id UUID NULL REFERENCES chain_anchors(id),
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                UNIQUE (network_id, tx_hash, log_index),
                UNIQUE (tx_hash, log_index)
            );
            CREATE INDEX IF NOT EXISTS idx_chain_contract_events_name
              ON chain_contract_events(event_name, block_number DESC);

            CREATE TABLE IF NOT EXISTS chain_merkle_batches (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                network_id UUID NOT NULL REFERENCES chain_networks(id),
                batch_type TEXT NOT NULL CHECK (batch_type IN ('api_usage','download_usage','audit_log','license_state','payment_proof')),
                period_start TIMESTAMPTZ NOT NULL,
                period_end TIMESTAMPTZ NOT NULL,
                source_table TEXT NOT NULL,
                source_filter JSONB NOT NULL DEFAULT '{}'::jsonb,
                source_filter_hash TEXT NOT NULL,
                leaf_count INT NOT NULL,
                merkle_root TEXT NOT NULL,
                manifest_hash TEXT NOT NULL,
                status TEXT NOT NULL CHECK (status IN ('created','anchoring','anchored','failed')),
                anchor_id UUID NULL REFERENCES chain_anchors(id),
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                anchored_at TIMESTAMPTZ NULL,
                UNIQUE (batch_type, period_start, period_end, source_filter_hash)
            );
            CREATE INDEX IF NOT EXISTS idx_chain_merkle_batches_status
              ON chain_merkle_batches(status, created_at);

            CREATE TABLE IF NOT EXISTS chain_merkle_leaves (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                batch_id UUID NOT NULL REFERENCES chain_merkle_batches(id) ON DELETE CASCADE,
                leaf_index INT NOT NULL,
                leaf_hash TEXT NOT NULL,
                source_table TEXT NOT NULL,
                source_id UUID NOT NULL,
                source_event_id TEXT NULL,
                canonical_payload JSONB NOT NULL,
                proof JSONB NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                UNIQUE (batch_id, leaf_index),
                UNIQUE (batch_id, leaf_hash)
            );
            CREATE INDEX IF NOT EXISTS idx_chain_merkle_leaves_source
              ON chain_merkle_leaves(source_table, source_id);

            CREATE TABLE IF NOT EXISTS chain_automation_actions (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                network_id UUID NOT NULL REFERENCES chain_networks(id),
                action_type TEXT NOT NULL CHECK (action_type IN (
                    'expire_license','exhaust_grant','suspend_asset_grants',
                    'revoke_disputed_license','anchor_usage_batch','anchor_audit_batch'
                )),
                target_type TEXT NOT NULL,
                target_id UUID NOT NULL,
                target_uid_hash TEXT NOT NULL,
                payload JSONB NOT NULL,
                payload_hash TEXT NOT NULL,
                status TEXT NOT NULL CHECK (status IN ('scheduled','submitted','executed','failed','cancelled','expired')),
                executable_after TIMESTAMPTZ NOT NULL,
                expires_at TIMESTAMPTZ NULL,
                anchor_id UUID NULL REFERENCES chain_anchors(id),
                tx_hash TEXT NULL,
                idempotency_key TEXT NOT NULL UNIQUE,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );

            CREATE TABLE IF NOT EXISTS chain_nonce_locks (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                network_id UUID NOT NULL REFERENCES chain_networks(id),
                wallet_address TEXT NOT NULL,
                next_nonce BIGINT NOT NULL,
                locked_by TEXT NULL,
                locked_until TIMESTAMPTZ NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                UNIQUE (network_id, wallet_address)
            );

            CREATE TABLE IF NOT EXISTS chain_wallets (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                wallet_key TEXT NOT NULL UNIQUE,
                network_id UUID NOT NULL REFERENCES chain_networks(id),
                address TEXT NOT NULL,
                purpose TEXT NOT NULL CHECK (purpose IN ('deployer','anchor','automation','event_listener')),
                kms_key_ref TEXT NULL,
                encrypted_private_key TEXT NULL,
                status TEXT NOT NULL CHECK (status IN ('active','disabled','rotated')),
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                UNIQUE (network_id, address, purpose)
            );

            CREATE TABLE IF NOT EXISTS chain_anchor_policies (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                anchor_type TEXT NOT NULL UNIQUE,
                enabled BOOLEAN NOT NULL DEFAULT true,
                strategy TEXT NOT NULL CHECK (strategy IN ('immediate','batch','manual','disabled')),
                batch_window_seconds INT NULL,
                min_batch_size INT NULL,
                max_batch_size INT NULL,
                target_contract_key TEXT NOT NULL,
                target_method TEXT NOT NULL,
                priority INT NOT NULL DEFAULT 100,
                config JSONB NOT NULL DEFAULT '{}'::jsonb,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );

            CREATE TABLE IF NOT EXISTS chain_proof_records (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                domain TEXT NOT NULL,
                subject_id UUID NOT NULL,
                subject_version BIGINT NOT NULL,
                proof_type TEXT NOT NULL,
                proof_hash TEXT NOT NULL,
                payload_hash TEXT NOT NULL,
                status TEXT NOT NULL CHECK (status IN ('pending','submitted','confirmed','failed','reorged','superseded')),
                chain_id BIGINT NULL,
                contract_address TEXT NULL,
                tx_hash TEXT NULL,
                block_number BIGINT NULL,
                block_hash TEXT NULL,
                confirmations INTEGER NOT NULL DEFAULT 0,
                error_code TEXT NULL,
                error_message TEXT NULL,
                retry_count INTEGER NOT NULL DEFAULT 0,
                idempotency_key TEXT NOT NULL UNIQUE,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                submitted_at TIMESTAMPTZ NULL,
                confirmed_at TIMESTAMPTZ NULL,
                failed_at TIMESTAMPTZ NULL,
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );
            CREATE INDEX IF NOT EXISTS idx_chain_proof_records_subject
              ON chain_proof_records(domain, subject_id, subject_version DESC);

            CREATE TABLE IF NOT EXISTS chain_proof_status_events (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                proof_id UUID NOT NULL REFERENCES chain_proof_records(id) ON DELETE CASCADE,
                from_status TEXT NULL,
                to_status TEXT NOT NULL,
                reason TEXT NULL,
                metadata JSONB NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );
            CREATE INDEX IF NOT EXISTS idx_chain_proof_status_events_proof_created
              ON chain_proof_status_events(proof_id, created_at DESC);

            ALTER TYPE license_chain_status ADD VALUE IF NOT EXISTS 'reorged';
            ALTER TYPE license_chain_status ADD VALUE IF NOT EXISTS 'superseded';

            ALTER TABLE licenses
              ADD COLUMN IF NOT EXISTS current_chain_proof_id UUID NULL REFERENCES chain_proof_records(id),
              ADD COLUMN IF NOT EXISTS chain_status_updated_at TIMESTAMPTZ NULL,
              ADD COLUMN IF NOT EXISTS chain_status_version BIGINT NOT NULL DEFAULT 0;

            CREATE INDEX IF NOT EXISTS idx_licenses_current_chain_proof_id
              ON licenses(current_chain_proof_id);
            "#,
        )
        .await
        .map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            ALTER TABLE licenses DROP COLUMN IF EXISTS current_chain_proof_id;
            ALTER TABLE licenses DROP COLUMN IF EXISTS chain_status_updated_at;
            ALTER TABLE licenses DROP COLUMN IF EXISTS chain_status_version;

            DROP TABLE IF EXISTS chain_proof_status_events;
            DROP TABLE IF EXISTS chain_proof_records;
            DROP TABLE IF EXISTS chain_anchor_policies;
            DROP TABLE IF EXISTS chain_wallets;
            DROP TABLE IF EXISTS chain_nonce_locks;
            DROP TABLE IF EXISTS chain_automation_actions;
            DROP TABLE IF EXISTS chain_merkle_leaves;
            DROP TABLE IF EXISTS chain_merkle_batches;
            DROP TABLE IF EXISTS chain_contract_events;
            DROP TABLE IF EXISTS chain_transaction_attempts;
            DROP TABLE IF EXISTS chain_transactions;
            DROP TABLE IF EXISTS chain_anchor_jobs;
            DROP TABLE IF EXISTS chain_anchors;
            DROP TABLE IF EXISTS chain_contract_deployments;
            DROP TABLE IF EXISTS chain_contracts;
            DROP TABLE IF EXISTS chain_networks;
            "#,
        )
        .await
        .map(|_| ())
    }
}
