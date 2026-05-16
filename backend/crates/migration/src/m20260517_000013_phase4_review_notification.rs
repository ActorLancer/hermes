use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            CREATE TABLE IF NOT EXISTS asset_review_requests (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                asset_id UUID NOT NULL REFERENCES data_assets(id),
                asset_version_id UUID NOT NULL REFERENCES data_asset_versions(id),
                seller_id UUID NOT NULL REFERENCES users(id),
                review_round INTEGER NOT NULL DEFAULT 1,
                status TEXT NOT NULL DEFAULT 'pending_review',
                submitted_by UUID NOT NULL REFERENCES users(id),
                submitted_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                reviewer_id UUID NULL REFERENCES users(id),
                assigned_at TIMESTAMPTZ NULL,
                started_at TIMESTAMPTZ NULL,
                decided_at TIMESTAMPTZ NULL,
                decision_reason TEXT NULL,
                change_requirements JSONB NULL,
                asset_snapshot JSONB NOT NULL DEFAULT '{}'::jsonb,
                quality_snapshot JSONB NULL,
                content_hash TEXT NULL,
                metadata_hash TEXT NULL,
                quality_report_hash TEXT NULL,
                request_hash TEXT NOT NULL,
                idempotency_key TEXT NULL,
                version BIGINT NOT NULL DEFAULT 0,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                CONSTRAINT ck_asset_review_requests_status CHECK (
                    status IN ('pending_review', 'in_review', 'approved', 'rejected', 'changes_requested', 'cancelled')
                ),
                CONSTRAINT ck_asset_review_reason_required CHECK (
                    (
                        status IN ('rejected', 'changes_requested')
                        AND decision_reason IS NOT NULL
                        AND LENGTH(TRIM(decision_reason)) > 0
                    )
                    OR status NOT IN ('rejected', 'changes_requested')
                )
            );

            CREATE INDEX IF NOT EXISTS idx_asset_review_requests_asset_id
              ON asset_review_requests(asset_id);

            CREATE INDEX IF NOT EXISTS idx_asset_review_requests_seller_status
              ON asset_review_requests(seller_id, status, created_at DESC);

            CREATE INDEX IF NOT EXISTS idx_asset_review_requests_status_created
              ON asset_review_requests(status, created_at DESC);

            CREATE INDEX IF NOT EXISTS idx_asset_review_requests_reviewer_status
              ON asset_review_requests(reviewer_id, status, created_at DESC);

            CREATE UNIQUE INDEX IF NOT EXISTS uq_asset_review_active_asset
              ON asset_review_requests(asset_id)
              WHERE status IN ('pending_review', 'in_review');

            CREATE UNIQUE INDEX IF NOT EXISTS uq_asset_review_idempotency
              ON asset_review_requests(seller_id, asset_id, idempotency_key)
              WHERE idempotency_key IS NOT NULL;

            CREATE TABLE IF NOT EXISTS asset_review_events (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                review_request_id UUID NOT NULL REFERENCES asset_review_requests(id),
                asset_id UUID NOT NULL REFERENCES data_assets(id),
                asset_version_id UUID NOT NULL REFERENCES data_asset_versions(id),
                actor_id UUID NOT NULL REFERENCES users(id),
                actor_role TEXT NOT NULL,
                action TEXT NOT NULL,
                from_status TEXT NULL,
                to_status TEXT NULL,
                comment TEXT NULL,
                metadata JSONB NOT NULL DEFAULT '{}'::jsonb,
                event_hash TEXT NOT NULL,
                correlation_id UUID NULL,
                request_id UUID NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                CONSTRAINT ck_asset_review_events_action CHECK (
                    action IN ('submitted', 'assigned', 'started', 'approved', 'rejected', 'changes_requested', 'cancelled', 'resubmitted')
                )
            );

            CREATE INDEX IF NOT EXISTS idx_asset_review_events_request
              ON asset_review_events(review_request_id, created_at ASC);

            CREATE INDEX IF NOT EXISTS idx_asset_review_events_asset
              ON asset_review_events(asset_id, created_at DESC);

            CREATE UNIQUE INDEX IF NOT EXISTS uq_asset_review_events_hash
              ON asset_review_events(event_hash);

            CREATE TABLE IF NOT EXISTS notifications (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                user_id UUID NOT NULL REFERENCES users(id),
                notification_type TEXT NOT NULL,
                title TEXT NOT NULL,
                body TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'unread',
                link_url TEXT NULL,
                payload JSONB NOT NULL DEFAULT '{}'::jsonb,
                related_resource_type TEXT NULL,
                related_resource_id UUID NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                read_at TIMESTAMPTZ NULL,
                CONSTRAINT ck_notifications_status CHECK (status IN ('unread', 'read', 'archived'))
            );

            CREATE INDEX IF NOT EXISTS idx_notifications_user_status_created
              ON notifications(user_id, status, created_at DESC);

            CREATE INDEX IF NOT EXISTS idx_notifications_related
              ON notifications(related_resource_type, related_resource_id);

            CREATE TABLE IF NOT EXISTS notification_preferences (
                user_id UUID PRIMARY KEY REFERENCES users(id),
                asset_review_email_enabled BOOLEAN NOT NULL DEFAULT true,
                asset_review_in_app_enabled BOOLEAN NOT NULL DEFAULT true,
                system_email_enabled BOOLEAN NOT NULL DEFAULT true,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );

            CREATE TABLE IF NOT EXISTS email_outbox (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                recipient_user_id UUID NULL REFERENCES users(id),
                to_email TEXT NOT NULL,
                to_name TEXT NULL,
                template_key TEXT NOT NULL,
                locale TEXT NOT NULL DEFAULT 'zh-CN',
                subject TEXT NOT NULL,
                template_payload JSONB NOT NULL DEFAULT '{}'::jsonb,
                status TEXT NOT NULL DEFAULT 'pending',
                attempts INTEGER NOT NULL DEFAULT 0,
                max_attempts INTEGER NOT NULL DEFAULT 5,
                next_attempt_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                last_error TEXT NULL,
                provider_message_id TEXT NULL,
                idempotency_key TEXT NOT NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                sent_at TIMESTAMPTZ NULL,
                CONSTRAINT ck_email_outbox_status CHECK (
                    status IN ('pending', 'sending', 'sent', 'retry_scheduled', 'failed', 'cancelled')
                )
            );

            CREATE UNIQUE INDEX IF NOT EXISTS uq_email_outbox_idempotency
              ON email_outbox(idempotency_key);

            CREATE INDEX IF NOT EXISTS idx_email_outbox_pending
              ON email_outbox(status, next_attempt_at)
              WHERE status IN ('pending', 'retry_scheduled');

            CREATE TABLE IF NOT EXISTS audit_logs (
                id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
                actor_user_id UUID NULL REFERENCES users(id),
                actor_role TEXT NULL,
                action TEXT NOT NULL,
                resource_type TEXT NOT NULL,
                resource_id UUID NULL,
                request_id TEXT NULL,
                correlation_id TEXT NULL,
                ip_address INET NULL,
                user_agent TEXT NULL,
                payload JSONB NOT NULL DEFAULT '{}'::jsonb,
                event_hash TEXT NOT NULL,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );

            CREATE UNIQUE INDEX IF NOT EXISTS uq_audit_logs_event_hash
              ON audit_logs(event_hash);

            CREATE INDEX IF NOT EXISTS idx_audit_logs_actor_created
              ON audit_logs(actor_user_id, created_at DESC);

            CREATE INDEX IF NOT EXISTS idx_audit_logs_action_created
              ON audit_logs(action, created_at DESC);

            ALTER TABLE data_assets
                ADD COLUMN IF NOT EXISTS review_status TEXT NULL,
                ADD COLUMN IF NOT EXISTS current_review_request_id UUID NULL,
                ADD COLUMN IF NOT EXISTS submitted_for_review_at TIMESTAMPTZ NULL,
                ADD COLUMN IF NOT EXISTS approved_at TIMESTAMPTZ NULL,
                ADD COLUMN IF NOT EXISTS rejected_at TIMESTAMPTZ NULL,
                ADD COLUMN IF NOT EXISTS review_version BIGINT NOT NULL DEFAULT 0;

            DO $$
            BEGIN
                IF NOT EXISTS (
                    SELECT 1 FROM pg_constraint
                    WHERE conname = 'fk_data_assets_current_review_request'
                ) THEN
                    ALTER TABLE data_assets
                    ADD CONSTRAINT fk_data_assets_current_review_request
                    FOREIGN KEY (current_review_request_id)
                    REFERENCES asset_review_requests(id);
                END IF;
            END $$;

            DO $$
            BEGIN
                IF NOT EXISTS (
                    SELECT 1 FROM pg_constraint
                    WHERE conname = 'ck_data_assets_review_status'
                ) THEN
                    ALTER TABLE data_assets
                    ADD CONSTRAINT ck_data_assets_review_status
                    CHECK (
                        review_status IS NULL
                        OR review_status IN ('pending_review', 'in_review', 'approved', 'rejected', 'changes_requested', 'cancelled')
                    );
                END IF;
            END $$;

            INSERT INTO permissions (code, resource_kind, action, description, is_system)
            VALUES
                ('asset:review.submit', 'asset', 'review.submit', 'Submit asset review request', true),
                ('asset:review.read_own', 'asset', 'review.read_own', 'Read own asset review state/history', true),
                ('asset:review.cancel_own', 'asset', 'review.cancel_own', 'Cancel own pending asset review request', true),
                ('admin:review.asset.list', 'admin', 'review.asset.list', 'List asset review queue', true),
                ('admin:review.asset.read', 'admin', 'review.asset.read', 'Read asset review detail', true),
                ('admin:review.asset.assign', 'admin', 'review.asset.assign', 'Assign asset review task', true),
                ('admin:review.asset.decide', 'admin', 'review.asset.decide', 'Decide asset review request', true),
                ('notification:read_own', 'notification', 'read_own', 'Read own notifications', true),
                ('notification:mark_read_own', 'notification', 'mark_read_own', 'Mark own notifications as read', true)
            ON CONFLICT (code) DO UPDATE
            SET resource_kind = EXCLUDED.resource_kind,
                action = EXCLUDED.action,
                description = EXCLUDED.description,
                updated_at = NOW();

            INSERT INTO role_permissions (role_code, permission_code)
            VALUES
                ('seller', 'asset:review.submit'),
                ('seller', 'asset:review.read_own'),
                ('seller', 'asset:review.cancel_own'),
                ('seller', 'notification:read_own'),
                ('seller', 'notification:mark_read_own'),
                ('admin', 'admin:review.asset.list'),
                ('admin', 'admin:review.asset.read'),
                ('admin', 'admin:review.asset.assign'),
                ('admin', 'admin:review.asset.decide'),
                ('admin', 'notification:read_own'),
                ('admin', 'notification:mark_read_own')
            ON CONFLICT DO NOTHING;
            "#,
        )
        .await
        .map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            ALTER TABLE data_assets DROP CONSTRAINT IF EXISTS ck_data_assets_review_status;
            ALTER TABLE data_assets DROP CONSTRAINT IF EXISTS fk_data_assets_current_review_request;
            ALTER TABLE data_assets DROP COLUMN IF EXISTS review_status;
            ALTER TABLE data_assets DROP COLUMN IF EXISTS current_review_request_id;
            ALTER TABLE data_assets DROP COLUMN IF EXISTS submitted_for_review_at;
            ALTER TABLE data_assets DROP COLUMN IF EXISTS approved_at;
            ALTER TABLE data_assets DROP COLUMN IF EXISTS rejected_at;
            ALTER TABLE data_assets DROP COLUMN IF EXISTS review_version;

            DROP TABLE IF EXISTS audit_logs;
            DROP TABLE IF EXISTS email_outbox;
            DROP TABLE IF EXISTS notification_preferences;
            DROP TABLE IF EXISTS notifications;
            DROP TABLE IF EXISTS asset_review_events;
            DROP TABLE IF EXISTS asset_review_requests;
            "#,
        )
        .await
        .map(|_| ())
    }
}
