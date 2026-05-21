// SPDX-License-Identifier: MIT
pragma solidity ^0.8.25;

import {Test} from "forge-std/Test.sol";

import {DisputeEvidenceRegistry} from "../src/DisputeEvidenceRegistry.sol";

contract DisputeEvidenceRegistryTest is Test {
    DisputeEvidenceRegistry private registry;

    address private admin = address(161);
    address private anchor = address(162);
    address private stranger = address(163);

    function setUp() public {
        vm.startPrank(admin);
        registry = new DisputeEvidenceRegistry(admin);
        registry.grantRole(registry.ANCHOR_ROLE(), anchor);
        vm.stopPrank();
    }

    function _hash(string memory v) private pure returns (bytes32) {
        return keccak256(bytes(v));
    }

    function testAnchorAndDuplicateFail() public {
        bytes32 dispute = _hash("dispute-1");
        vm.prank(anchor);
        registry.anchorDisputeEvidence(dispute, _hash("order"), _hash("license"), _hash("evidence"), _hash("decision"));

        assertTrue(registry.anchoredDispute(dispute));

        vm.prank(anchor);
        vm.expectRevert();
        registry.anchorDisputeEvidence(dispute, _hash("order"), _hash("license"), _hash("evidence"), _hash("decision"));
    }

    function testUnauthorizedAnchorFails() public {
        vm.prank(stranger);
        vm.expectRevert();
        registry.anchorDisputeEvidence(_hash("d"), _hash("o"), _hash("l"), _hash("e"), _hash("r"));
    }
}
