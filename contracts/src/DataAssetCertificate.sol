// SPDX-License-Identifier: MIT
pragma solidity ^0.8.25;

import {ERC721} from "@openzeppelin/contracts/token/ERC721/ERC721.sol";
import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";
import {AccessControl} from "@openzeppelin/contracts/access/AccessControl.sol";

import {HermesRoles} from "./HermesRoles.sol";

/// @title DataAssetCertificate
/// @notice ERC721 certificates for anchored data assets.
contract DataAssetCertificate is ERC721, HermesRoles, ReentrancyGuard {
    enum AssetStatus {
        None,
        Active,
        Suspended,
        Revoked
    }

    struct AssetCertificate {
        bytes32 assetUidHash;
        bytes32 metadataHash;
        bytes32 schemaHash;
        bytes32 sellerHash;
        AssetStatus status;
        uint64 anchoredAt;
    }

    mapping(uint256 tokenId => AssetCertificate) private certificates;
    mapping(bytes32 assetUidHash => bool) public anchoredAsset;

    error TransferDisabled();
    error InvalidToken(uint256 tokenId);

    event AssetCertificateMinted(
        uint256 indexed tokenId,
        bytes32 indexed assetUidHash,
        bytes32 metadataHash,
        bytes32 schemaHash,
        bytes32 sellerHash
    );

    event AssetStatusChanged(uint256 indexed tokenId, AssetStatus status, bytes32 reasonHash);

    constructor(address admin) ERC721("Hermes Data Asset Certificate", "HERMES-DAC") HermesRoles(admin) {}

    /// @notice Mint a new certificate for an anchored data asset.
    function mintAssetCertificate(
        address to,
        bytes32 assetUidHash,
        bytes32 metadataHash,
        bytes32 schemaHash,
        bytes32 sellerHash
    ) external onlyRole(ANCHOR_ROLE) whenNotPaused nonReentrant returns (uint256 tokenId) {
        _requireNonZeroAddress(to);
        _requireNonZeroHash(assetUidHash);
        _requireNonZeroHash(metadataHash);
        _requireNonZeroHash(schemaHash);
        _requireNonZeroHash(sellerHash);

        if (anchoredAsset[assetUidHash]) {
            revert AlreadyAnchored(assetUidHash);
        }

        tokenId = uint256(assetUidHash);
        if (_ownerOf(tokenId) != address(0)) {
            revert AlreadyExists(assetUidHash);
        }

        anchoredAsset[assetUidHash] = true;
        certificates[tokenId] = AssetCertificate({
            assetUidHash: assetUidHash,
            metadataHash: metadataHash,
            schemaHash: schemaHash,
            sellerHash: sellerHash,
            status: AssetStatus.Active,
            anchoredAt: uint64(block.timestamp)
        });

        _safeMint(to, tokenId);
        emit AssetCertificateMinted(tokenId, assetUidHash, metadataHash, schemaHash, sellerHash);
    }

    /// @notice Update certificate status after admin or compliance action.
    function updateAssetStatus(uint256 tokenId, AssetStatus status, bytes32 reasonHash)
        external
        onlyRole(ANCHOR_ROLE)
        whenNotPaused
        nonReentrant
    {
        if (_ownerOf(tokenId) == address(0)) {
            revert InvalidToken(tokenId);
        }
        if (status == AssetStatus.None) {
            revert InvalidStatus(uint8(status));
        }
        _requireNonZeroHash(reasonHash);

        certificates[tokenId].status = status;
        emit AssetStatusChanged(tokenId, status, reasonHash);
    }

    /// @notice Fetch certificate details by token id.
    function getCertificate(uint256 tokenId) external view returns (AssetCertificate memory) {
        if (_ownerOf(tokenId) == address(0)) {
            revert InvalidToken(tokenId);
        }
        return certificates[tokenId];
    }

    /// @notice Platform-mediated transfer. Open transfers are disabled.
    function platformTransfer(address from, address to, uint256 tokenId)
        external
        onlyRole(OPERATOR_ROLE)
        whenNotPaused
        nonReentrant
    {
        _transfer(from, to, tokenId);
    }

    function supportsInterface(bytes4 interfaceId) public view override(ERC721, AccessControl) returns (bool) {
        return super.supportsInterface(interfaceId);
    }

    function _update(address to, uint256 tokenId, address auth) internal override returns (address) {
        address from = _ownerOf(tokenId);
        if (from != address(0) && to != address(0)) {
            revert TransferDisabled();
        }
        return super._update(to, tokenId, auth);
    }
}
