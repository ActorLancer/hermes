// SPDX-License-Identifier: MIT
pragma solidity ^0.8.25;

import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";

import {HermesRoles} from "./HermesRoles.sol";

/// @title DataVersionRegistry
/// @notice Anchors immutable proofs for data asset versions.
contract DataVersionRegistry is HermesRoles, ReentrancyGuard {
    struct VersionProof {
        bytes32 assetUidHash;
        bytes32 versionUidHash;
        bytes32 fileMerkleRoot;
        bytes32 objectManifestHash;
        bytes32 schemaHash;
        bytes32 metadataHash;
        uint64 anchoredAt;
    }

    mapping(bytes32 versionUidHash => VersionProof) private versionProofs;
    mapping(bytes32 versionUidHash => bool) public anchoredVersion;

    event DataVersionAnchored(
        bytes32 indexed assetUidHash,
        bytes32 indexed versionUidHash,
        bytes32 fileMerkleRoot,
        bytes32 objectManifestHash,
        bytes32 schemaHash,
        bytes32 metadataHash,
        uint64 anchoredAt
    );

    constructor(address admin) HermesRoles(admin) {}

    /// @notice Anchor a data version proof.
    function anchorVersion(
        bytes32 assetUidHash,
        bytes32 versionUidHash,
        bytes32 fileMerkleRoot,
        bytes32 objectManifestHash,
        bytes32 schemaHash,
        bytes32 metadataHash
    ) external onlyRole(ANCHOR_ROLE) whenNotPaused nonReentrant {
        _requireNonZeroHash(assetUidHash);
        _requireNonZeroHash(versionUidHash);
        _requireNonZeroHash(fileMerkleRoot);
        _requireNonZeroHash(objectManifestHash);
        _requireNonZeroHash(schemaHash);
        _requireNonZeroHash(metadataHash);

        if (anchoredVersion[versionUidHash]) {
            revert AlreadyAnchored(versionUidHash);
        }

        anchoredVersion[versionUidHash] = true;
        versionProofs[versionUidHash] = VersionProof({
            assetUidHash: assetUidHash,
            versionUidHash: versionUidHash,
            fileMerkleRoot: fileMerkleRoot,
            objectManifestHash: objectManifestHash,
            schemaHash: schemaHash,
            metadataHash: metadataHash,
            anchoredAt: uint64(block.timestamp)
        });

        emit DataVersionAnchored(
            assetUidHash,
            versionUidHash,
            fileMerkleRoot,
            objectManifestHash,
            schemaHash,
            metadataHash,
            uint64(block.timestamp)
        );
    }

    /// @notice Returns whether a version hash has been anchored.
    function isVersionAnchored(bytes32 versionUidHash) external view returns (bool) {
        return anchoredVersion[versionUidHash];
    }

    /// @notice Returns version proof details.
    function getVersionProof(bytes32 versionUidHash) external view returns (VersionProof memory) {
        if (!anchoredVersion[versionUidHash]) {
            revert NotAnchored(versionUidHash);
        }
        return versionProofs[versionUidHash];
    }
}
