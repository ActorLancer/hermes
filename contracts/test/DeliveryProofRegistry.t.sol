// SPDX-License-Identifier: MIT
pragma solidity ^0.8.25;

import {Test} from "forge-std/Test.sol";

import {DeliveryProofRegistry} from "../src/DeliveryProofRegistry.sol";

contract DeliveryProofRegistryTest is Test {
    DeliveryProofRegistry private registry;

    address private admin = address(131);
    address private anchor = address(132);
    address private stranger = address(133);

    function setUp() public {
        vm.startPrank(admin);
        registry = new DeliveryProofRegistry(admin);
        registry.grantRole(registry.ANCHOR_ROLE(), anchor);
        vm.stopPrank();
    }

    function _hash(string memory v) private pure returns (bytes32) {
        return keccak256(bytes(v));
    }

    function testAnchorDownloadProofAndDuplicateFail() public {
        bytes32 session = _hash("session");
        vm.prank(anchor);
        registry.anchorDownloadProof(session, _hash("grant"), _hash("asset"), _hash("version"), _hash("file"), 123);

        assertTrue(registry.anchoredDownload(session));

        vm.prank(anchor);
        vm.expectRevert();
        registry.anchorDownloadProof(session, _hash("grant"), _hash("asset"), _hash("version"), _hash("file"), 123);
    }

    function testUnauthorizedAnchorFails() public {
        vm.prank(stranger);
        vm.expectRevert();
        registry.anchorDownloadProof(
            _hash("session-unauth"), _hash("grant"), _hash("asset"), _hash("version"), _hash("file"), 123
        );
    }

    function testPauseBlocksAnchor() public {
        vm.prank(admin);
        registry.pause();

        vm.prank(anchor);
        vm.expectRevert();
        registry.anchorDownloadProof(
            _hash("session-paused"), _hash("grant"), _hash("asset"), _hash("version"), _hash("file"), 123
        );
    }

    function testZeroHashValidationFails() public {
        vm.prank(anchor);
        vm.expectRevert();
        registry.anchorDownloadProof(bytes32(0), _hash("grant"), _hash("asset"), _hash("version"), _hash("file"), 123);
    }
}
