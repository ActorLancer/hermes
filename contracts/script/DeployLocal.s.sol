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
    struct DeployConfig {
        uint256 deployerPk;
        address admin;
        address anchorWallet;
        address automationWallet;
        string contractVersion;
    }

    struct DeployedContracts {
        address registry;
        address dataAssetCertificate;
        address dataVersionRegistry;
        address qualityProfileRegistry;
        address licenseProofRegistry;
        address accessGrantProofRegistry;
        address deliveryProofRegistry;
        address usageMerkleAnchor;
        address automationExecutor;
        address disputeEvidenceRegistry;
    }

    function run() external virtual {
        DeployConfig memory config = _loadDeployConfig("phase9-local-v1");

        vm.startBroadcast(config.deployerPk);
        DeployedContracts memory deployed = _deployContracts(config);
        vm.stopBroadcast();

        _logDeployment(deployed);
    }

    function _loadDeployConfig(string memory defaultVersion)
        internal
        view
        returns (DeployConfig memory config)
    {
        config.deployerPk = vm.envUint("CHAIN_DEPLOYER_PRIVATE_KEY");
        config.admin = vm.envOr("CHAIN_ADMIN", vm.addr(config.deployerPk));
        config.anchorWallet = vm.envAddress("CHAIN_ANCHOR_WALLET_ADDRESS");
        config.automationWallet = vm.envAddress("CHAIN_AUTOMATION_WALLET_ADDRESS");
        config.contractVersion = vm.envOr("CHAIN_CONTRACT_VERSION", defaultVersion);
    }

    function _deployContracts(DeployConfig memory config)
        internal
        returns (DeployedContracts memory deployed)
    {
        HermesContractRegistry registry = new HermesContractRegistry(config.admin);
        DataAssetCertificate assetCertificate = new DataAssetCertificate(config.admin);
        DataVersionRegistry dataVersionRegistry = new DataVersionRegistry(config.admin);
        QualityProfileRegistry qualityProfileRegistry = new QualityProfileRegistry(config.admin);
        LicenseProofRegistry licenseProofRegistry = new LicenseProofRegistry(config.admin);
        AccessGrantProofRegistry grantProofRegistry = new AccessGrantProofRegistry(config.admin);
        DeliveryProofRegistry deliveryProofRegistry = new DeliveryProofRegistry(config.admin);
        UsageMerkleAnchor usageMerkleAnchor = new UsageMerkleAnchor(config.admin);
        ContractAutomationExecutor automationExecutor = new ContractAutomationExecutor(config.admin);
        DisputeEvidenceRegistry disputeRegistry = new DisputeEvidenceRegistry(config.admin);

        grantAnchorRoles(
            config.admin,
            config.anchorWallet,
            assetCertificate,
            dataVersionRegistry,
            qualityProfileRegistry,
            licenseProofRegistry,
            grantProofRegistry,
            deliveryProofRegistry,
            usageMerkleAnchor,
            disputeRegistry
        );
        grantAutomationRoles(config.admin, config.automationWallet, automationExecutor);
        registerContracts(
            registry,
            config.contractVersion,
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

        deployed.registry = address(registry);
        deployed.dataAssetCertificate = address(assetCertificate);
        deployed.dataVersionRegistry = address(dataVersionRegistry);
        deployed.qualityProfileRegistry = address(qualityProfileRegistry);
        deployed.licenseProofRegistry = address(licenseProofRegistry);
        deployed.accessGrantProofRegistry = address(grantProofRegistry);
        deployed.deliveryProofRegistry = address(deliveryProofRegistry);
        deployed.usageMerkleAnchor = address(usageMerkleAnchor);
        deployed.automationExecutor = address(automationExecutor);
        deployed.disputeEvidenceRegistry = address(disputeRegistry);
    }

    function _logDeployment(DeployedContracts memory deployed) internal pure {
        console2.log("HermesContractRegistry", deployed.registry);
        console2.log("DataAssetCertificate", deployed.dataAssetCertificate);
        console2.log("DataVersionRegistry", deployed.dataVersionRegistry);
        console2.log("QualityProfileRegistry", deployed.qualityProfileRegistry);
        console2.log("LicenseProofRegistry", deployed.licenseProofRegistry);
        console2.log("AccessGrantProofRegistry", deployed.accessGrantProofRegistry);
        console2.log("DeliveryProofRegistry", deployed.deliveryProofRegistry);
        console2.log("UsageMerkleAnchor", deployed.usageMerkleAnchor);
        console2.log("ContractAutomationExecutor", deployed.automationExecutor);
        console2.log("DisputeEvidenceRegistry", deployed.disputeEvidenceRegistry);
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
