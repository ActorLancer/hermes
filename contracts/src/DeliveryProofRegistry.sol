// SPDX-License-Identifier: MIT
pragma solidity ^0.8.25;

import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";

import {HermesRoles} from "./HermesRoles.sol";

/// @title DeliveryProofRegistry
/// @notice Anchors download delivery proofs.
contract DeliveryProofRegistry is HermesRoles, ReentrancyGuard {
    struct DownloadProof {
        bytes32 downloadSessionHash;
        bytes32 grantUidHash;
        bytes32 assetUidHash;
        bytes32 versionUidHash;
        bytes32 fileHash;
        uint64 completedAt;
        uint64 anchoredAt;
    }

    mapping(bytes32 downloadSessionHash => DownloadProof) private proofs;
    mapping(bytes32 downloadSessionHash => bool) public anchoredDownload;

    event DownloadProofAnchored(
        bytes32 indexed downloadSessionHash,
        bytes32 indexed grantUidHash,
        bytes32 indexed assetUidHash,
        bytes32 versionUidHash,
        bytes32 fileHash,
        uint64 completedAt,
        uint64 anchoredAt
    );

    constructor(address admin) HermesRoles(admin) {}

    /// @notice Anchor proof for a download completion session.
    function anchorDownloadProof(
        bytes32 downloadSessionHash,
        bytes32 grantUidHash,
        bytes32 assetUidHash,
        bytes32 versionUidHash,
        bytes32 fileHash,
        uint64 completedAt
    ) external onlyRole(ANCHOR_ROLE) whenNotPaused nonReentrant {
        _requireNonZeroHash(downloadSessionHash);
        _requireNonZeroHash(grantUidHash);
        _requireNonZeroHash(assetUidHash);
        _requireNonZeroHash(versionUidHash);
        _requireNonZeroHash(fileHash);

        if (anchoredDownload[downloadSessionHash]) {
            revert AlreadyAnchored(downloadSessionHash);
        }

        anchoredDownload[downloadSessionHash] = true;
        proofs[downloadSessionHash] = DownloadProof({
            downloadSessionHash: downloadSessionHash,
            grantUidHash: grantUidHash,
            assetUidHash: assetUidHash,
            versionUidHash: versionUidHash,
            fileHash: fileHash,
            completedAt: completedAt,
            anchoredAt: uint64(block.timestamp)
        });

        emit DownloadProofAnchored(
            downloadSessionHash,
            grantUidHash,
            assetUidHash,
            versionUidHash,
            fileHash,
            completedAt,
            uint64(block.timestamp)
        );
    }

    /// @notice Returns download proof details.
    function getDownloadProof(bytes32 downloadSessionHash) external view returns (DownloadProof memory) {
        if (!anchoredDownload[downloadSessionHash]) {
            revert NotAnchored(downloadSessionHash);
        }
        return proofs[downloadSessionHash];
    }
}
