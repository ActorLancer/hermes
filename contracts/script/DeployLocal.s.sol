// SPDX-License-Identifier: MIT
pragma solidity ^0.8.25;

import {Script, console2} from "forge-std/Script.sol";

import {HermesContractRegistry} from "../src/HermesContractRegistry.sol";
import {DataAssetCertificate} from "../src/DataAssetCertificate.sol";
import {DataVersionRegistry} from "../src/DataVersionRegistry.sol";
import {QualityProfileRegistry} from "../src/QualityProfileRegistry.sol";
import {LicenseProofRegistry} from "../src/LicenseProofRegistry.sol";
import {AccessGrantProofRegistry} from "../src/AccessGrantProofRegistry.sol";
import {DeliveryProofRegistry} from "../src/DeliveryProofRegistry.sol";
import {UsageMerkleAnchor} from "../src/UsageMerkleAnchor.sol";
import {ContractAutomationExecutor} from "../src/ContractAutomationExecutor.sol";
import {DisputeEvidenceRegistry} from "../src/DisputeEvidenceRegistry.sol";

contract DeployLocal is Script {
    function run() external {
        uint256 deployerPk = vm.envUint("CHAIN_DEPLOYER_PRIVATE_KEY");
        address admin = vm.envOr("CHAIN_ADMIN", vm.addr(deployerPk));
        address anchorWallet = vm.envAddress("CHAIN_ANCHOR_WALLET_ADDRESS");
        address automationWallet = vm.envAddress("CHAIN_AUTOMATION_WALLET_ADDRESS");
        string memory contractVersion = vm.envOr("CHAIN_CONTRACT_VERSION", string("phase9-local-v1"));

        vm.startBroadcast(deployerPk);

        HermesContractRegistry registry = new HermesContractRegistry(admin);
        DataAssetCertificate assetCertificate = new DataAssetCertificate(admin);
        DataVersionRegistry dataVersionRegistry = new DataVersionRegistry(admin);
        QualityProfileRegistry qualityProfileRegistry = new QualityProfileRegistry(admin);
        LicenseProofRegistry licenseProofRegistry = new LicenseProofRegistry(admin);
        AccessGrantProofRegistry grantProofRegistry = new AccessGrantProofRegistry(admin);
        DeliveryProofRegistry deliveryProofRegistry = new DeliveryProofRegistry(admin);
        UsageMerkleAnchor usageMerkleAnchor = new UsageMerkleAnchor(admin);
        ContractAutomationExecutor automationExecutor = new ContractAutomationExecutor(admin);
        DisputeEvidenceRegistry disputeRegistry = new DisputeEvidenceRegistry(admin);

        grantAnchorRoles(
            admin,
            anchorWallet,
            assetCertificate,
            dataVersionRegistry,
            qualityProfileRegistry,
            licenseProofRegistry,
            grantProofRegistry,
            deliveryProofRegistry,
            usageMerkleAnchor,
            disputeRegistry
        );
        grantAutomationRoles(admin, automationWallet, automationExecutor);
        registerContracts(
            registry,
            contractVersion,
            assetCertificate,
            dataVersionRegistry,
            qualityProfileRegistry,
            licenseProofRegistry,
            grantProofRegistry,
            deliveryProofRegistry,
            usageMerkleAnchor,
            automationExecutor,
            disputeRegistry
        );

        vm.stopBroadcast();

        console2.log("HermesContractRegistry", address(registry));
        console2.log("DataAssetCertificate", address(assetCertificate));
        console2.log("DataVersionRegistry", address(dataVersionRegistry));
        console2.log("QualityProfileRegistry", address(qualityProfileRegistry));
        console2.log("LicenseProofRegistry", address(licenseProofRegistry));
        console2.log("AccessGrantProofRegistry", address(grantProofRegistry));
        console2.log("DeliveryProofRegistry", address(deliveryProofRegistry));
        console2.log("UsageMerkleAnchor", address(usageMerkleAnchor));
        console2.log("ContractAutomationExecutor", address(automationExecutor));
        console2.log("DisputeEvidenceRegistry", address(disputeRegistry));
    }

    function grantAnchorRoles(
        address admin,
        address anchorWallet,
        DataAssetCertificate assetCertificate,
        DataVersionRegistry dataVersionRegistry,
        QualityProfileRegistry qualityProfileRegistry,
        LicenseProofRegistry licenseProofRegistry,
        AccessGrantProofRegistry grantProofRegistry,
        DeliveryProofRegistry deliveryProofRegistry,
        UsageMerkleAnchor usageMerkleAnchor,
        DisputeEvidenceRegistry disputeRegistry
    ) internal {
        bytes32 anchorRole = keccak256("ANCHOR_ROLE");

        assetCertificate.grantRole(anchorRole, admin);
        assetCertificate.grantRole(anchorRole, anchorWallet);
        dataVersionRegistry.grantRole(anchorRole, admin);
        dataVersionRegistry.grantRole(anchorRole, anchorWallet);
        qualityProfileRegistry.grantRole(anchorRole, admin);
        qualityProfileRegistry.grantRole(anchorRole, anchorWallet);
        licenseProofRegistry.grantRole(anchorRole, admin);
        licenseProofRegistry.grantRole(anchorRole, anchorWallet);
        grantProofRegistry.grantRole(anchorRole, admin);
        grantProofRegistry.grantRole(anchorRole, anchorWallet);
        deliveryProofRegistry.grantRole(anchorRole, admin);
        deliveryProofRegistry.grantRole(anchorRole, anchorWallet);
        usageMerkleAnchor.grantRole(anchorRole, admin);
        usageMerkleAnchor.grantRole(anchorRole, anchorWallet);
        disputeRegistry.grantRole(anchorRole, admin);
        disputeRegistry.grantRole(anchorRole, anchorWallet);
    }

    function grantAutomationRoles(
        address admin,
        address automationWallet,
        ContractAutomationExecutor automationExecutor
    ) internal {
        bytes32 automationRole = keccak256("AUTOMATION_ROLE");
        automationExecutor.grantRole(automationRole, admin);
        automationExecutor.grantRole(automationRole, automationWallet);
    }

    function registerContracts(
        HermesContractRegistry registry,
        string memory contractVersion,
        DataAssetCertificate assetCertificate,
        DataVersionRegistry dataVersionRegistry,
        QualityProfileRegistry qualityProfileRegistry,
        LicenseProofRegistry licenseProofRegistry,
        AccessGrantProofRegistry grantProofRegistry,
        DeliveryProofRegistry deliveryProofRegistry,
        UsageMerkleAnchor usageMerkleAnchor,
        ContractAutomationExecutor automationExecutor,
        DisputeEvidenceRegistry disputeRegistry
    ) internal {
        registry.registerContract(keccak256(bytes("registry")), address(registry), contractVersion);
        registry.registerContract(
            keccak256(bytes("data_asset_certificate")), address(assetCertificate), contractVersion
        );
        registry.registerContract(
            keccak256(bytes("data_version_registry")), address(dataVersionRegistry), contractVersion
        );
        registry.registerContract(
            keccak256(bytes("quality_profile_registry")), address(qualityProfileRegistry), contractVersion
        );
        registry.registerContract(
            keccak256(bytes("license_proof_registry")), address(licenseProofRegistry), contractVersion
        );
        registry.registerContract(
            keccak256(bytes("access_grant_proof_registry")), address(grantProofRegistry), contractVersion
        );
        registry.registerContract(
            keccak256(bytes("delivery_proof_registry")), address(deliveryProofRegistry), contractVersion
        );
        registry.registerContract(
            keccak256(bytes("usage_merkle_anchor")), address(usageMerkleAnchor), contractVersion
        );
        registry.registerContract(
            keccak256(bytes("contract_automation_executor")), address(automationExecutor), contractVersion
        );
        registry.registerContract(
            keccak256(bytes("dispute_evidence_registry")), address(disputeRegistry), contractVersion
        );
    }
}
