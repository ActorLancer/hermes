// SPDX-License-Identifier: MIT
pragma solidity ^0.8.25;

import {AccessControl} from "@openzeppelin/contracts/access/AccessControl.sol";
import {Pausable} from "@openzeppelin/contracts/utils/Pausable.sol";

/// @title HermesRoles
/// @notice Shared role and pause primitives for Hermes proof contracts.
abstract contract HermesRoles is AccessControl, Pausable {
    bytes32 public constant ANCHOR_ROLE = keccak256("ANCHOR_ROLE");
    bytes32 public constant OPERATOR_ROLE = keccak256("OPERATOR_ROLE");
    bytes32 public constant AUTOMATION_ROLE = keccak256("AUTOMATION_ROLE");
    bytes32 public constant PAUSER_ROLE = keccak256("PAUSER_ROLE");

    error ZeroAddress();
    error EmptyString();
    error InvalidHash(bytes32 value);
    error InvalidRange(uint256 from, uint256 to);
    error InvalidStatus(uint8 status);
    error AlreadyExists(bytes32 key);
    error NotFound(bytes32 key);
    error AlreadyAnchored(bytes32 uidHash);
    error NotAnchored(bytes32 uidHash);

    constructor(address admin) {
        if (admin == address(0)) {
            revert ZeroAddress();
        }
        _grantRole(DEFAULT_ADMIN_ROLE, admin);
        _grantRole(OPERATOR_ROLE, admin);
        _grantRole(PAUSER_ROLE, admin);
    }

    /// @notice Pause all state changing methods protected with `whenNotPaused`.
    function pause() external onlyRole(PAUSER_ROLE) {
        _pause();
    }

    /// @notice Resume all state changing methods protected with `whenNotPaused`.
    function unpause() external onlyRole(PAUSER_ROLE) {
        _unpause();
    }

    function _requireNonZeroHash(bytes32 value) internal pure {
        if (value == bytes32(0)) {
            revert InvalidHash(value);
        }
    }

    function _requireNonZeroAddress(address value) internal pure {
        if (value == address(0)) {
            revert ZeroAddress();
        }
    }

    function _requireNonEmptyString(string calldata value) internal pure {
        if (bytes(value).length == 0) {
            revert EmptyString();
        }
    }
}
