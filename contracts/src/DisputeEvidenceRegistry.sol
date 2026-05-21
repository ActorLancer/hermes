// SPDX-License-Identifier: MIT
pragma solidity ^0.8.25;

import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";

import {HermesRoles} from "./HermesRoles.sol";

/// @title DisputeEvidenceRegistry
/// @notice Anchors dispute evidence and decision roots.
contract DisputeEvidenceRegistry is HermesRoles, ReentrancyGuard {
    struct DisputeEvidence {
        bytes32 disputeUidHash;
        bytes32 orderUidHash;
        bytes32 licenseUidHash;
        bytes32 evidenceRoot;
        bytes32 decisionHash;
        uint64 anchoredAt;
    }

    mapping(bytes32 disputeUidHash => DisputeEvidence) private evidence;
    mapping(bytes32 disputeUidHash => bool) public anchoredDispute;

    event DisputeEvidenceAnchored(
        bytes32 indexed disputeUidHash,
        bytes32 indexed orderUidHash,
        bytes32 indexed licenseUidHash,
        bytes32 evidenceRoot,
        bytes32 decisionHash,
        uint64 anchoredAt
    );

    constructor(address admin) HermesRoles(admin) {}

    /// @notice Anchor dispute evidence bundle and decision proof.
    function anchorDisputeEvidence(
        bytes32 disputeUidHash,
        bytes32 orderUidHash,
        bytes32 licenseUidHash,
        bytes32 evidenceRoot,
        bytes32 decisionHash
    ) external onlyRole(ANCHOR_ROLE) whenNotPaused nonReentrant {
        _requireNonZeroHash(disputeUidHash);
        _requireNonZeroHash(orderUidHash);
        _requireNonZeroHash(licenseUidHash);
        _requireNonZeroHash(evidenceRoot);
        _requireNonZeroHash(decisionHash);

        if (anchoredDispute[disputeUidHash]) {
            revert AlreadyAnchored(disputeUidHash);
        }

        anchoredDispute[disputeUidHash] = true;
        evidence[disputeUidHash] = DisputeEvidence({
            disputeUidHash: disputeUidHash,
            orderUidHash: orderUidHash,
            licenseUidHash: licenseUidHash,
            evidenceRoot: evidenceRoot,
            decisionHash: decisionHash,
            anchoredAt: uint64(block.timestamp)
        });

        emit DisputeEvidenceAnchored(
            disputeUidHash, orderUidHash, licenseUidHash, evidenceRoot, decisionHash, uint64(block.timestamp)
        );
    }

    /// @notice Returns dispute evidence details.
    function getDisputeEvidence(bytes32 disputeUidHash) external view returns (DisputeEvidence memory) {
        if (!anchoredDispute[disputeUidHash]) {
            revert NotAnchored(disputeUidHash);
        }
        return evidence[disputeUidHash];
    }
}
