// SPDX-License-Identifier: MIT
pragma solidity ^0.8.25;

import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";

import {HermesRoles} from "./HermesRoles.sol";

/// @title AccessGrantProofRegistry
/// @notice Anchors and updates access grant proofs.
contract AccessGrantProofRegistry is HermesRoles, ReentrancyGuard {
    enum GrantStatus {
        None,
        Active,
        Suspended,
        Revoked,
        Expired,
        Exhausted
    }

    struct GrantProof {
        bytes32 grantUidHash;
        bytes32 licenseUidHash;
        bytes32 deliveryModeHash;
        bytes32 scopeHash;
        bytes32 quotaHash;
        bytes32 policyHash;
        uint64 validFrom;
        uint64 validUntil;
        GrantStatus status;
        uint64 anchoredAt;
        uint64 statusUpdatedAt;
    }

    mapping(bytes32 grantUidHash => GrantProof) private proofs;
    mapping(bytes32 grantUidHash => bool) public anchoredGrant;

    event AccessGrantAnchored(
        bytes32 indexed grantUidHash,
        bytes32 indexed licenseUidHash,
        bytes32 deliveryModeHash,
        bytes32 scopeHash,
        bytes32 quotaHash,
        bytes32 policyHash,
        uint64 validFrom,
        uint64 validUntil,
        GrantStatus status,
        uint64 anchoredAt
    );

    event AccessGrantStatusUpdated(
        bytes32 indexed grantUidHash, GrantStatus fromStatus, GrantStatus toStatus, bytes32 reasonHash, uint64 updatedAt
    );

    constructor(address admin) HermesRoles(admin) {}

    /// @notice Anchor access grant proof.
    function anchorAccessGrant(
        bytes32 grantUidHash,
        bytes32 licenseUidHash,
        bytes32 deliveryModeHash,
        bytes32 scopeHash,
        bytes32 quotaHash,
        bytes32 policyHash,
        uint64 validFrom,
        uint64 validUntil
    ) external onlyRole(ANCHOR_ROLE) whenNotPaused nonReentrant {
        _requireNonZeroHash(grantUidHash);
        _requireNonZeroHash(licenseUidHash);
        _requireNonZeroHash(deliveryModeHash);
        _requireNonZeroHash(scopeHash);
        _requireNonZeroHash(quotaHash);
        _requireNonZeroHash(policyHash);
        if (validUntil < validFrom) {
            revert InvalidRange(validFrom, validUntil);
        }

        if (anchoredGrant[grantUidHash]) {
            revert AlreadyAnchored(grantUidHash);
        }

        anchoredGrant[grantUidHash] = true;
        proofs[grantUidHash] = GrantProof({
            grantUidHash: grantUidHash,
            licenseUidHash: licenseUidHash,
            deliveryModeHash: deliveryModeHash,
            scopeHash: scopeHash,
            quotaHash: quotaHash,
            policyHash: policyHash,
            validFrom: validFrom,
            validUntil: validUntil,
            status: GrantStatus.Active,
            anchoredAt: uint64(block.timestamp),
            statusUpdatedAt: uint64(block.timestamp)
        });

        emit AccessGrantAnchored(
            grantUidHash,
            licenseUidHash,
            deliveryModeHash,
            scopeHash,
            quotaHash,
            policyHash,
            validFrom,
            validUntil,
            GrantStatus.Active,
            uint64(block.timestamp)
        );
    }

    /// @notice Update access grant status proof.
    function updateGrantStatus(bytes32 grantUidHash, GrantStatus status, bytes32 reasonHash)
        external
        onlyRole(ANCHOR_ROLE)
        whenNotPaused
        nonReentrant
    {
        if (!anchoredGrant[grantUidHash]) {
            revert NotAnchored(grantUidHash);
        }
        if (status == GrantStatus.None) {
            revert InvalidStatus(uint8(status));
        }
        _requireNonZeroHash(reasonHash);

        GrantProof storage proof = proofs[grantUidHash];
        GrantStatus from = proof.status;
        if ((from == GrantStatus.Revoked || from == GrantStatus.Expired) && status == GrantStatus.Active) {
            revert InvalidStatus(uint8(status));
        }

        proof.status = status;
        proof.statusUpdatedAt = uint64(block.timestamp);

        emit AccessGrantStatusUpdated(grantUidHash, from, status, reasonHash, uint64(block.timestamp));
    }

    /// @notice Returns access grant proof details.
    function getGrantProof(bytes32 grantUidHash) external view returns (GrantProof memory) {
        if (!anchoredGrant[grantUidHash]) {
            revert NotAnchored(grantUidHash);
        }
        return proofs[grantUidHash];
    }
}
