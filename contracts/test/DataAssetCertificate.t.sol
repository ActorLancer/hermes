// SPDX-License-Identifier: MIT
pragma solidity ^0.8.25;

import {Test} from "forge-std/Test.sol";

import {DataAssetCertificate} from "../src/DataAssetCertificate.sol";

contract DataAssetCertificateTest is Test {
    DataAssetCertificate private cert;

    address private admin = address(0xA11CE);
    address private anchor = address(0xB0B);
    address private holder = address(0xDAD);
    address private stranger = address(0xEE);

    function setUp() public {
        vm.startPrank(admin);
        cert = new DataAssetCertificate(admin);
        cert.grantRole(cert.ANCHOR_ROLE(), anchor);
        vm.stopPrank();
    }

    function _hash(string memory v) private pure returns (bytes32) {
        return keccak256(bytes(v));
    }

    function testMintAndStatusUpdate() public {
        bytes32 assetUidHash = _hash("asset-1");

        vm.prank(anchor);
        uint256 tokenId =
            cert.mintAssetCertificate(holder, assetUidHash, _hash("meta"), _hash("schema"), _hash("seller"));

        assertEq(tokenId, uint256(assetUidHash));
        assertEq(cert.ownerOf(tokenId), holder);

        vm.prank(anchor);
        cert.updateAssetStatus(tokenId, DataAssetCertificate.AssetStatus.Suspended, _hash("manual_suspend"));

        DataAssetCertificate.AssetCertificate memory c = cert.getCertificate(tokenId);
        assertEq(uint8(c.status), uint8(DataAssetCertificate.AssetStatus.Suspended));
    }

    function testDuplicateAssetReverts() public {
        bytes32 assetUidHash = _hash("asset-dup");
        vm.prank(anchor);
        cert.mintAssetCertificate(holder, assetUidHash, _hash("meta"), _hash("schema"), _hash("seller"));

        vm.prank(anchor);
        vm.expectRevert();
        cert.mintAssetCertificate(holder, assetUidHash, _hash("meta"), _hash("schema"), _hash("seller"));
    }

    function testPauseAndUnauthorizedMintFail() public {
        vm.prank(stranger);
        vm.expectRevert();
        cert.mintAssetCertificate(holder, _hash("a"), _hash("m"), _hash("s"), _hash("seller"));

        vm.prank(admin);
        cert.pause();

        vm.prank(anchor);
        vm.expectRevert();
        cert.mintAssetCertificate(holder, _hash("a2"), _hash("m2"), _hash("s2"), _hash("seller2"));
    }

    function testTransferDisabled() public {
        bytes32 assetUidHash = _hash("asset-transfer");
        vm.prank(anchor);
        uint256 tokenId =
            cert.mintAssetCertificate(holder, assetUidHash, _hash("meta"), _hash("schema"), _hash("seller"));

        vm.prank(holder);
        vm.expectRevert();
        cert.transferFrom(holder, stranger, tokenId);
    }
}
