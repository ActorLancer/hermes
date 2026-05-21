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
}
