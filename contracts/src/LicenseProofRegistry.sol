// SPDX-License-Identifier: MIT
pragma solidity ^0.8.25;

import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";

import {HermesRoles} from "./HermesRoles.sol";

/// @title LicenseProofRegistry
/// @notice Anchors and updates license proof status.
contract LicenseProofRegistry is HermesRoles, ReentrancyGuard {
    enum LicenseStatus {
        None,
        Active,
        Suspended,
        Revoked,
        Expired
    }

    struct LicenseProof {
        bytes32 licenseUidHash;
        bytes32 orderUidHash;
        bytes32 buyerHash;
        bytes32 sellerHash;
        bytes32 assetUidHash;
        bytes32 versionUidHash;
        bytes32 salesPlanHash;
        bytes32 licenseTermsHash;
        uint64 validFrom;
        uint64 validUntil;
        LicenseStatus status;
        uint64 anchoredAt;
        uint64 statusUpdatedAt;
    }

    mapping(bytes32 licenseUidHash => LicenseProof) private proofs;
    mapping(bytes32 licenseUidHash => bool) public anchoredLicense;

    event LicenseAnchored(
        bytes32 indexed licenseUidHash,
        bytes32 indexed orderUidHash,
        bytes32 buyerHash,
        bytes32 sellerHash,
        bytes32 assetUidHash,
        bytes32 versionUidHash,
        bytes32 salesPlanHash,
        bytes32 licenseTermsHash,
        uint64 validFrom,
        uint64 validUntil,
        LicenseStatus status,
        uint64 anchoredAt
    );

    event LicenseStatusUpdated(
        bytes32 indexed licenseUidHash,
        LicenseStatus fromStatus,
        LicenseStatus toStatus,
        bytes32 reasonHash,
        uint64 updatedAt
    );

    constructor(address admin) HermesRoles(admin) {}

    /// @notice Anchor a license proof with initial active state.
    function anchorLicense(
        bytes32 licenseUidHash,
        bytes32 orderUidHash,
        bytes32 buyerHash,
        bytes32 sellerHash,
        bytes32 assetUidHash,
        bytes32 versionUidHash,
        bytes32 salesPlanHash,
        bytes32 licenseTermsHash,
        uint64 validFrom,
        uint64 validUntil
    ) external onlyRole(ANCHOR_ROLE) whenNotPaused nonReentrant {
        _requireNonZeroHash(licenseUidHash);
        _requireNonZeroHash(orderUidHash);
        _requireNonZeroHash(buyerHash);
        _requireNonZeroHash(sellerHash);
        _requireNonZeroHash(assetUidHash);
        _requireNonZeroHash(versionUidHash);
        _requireNonZeroHash(salesPlanHash);
        _requireNonZeroHash(licenseTermsHash);
        if (validUntil < validFrom) {
            revert InvalidRange(validFrom, validUntil);
        }

        if (anchoredLicense[licenseUidHash]) {
            revert AlreadyAnchored(licenseUidHash);
        }

        anchoredLicense[licenseUidHash] = true;
        proofs[licenseUidHash] = LicenseProof({
            licenseUidHash: licenseUidHash,
            orderUidHash: orderUidHash,
            buyerHash: buyerHash,
            sellerHash: sellerHash,
            assetUidHash: assetUidHash,
            versionUidHash: versionUidHash,
            salesPlanHash: salesPlanHash,
            licenseTermsHash: licenseTermsHash,
            validFrom: validFrom,
            validUntil: validUntil,
            status: LicenseStatus.Active,
            anchoredAt: uint64(block.timestamp),
            statusUpdatedAt: uint64(block.timestamp)
        });

        emit LicenseAnchored(
            licenseUidHash,
            orderUidHash,
            buyerHash,
            sellerHash,
            assetUidHash,
            versionUidHash,
            salesPlanHash,
            licenseTermsHash,
            validFrom,
            validUntil,
            LicenseStatus.Active,
            uint64(block.timestamp)
        );
    }

    /// @notice Update license status proof.
    function updateLicenseStatus(bytes32 licenseUidHash, LicenseStatus status, bytes32 reasonHash)
        external
        onlyRole(ANCHOR_ROLE)
        whenNotPaused
        nonReentrant
    {
        if (!anchoredLicense[licenseUidHash]) {
            revert NotAnchored(licenseUidHash);
        }
        if (status == LicenseStatus.None) {
            revert InvalidStatus(uint8(status));
        }
        _requireNonZeroHash(reasonHash);

        LicenseProof storage proof = proofs[licenseUidHash];
        LicenseStatus from = proof.status;

        if ((from == LicenseStatus.Revoked || from == LicenseStatus.Expired) && status == LicenseStatus.Active) {
            revert InvalidStatus(uint8(status));
        }

        proof.status = status;
        proof.statusUpdatedAt = uint64(block.timestamp);

        emit LicenseStatusUpdated(licenseUidHash, from, status, reasonHash, uint64(block.timestamp));
    }

    /// @notice Returns license proof details.
    function getLicenseProof(bytes32 licenseUidHash) external view returns (LicenseProof memory) {
        if (!anchoredLicense[licenseUidHash]) {
            revert NotAnchored(licenseUidHash);
        }
        return proofs[licenseUidHash];
    }
}
