// SPDX-License-Identifier: MIT
pragma solidity ^0.8.25;

import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";
import {MerkleProof} from "@openzeppelin/contracts/utils/cryptography/MerkleProof.sol";

import {HermesRoles} from "./HermesRoles.sol";

/// @title UsageMerkleAnchor
/// @notice Anchors merkle roots of high-frequency usage/audit batches.
contract UsageMerkleAnchor is HermesRoles, ReentrancyGuard {
    struct UsageBatch {
        bytes32 batchUidHash;
        bytes32 batchTypeHash;
        bytes32 merkleRoot;
        uint64 periodStart;
        uint64 periodEnd;
        uint32 leafCount;
        bytes32 manifestHash;
        uint64 anchoredAt;
    }

    mapping(bytes32 batchUidHash => UsageBatch) private batches;
    mapping(bytes32 batchUidHash => bool) public anchoredBatch;

    event UsageBatchAnchored(
        bytes32 indexed batchUidHash,
        bytes32 indexed batchTypeHash,
        bytes32 merkleRoot,
        uint64 periodStart,
        uint64 periodEnd,
        uint32 leafCount,
        bytes32 manifestHash,
        uint64 anchoredAt
    );

    constructor(address admin) HermesRoles(admin) {}

    /// @notice Anchor a usage/audit merkle batch root.
    function anchorUsageBatch(
        bytes32 batchUidHash,
        bytes32 batchTypeHash,
        bytes32 merkleRoot,
        uint64 periodStart,
        uint64 periodEnd,
        uint32 leafCount,
        bytes32 manifestHash
    ) external onlyRole(ANCHOR_ROLE) whenNotPaused nonReentrant {
        _requireNonZeroHash(batchUidHash);
        _requireNonZeroHash(batchTypeHash);
        _requireNonZeroHash(merkleRoot);
        _requireNonZeroHash(manifestHash);
        if (periodEnd < periodStart) {
            revert InvalidRange(periodStart, periodEnd);
        }
        if (leafCount == 0) {
            revert InvalidRange(0, 1);
        }
        if (anchoredBatch[batchUidHash]) {
            revert AlreadyAnchored(batchUidHash);
        }

        anchoredBatch[batchUidHash] = true;
        batches[batchUidHash] = UsageBatch({
            batchUidHash: batchUidHash,
            batchTypeHash: batchTypeHash,
            merkleRoot: merkleRoot,
            periodStart: periodStart,
            periodEnd: periodEnd,
            leafCount: leafCount,
            manifestHash: manifestHash,
            anchoredAt: uint64(block.timestamp)
        });

        emit UsageBatchAnchored(
            batchUidHash,
            batchTypeHash,
            merkleRoot,
            periodStart,
            periodEnd,
            leafCount,
            manifestHash,
            uint64(block.timestamp)
        );
    }

    /// @notice Verify whether a leaf belongs to anchored batch merkle root.
    function verifyUsageLeaf(bytes32 batchUidHash, bytes32 leaf, bytes32[] calldata proof)
        external
        view
        returns (bool)
    {
        if (!anchoredBatch[batchUidHash]) {
            revert NotAnchored(batchUidHash);
        }
        return MerkleProof.verifyCalldata(proof, batches[batchUidHash].merkleRoot, leaf);
    }

    /// @notice Returns usage batch proof details.
    function getBatch(bytes32 batchUidHash) external view returns (UsageBatch memory) {
        if (!anchoredBatch[batchUidHash]) {
            revert NotAnchored(batchUidHash);
        }
        return batches[batchUidHash];
    }
}
