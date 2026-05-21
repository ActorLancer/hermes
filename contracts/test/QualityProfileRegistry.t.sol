// SPDX-License-Identifier: MIT
pragma solidity ^0.8.25;

import {Test} from "forge-std/Test.sol";

import {QualityProfileRegistry} from "../src/QualityProfileRegistry.sol";

contract QualityProfileRegistryTest is Test {
    QualityProfileRegistry private registry;

    address private admin = address(11);
    address private anchor = address(22);

    function setUp() public {
        vm.startPrank(admin);
        registry = new QualityProfileRegistry(admin);
        registry.grantRole(registry.ANCHOR_ROLE(), anchor);
        vm.stopPrank();
    }

    function _hash(string memory v) private pure returns (bytes32) {
        return keccak256(bytes(v));
    }

    function testAnchorAndDuplicateFail() public {
        bytes32 asset = _hash("asset");
        bytes32 version = _hash("version");
        bytes32 profile = _hash("profile");
        bytes32 uid = keccak256(abi.encode(asset, version, profile));

        vm.prank(anchor);
        registry.anchorQualityProfile(asset, version, _hash("report"), profile, 99);

        assertTrue(registry.anchoredProfile(uid));

        vm.prank(anchor);
        vm.expectRevert();
        registry.anchorQualityProfile(asset, version, _hash("report"), profile, 99);
    }

    function testScoreRangeValidation() public {
        vm.prank(anchor);
        vm.expectRevert();
        registry.anchorQualityProfile(_hash("asset"), _hash("version"), _hash("report"), _hash("profile"), 101);
    }

    function testScoreUpperBoundaryAccepted() public {
        bytes32 asset = _hash("asset-upper");
        bytes32 version = _hash("version-upper");
        bytes32 profile = _hash("profile-upper");
        bytes32 uid = keccak256(abi.encode(asset, version, profile));

        vm.prank(anchor);
        registry.anchorQualityProfile(asset, version, _hash("report-upper"), profile, 100);

        QualityProfileRegistry.QualityProfileProof memory proof = registry.getQualityProfileProof(uid);
        assertEq(proof.score, 100);
    }
}
