// SPDX-License-Identifier: MIT
pragma solidity ^0.8.25;

import {Test} from "forge-std/Test.sol";

import {AccessGrantProofRegistry} from "../src/AccessGrantProofRegistry.sol";

contract AccessGrantProofRegistryTest is Test {
    AccessGrantProofRegistry private registry;

    address private admin = address(121);
    address private anchor = address(122);
    address private stranger = address(123);

    function setUp() public {
        vm.startPrank(admin);
        registry = new AccessGrantProofRegistry(admin);
        registry.grantRole(registry.ANCHOR_ROLE(), anchor);
        vm.stopPrank();
    }

    function _hash(string memory v) private pure returns (bytes32) {
        return keccak256(bytes(v));
    }

    function testAnchorAndUpdate() public {
        bytes32 grant = _hash("grant");

        vm.prank(anchor);
        registry.anchorAccessGrant(
            grant, _hash("license"), _hash("delivery"), _hash("scope"), _hash("quota"), _hash("policy"), 1, 2
        );

        vm.prank(anchor);
        registry.updateGrantStatus(grant, AccessGrantProofRegistry.GrantStatus.Suspended, _hash("ops"));
        AccessGrantProofRegistry.GrantProof memory p = registry.getGrantProof(grant);
        assertEq(uint8(p.status), uint8(AccessGrantProofRegistry.GrantStatus.Suspended));
    }

    function testUnauthorizedUpdateFails() public {
        vm.prank(stranger);
        vm.expectRevert();
        registry.anchorAccessGrant(
            _hash("grant"), _hash("license"), _hash("delivery"), _hash("scope"), _hash("quota"), _hash("policy"), 1, 2
        );
    }
}
