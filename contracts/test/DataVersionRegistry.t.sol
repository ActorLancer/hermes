// SPDX-License-Identifier: MIT
pragma solidity ^0.8.25;

import {Test} from "forge-std/Test.sol";

import {DataVersionRegistry} from "../src/DataVersionRegistry.sol";

contract DataVersionRegistryTest is Test {
    DataVersionRegistry private registry;

    address private admin = address(1);
    address private anchor = address(2);
    address private stranger = address(3);

    function setUp() public {
        vm.startPrank(admin);
        registry = new DataVersionRegistry(admin);
        registry.grantRole(registry.ANCHOR_ROLE(), anchor);
        vm.stopPrank();
    }

    function _hash(string memory v) private pure returns (bytes32) {
        return keccak256(bytes(v));
    }

    function testAnchorVersionSuccess() public {
        bytes32 versionHash = _hash("version1");

        vm.prank(anchor);
        registry.anchorVersion(
            _hash("asset"), versionHash, _hash("root"), _hash("manifest"), _hash("schema"), _hash("meta")
        );

        assertTrue(registry.isVersionAnchored(versionHash));
    }

    function testDuplicateVersionFails() public {
        bytes32 versionHash = _hash("version2");
        vm.startPrank(anchor);
        registry.anchorVersion(
            _hash("asset"), versionHash, _hash("root"), _hash("manifest"), _hash("schema"), _hash("meta")
        );
        vm.expectRevert();
        registry.anchorVersion(
            _hash("asset"), versionHash, _hash("root"), _hash("manifest"), _hash("schema"), _hash("meta")
        );
        vm.stopPrank();
    }

    function testUnauthorizedAndEmptyHashFail() public {
        vm.prank(stranger);
        vm.expectRevert();
        registry.anchorVersion(_hash("asset"), _hash("v"), _hash("r"), _hash("m"), _hash("s"), _hash("meta"));

        vm.prank(anchor);
        vm.expectRevert();
        registry.anchorVersion(_hash("asset"), bytes32(0), _hash("r"), _hash("m"), _hash("s"), _hash("meta"));
    }
}
