use utoipa::OpenApi;

use super::ApiDocProvider;
use crate::routes::chain;

#[derive(OpenApi)]
#[openapi(
    components(schemas(
        chain::ChainProofAnchorDto,
        chain::ChainProofResponseDto,
        chain::MerkleProofResponseDto,
        chain::ListQuery,
        chain::TxHashPath,
        chain::CreateNetworkRequest,
        chain::ImportContractRequest,
        chain::BuildMerkleBatchRequest,
        chain::VerifyProofRequest,
        chain::VerifyProofResponse,
    )),
    tags(
        (name = "chain-proof", description = "Public and buyer chain proof query APIs"),
        (name = "admin-chain", description = "Admin chain anchor, jobs, tx and merkle APIs"),
    )
)]
pub struct ChainApiDoc;

impl ApiDocProvider for ChainApiDoc {
    fn as_openapi(&self) -> utoipa::openapi::OpenApi {
        Self::openapi()
    }

    fn get_name(&self) -> &'static str {
        "ChainApiDoc"
    }
}
