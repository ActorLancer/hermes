// SPDX-License-Identifier: MIT
pragma solidity ^0.8.25;

import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";

import {HermesRoles} from "./HermesRoles.sol";

/// @title QualityProfileRegistry
/// @notice Anchors quality profile and report proofs per data version.
contract QualityProfileRegistry is HermesRoles, ReentrancyGuard {
    uint16 public constant MAX_SCORE = 100;

    struct QualityProfileProof {
        bytes32 assetUidHash;
        bytes32 versionUidHash;
        bytes32 qualityReportHash;
        bytes32 profileHash;
        uint16 score;
        uint64 anchoredAt;
    }

    mapping(bytes32 profileUidHash => QualityProfileProof) private proofs;
    mapping(bytes32 profileUidHash => bool) public anchoredProfile;

    event QualityProfileAnchored(
        bytes32 indexed profileUidHash,
        bytes32 indexed assetUidHash,
        bytes32 indexed versionUidHash,
        bytes32 qualityReportHash,
        bytes32 profileHash,
        uint16 score,
        uint64 anchoredAt
    );

    constructor(address admin) HermesRoles(admin) {}

    /// @notice Anchor quality profile proof for a data version.
    function anchorQualityProfile(
        bytes32 assetUidHash,
        bytes32 versionUidHash,
        bytes32 qualityReportHash,
        bytes32 profileHash,
        uint16 score
    ) external onlyRole(ANCHOR_ROLE) whenNotPaused nonReentrant {
        _requireNonZeroHash(assetUidHash);
        _requireNonZeroHash(versionUidHash);
        _requireNonZeroHash(qualityReportHash);
        _requireNonZeroHash(profileHash);
        if (score > MAX_SCORE) {
            revert InvalidRange(score, MAX_SCORE);
        }

        bytes32 profileUidHash = keccak256(abi.encode(assetUidHash, versionUidHash, profileHash));
        if (anchoredProfile[profileUidHash]) {
            revert AlreadyAnchored(profileUidHash);
        }

        anchoredProfile[profileUidHash] = true;
        proofs[profileUidHash] = QualityProfileProof({
            assetUidHash: assetUidHash,
            versionUidHash: versionUidHash,
            qualityReportHash: qualityReportHash,
            profileHash: profileHash,
            score: score,
            anchoredAt: uint64(block.timestamp)
        });

        emit QualityProfileAnchored(
            profileUidHash, assetUidHash, versionUidHash, qualityReportHash, profileHash, score, uint64(block.timestamp)
        );
    }

    /// @notice Returns a quality profile proof record by uid hash.
    function getQualityProfileProof(bytes32 profileUidHash) external view returns (QualityProfileProof memory) {
        if (!anchoredProfile[profileUidHash]) {
            revert NotAnchored(profileUidHash);
        }
        return proofs[profileUidHash];
    }
}
