use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            INSERT INTO permissions (code, resource_kind, action, description, is_system)
            VALUES (
                'notification:manage_preferences_own',
                'notification',
                'manage_preferences_own',
                'Manage own notification preferences',
                true
            )
            ON CONFLICT (code) DO UPDATE
            SET resource_kind = EXCLUDED.resource_kind,
                action = EXCLUDED.action,
                description = EXCLUDED.description,
                updated_at = NOW();

            INSERT INTO permissions (code, resource_kind, action, description, is_system)
            VALUES
                ('asset:review.read', 'review_task', 'read', 'Read all review tasks', true),
                ('asset:review.approve', 'review_task', 'approve', 'Approve review task', true),
                ('asset:review.reject', 'review_task', 'reject', 'Reject review task', true),
                ('asset:review.request_changes', 'review_task', 'request_changes', 'Request changes for review task', true)
            ON CONFLICT (code) DO UPDATE
            SET resource_kind = EXCLUDED.resource_kind,
                action = EXCLUDED.action,
                description = EXCLUDED.description,
                updated_at = NOW();

            INSERT INTO role_permissions (role_code, permission_code)
            VALUES
                ('seller', 'notification:manage_preferences_own'),
                ('admin', 'notification:manage_preferences_own'),
                ('admin', 'asset:review.read'),
                ('admin', 'asset:review.approve'),
                ('admin', 'asset:review.reject'),
                ('admin', 'asset:review.request_changes')
            ON CONFLICT DO NOTHING;

            DELETE FROM notifications a
            USING notifications b
            WHERE a.ctid < b.ctid
              AND a.user_id = b.user_id
              AND a.notification_type = b.notification_type
              AND COALESCE(a.related_resource_type, '') = COALESCE(b.related_resource_type, '')
              AND COALESCE(a.related_resource_id::text, '') = COALESCE(b.related_resource_id::text, '')
              AND a.related_resource_type = 'asset_review'
              AND a.related_resource_id IS NOT NULL;

            CREATE UNIQUE INDEX IF NOT EXISTS uq_notifications_review_dedupe
              ON notifications(user_id, notification_type, related_resource_type, related_resource_id)
              WHERE related_resource_type = 'asset_review' AND related_resource_id IS NOT NULL;
            "#,
        )
        .await
        .map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            DROP INDEX IF EXISTS uq_notifications_review_dedupe;

            DELETE FROM role_permissions
            WHERE (permission_code = 'notification:manage_preferences_own'
              AND role_code IN ('seller', 'admin'))
               OR (permission_code IN (
                   'asset:review.read',
                   'asset:review.approve',
                   'asset:review.reject',
                   'asset:review.request_changes'
               ) AND role_code = 'admin');

            DELETE FROM permissions
            WHERE code IN (
                'notification:manage_preferences_own',
                'asset:review.read',
                'asset:review.approve',
                'asset:review.reject',
                'asset:review.request_changes'
            );
            "#,
        )
        .await
        .map(|_| ())
    }
}
