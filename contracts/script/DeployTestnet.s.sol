// SPDX-License-Identifier: MIT
pragma solidity ^0.8.25;

import {DeployLocal} from "./DeployLocal.s.sol";

contract DeployTestnet is DeployLocal {
    function run() external override {
        uint256 expectedChainId = vm.envUint("CHAIN_TESTNET_CHAIN_ID");
        require(block.chainid == expectedChainId, "DeployTestnet: chain id mismatch");
        require(block.chainid != 31337 && block.chainid != 1337, "DeployTestnet: refuse local chain");

        DeployConfig memory config = _loadDeployConfig("phase9-testnet-v1");
        vm.startBroadcast(config.deployerPk);
        DeployedContracts memory deployed = _deployContracts(config);
        vm.stopBroadcast();

        _logDeployment(deployed);
    }
}
