use utoipa::OpenApi;

use super::ApiDocProvider;
use crate::routes::chain;

#[derive(OpenApi)]
#[openapi(
    paths(
        chain::get_asset_chain_proof,
        chain::get_version_chain_proof,
        chain::get_quality_chain_proof,
        chain::get_my_license_chain_proof,
        chain::get_my_grant_chain_proof,
        chain::get_my_download_chain_proof,
        chain::get_my_api_usage_merkle_proof,
        chain::admin_list_networks,
        chain::admin_create_network,
        chain::admin_list_contracts,
        chain::admin_import_contract,
        chain::admin_list_anchors,
        chain::admin_get_anchor,
        chain::admin_retry_anchor,
        chain::admin_list_jobs,
        chain::admin_retry_job,
        chain::admin_cancel_job,
        chain::admin_list_transactions,
        chain::admin_get_transaction,
        chain::admin_list_merkle_batches,
        chain::admin_build_merkle_batch,
        chain::admin_verify_proof,
        chain::admin_list_events,
    ),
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
