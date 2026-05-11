use super::OpenApi;
use crate::routes::health::HealthResponse;

#[derive(OpenApi)]
#[openapi(
    paths(
        crate::routes::health::health,
        crate::routes::health::ready
    ),
    components(schemas(HealthResponse)),
    tags((name = "system", description = "System health endpoints"))
)]
pub struct HealthApiDoc;
