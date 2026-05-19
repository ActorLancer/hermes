use super::*;

mod payment_create;
mod payment_query;
mod payment_reconcile;

#[derive(Debug, Clone, Copy)]
enum ReconcileActor {
    Admin(Uuid),
    Buyer(Uuid),
    System,
}

impl ReconcileActor {
    fn actor_id(self) -> Option<Uuid> {
        match self {
            Self::Admin(actor_id) | Self::Buyer(actor_id) => Some(actor_id),
            Self::System => None,
        }
    }

    fn actor_role(self) -> &'static str {
        match self {
            Self::Admin(_) => "admin",
            Self::Buyer(_) => "buyer",
            Self::System => "system",
        }
    }
}
