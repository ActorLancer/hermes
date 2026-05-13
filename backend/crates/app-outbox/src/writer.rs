use async_trait::async_trait;
use sea_orm::DatabaseTransaction;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::{NewOutboxEvent, OutboxError};

#[async_trait]
pub trait OutboxWriter: Send + Sync {
    async fn append_in_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        event: NewOutboxEvent,
    ) -> Result<Uuid, OutboxError>;
}

#[async_trait]
pub trait OutboxSeaOrmWriter: Send + Sync {
    async fn append_in_seaorm_tx(
        &self,
        tx: &DatabaseTransaction,
        event: NewOutboxEvent,
    ) -> Result<Uuid, OutboxError>;
}
