// SPDX-License-Identifier: MIT
pragma solidity ^0.8.25;

import {Test} from "forge-std/Test.sol";

import {LicenseProofRegistry} from "../src/LicenseProofRegistry.sol";

contract LicenseProofRegistryTest is Test {
    LicenseProofRegistry private registry;

    address private admin = address(101);
    address private anchor = address(102);

    function setUp() public {
        vm.startPrank(admin);
        registry = new LicenseProofRegistry(admin);
        registry.grantRole(registry.ANCHOR_ROLE(), anchor);
        vm.stopPrank();
    }

    function _hash(string memory v) private pure returns (bytes32) {
        return keccak256(bytes(v));
    }

    function testAnchorAndStatusUpdate() public {
        bytes32 license = _hash("license");
        vm.prank(anchor);
        registry.anchorLicense(
            license,
            _hash("order"),
            _hash("buyer"),
            _hash("seller"),
            _hash("asset"),
            _hash("version"),
            _hash("plan"),
            _hash("terms"),
            100,
            200
        );

        vm.prank(anchor);
        registry.updateLicenseStatus(license, LicenseProofRegistry.LicenseStatus.Suspended, _hash("policy"));
        LicenseProofRegistry.LicenseProof memory p = registry.getLicenseProof(license);
        assertEq(uint8(p.status), uint8(LicenseProofRegistry.LicenseStatus.Suspended));
    }

    function testDuplicateAnchorAndInvalidTransitionFail() public {
        bytes32 license = _hash("license-dup");

        vm.prank(anchor);
        registry.anchorLicense(
            license,
            _hash("order"),
            _hash("buyer"),
            _hash("seller"),
            _hash("asset"),
            _hash("version"),
            _hash("plan"),
            _hash("terms"),
            100,
            200
        );

        vm.prank(anchor);
        vm.expectRevert();
        registry.anchorLicense(
            license,
            _hash("order"),
            _hash("buyer"),
            _hash("seller"),
            _hash("asset"),
            _hash("version"),
            _hash("plan"),
            _hash("terms"),
            100,
            200
        );

        vm.prank(anchor);
        registry.updateLicenseStatus(license, LicenseProofRegistry.LicenseStatus.Revoked, _hash("reason"));

        vm.prank(anchor);
        vm.expectRevert();
        registry.updateLicenseStatus(license, LicenseProofRegistry.LicenseStatus.Active, _hash("reason2"));
    }
}
