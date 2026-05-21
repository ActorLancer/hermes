// SPDX-License-Identifier: MIT
pragma solidity ^0.8.25;

import {Test} from "forge-std/Test.sol";

import {UsageMerkleAnchor} from "../src/UsageMerkleAnchor.sol";

contract UsageMerkleAnchorTest is Test {
    UsageMerkleAnchor private registry;

    address private admin = address(141);
    address private anchor = address(142);

    function setUp() public {
        vm.startPrank(admin);
        registry = new UsageMerkleAnchor(admin);
        registry.grantRole(registry.ANCHOR_ROLE(), anchor);
        vm.stopPrank();
    }

    function _pairHash(bytes32 a, bytes32 b) private pure returns (bytes32) {
        return a < b ? keccak256(abi.encodePacked(a, b)) : keccak256(abi.encodePacked(b, a));
    }

    function _hash(string memory v) private pure returns (bytes32) {
        return keccak256(bytes(v));
    }

    function testAnchorAndVerifyUsageLeaf() public {
        bytes32 leaf1 = _hash("leaf1");
        bytes32 leaf2 = _hash("leaf2");
        bytes32 root = _pairHash(leaf1, leaf2);

        bytes32 batch = _hash("batch");
        vm.prank(anchor);
        registry.anchorUsageBatch(batch, _hash("api_usage"), root, 1, 2, 2, _hash("manifest"));

        bytes32[] memory proof = new bytes32[](1);
        proof[0] = leaf2;

        bool ok = registry.verifyUsageLeaf(batch, leaf1, proof);
        assertTrue(ok);

        bytes32[] memory badProof = new bytes32[](1);
        badProof[0] = _hash("wrong");
        bool bad = registry.verifyUsageLeaf(batch, leaf1, badProof);
        assertFalse(bad);
    }

    function testDuplicateBatchFails() public {
        bytes32 leaf1 = _hash("leaf1");
        bytes32 leaf2 = _hash("leaf2");
        bytes32 root = _pairHash(leaf1, leaf2);

        bytes32 batch = _hash("batch-dup");

        vm.prank(anchor);
        registry.anchorUsageBatch(batch, _hash("api_usage"), root, 1, 2, 2, _hash("manifest"));

        vm.prank(anchor);
        vm.expectRevert();
        registry.anchorUsageBatch(batch, _hash("api_usage"), root, 1, 2, 2, _hash("manifest"));
    }
}
