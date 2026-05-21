// SPDX-License-Identifier: MIT
pragma solidity ^0.8.25;

import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";

import {HermesRoles} from "./HermesRoles.sol";

/// @title ContractAutomationExecutor
/// @notice Schedules and executes deterministic automation actions.
contract ContractAutomationExecutor is HermesRoles, ReentrancyGuard {
    struct AutomationAction {
        bytes32 actionUidHash;
        bytes32 actionTypeHash;
        bytes32 targetUidHash;
        bytes32 payloadHash;
        uint64 executableAfter;
        uint64 expiresAt;
        bool executed;
        uint64 scheduledAt;
        uint64 executedAt;
    }

    mapping(bytes32 actionUidHash => AutomationAction) private actions;

    error ActionNotReady(bytes32 actionUidHash, uint64 executableAfter);
    error ActionExpired(bytes32 actionUidHash, uint64 expiresAt);
    error ActionAlreadyExecuted(bytes32 actionUidHash);
    error PayloadHashMismatch(bytes32 expectedHash, bytes32 actualHash);
    error UnsupportedActionType(bytes32 actionTypeHash);

    event AutomationActionScheduled(
        bytes32 indexed actionUidHash,
        bytes32 indexed actionTypeHash,
        bytes32 indexed targetUidHash,
        bytes32 payloadHash,
        uint64 executableAfter,
        uint64 expiresAt
    );

    event AutomationActionExecuted(bytes32 indexed actionUidHash, bytes32 payloadHash, uint64 executedAt);

    constructor(address admin) HermesRoles(admin) {}

    /// @notice Schedule a future automation action.
    function scheduleAction(
        bytes32 actionUidHash,
        bytes32 actionTypeHash,
        bytes32 targetUidHash,
        bytes32 payloadHash,
        uint64 executableAfter,
        uint64 expiresAt
    ) external onlyRole(AUTOMATION_ROLE) whenNotPaused nonReentrant {
        _requireNonZeroHash(actionUidHash);
        _requireNonZeroHash(actionTypeHash);
        _requireNonZeroHash(targetUidHash);
        _requireNonZeroHash(payloadHash);
        if (!_isSupportedActionType(actionTypeHash)) {
            revert UnsupportedActionType(actionTypeHash);
        }
        if (expiresAt > 0 && expiresAt < executableAfter) {
            revert InvalidRange(executableAfter, expiresAt);
        }

        if (actions[actionUidHash].actionUidHash != bytes32(0)) {
            revert AlreadyExists(actionUidHash);
        }

        actions[actionUidHash] = AutomationAction({
            actionUidHash: actionUidHash,
            actionTypeHash: actionTypeHash,
            targetUidHash: targetUidHash,
            payloadHash: payloadHash,
            executableAfter: executableAfter,
            expiresAt: expiresAt,
            executed: false,
            scheduledAt: uint64(block.timestamp),
            executedAt: 0
        });

        emit AutomationActionScheduled(
            actionUidHash, actionTypeHash, targetUidHash, payloadHash, executableAfter, expiresAt
        );
    }

    /// @notice Execute a previously scheduled automation action.
    function executeAction(bytes32 actionUidHash, bytes calldata payload)
        external
        onlyRole(AUTOMATION_ROLE)
        whenNotPaused
        nonReentrant
    {
        AutomationAction storage action = actions[actionUidHash];
        if (action.actionUidHash == bytes32(0)) {
            revert NotFound(actionUidHash);
        }
        if (action.executed) {
            revert ActionAlreadyExecuted(actionUidHash);
        }
        if (block.timestamp < action.executableAfter) {
            revert ActionNotReady(actionUidHash, action.executableAfter);
        }
        if (action.expiresAt > 0 && block.timestamp > action.expiresAt) {
            revert ActionExpired(actionUidHash, action.expiresAt);
        }

        bytes32 actualPayloadHash = keccak256(payload);
        if (actualPayloadHash != action.payloadHash) {
            revert PayloadHashMismatch(action.payloadHash, actualPayloadHash);
        }

        action.executed = true;
        action.executedAt = uint64(block.timestamp);

        emit AutomationActionExecuted(actionUidHash, action.payloadHash, uint64(block.timestamp));
    }

    /// @notice Returns action details.
    function getAction(bytes32 actionUidHash) external view returns (AutomationAction memory) {
        AutomationAction storage action = actions[actionUidHash];
        if (action.actionUidHash == bytes32(0)) {
            revert NotFound(actionUidHash);
        }
        return action;
    }

    function _isSupportedActionType(bytes32 actionTypeHash) internal pure returns (bool) {
        return actionTypeHash == keccak256("expire_license")
            || actionTypeHash == keccak256("exhaust_grant")
            || actionTypeHash == keccak256("suspend_asset_grants")
            || actionTypeHash == keccak256("revoke_disputed_license")
            || actionTypeHash == keccak256("anchor_usage_batch")
            || actionTypeHash == keccak256("anchor_audit_batch");
    }
}
