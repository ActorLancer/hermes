use super::{ApiDocProvider, OpenApi};
use crate::routes::health::{HealthResponse, ReadinessChecks, ReadinessResponse, ServiceCheck};

#[derive(OpenApi)]
#[openapi(
    paths(
        crate::routes::health::live,
        crate::routes::health::ready
    ),
    components(schemas(HealthResponse, ReadinessResponse, ReadinessChecks, ServiceCheck)),
    tags((name = "system", description = "System health endpoints"))
)]
pub struct HealthApiDoc;

impl ApiDocProvider for HealthApiDoc {
    fn as_openapi(&self) -> utoipa::openapi::OpenApi {
        <HealthApiDoc as OpenApi>::openapi()
    }

    fn get_name(&self) -> &'static str {
        "HealthApiDoc"
    }
}
