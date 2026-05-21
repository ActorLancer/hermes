// SPDX-License-Identifier: MIT
pragma solidity ^0.8.25;

import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";

import {HermesRoles} from "./HermesRoles.sol";

/// @title HermesContractRegistry
/// @notice Registry for active contract addresses and versions.
contract HermesContractRegistry is HermesRoles, ReentrancyGuard {
    struct ContractRecord {
        address contractAddress;
        string version;
        bool active;
        uint64 updatedAt;
    }

    mapping(bytes32 name => ContractRecord) private records;

    event ContractRegistered(
        bytes32 indexed name, address indexed contractAddress, string version, bool replaced, uint64 updatedAt
    );

    event ContractDeactivated(bytes32 indexed name, address indexed contractAddress, uint64 updatedAt);

    constructor(address admin) HermesRoles(admin) {}

    /// @notice Register or replace an active contract record.
    function registerContract(bytes32 name, address contractAddress, string calldata version)
        external
        onlyRole(OPERATOR_ROLE)
        whenNotPaused
        nonReentrant
    {
        _requireNonZeroHash(name);
        _requireNonZeroAddress(contractAddress);
        _requireNonEmptyString(version);

        bool replaced = records[name].contractAddress != address(0);

        records[name] = ContractRecord({
            contractAddress: contractAddress, version: version, active: true, updatedAt: uint64(block.timestamp)
        });

        emit ContractRegistered(name, contractAddress, version, replaced, uint64(block.timestamp));
    }

    /// @notice Read current contract record.
    function getContract(bytes32 name)
        external
        view
        returns (address contractAddress, string memory version, bool active)
    {
        ContractRecord storage rec = records[name];
        return (rec.contractAddress, rec.version, rec.active);
    }

    /// @notice Mark a contract record inactive.
    function deactivateContract(bytes32 name) external onlyRole(OPERATOR_ROLE) whenNotPaused nonReentrant {
        _requireNonZeroHash(name);

        ContractRecord storage rec = records[name];
        if (rec.contractAddress == address(0)) {
            revert NotFound(name);
        }
        if (!rec.active) {
            revert InvalidStatus(0);
        }

        rec.active = false;
        rec.updatedAt = uint64(block.timestamp);

        emit ContractDeactivated(name, rec.contractAddress, uint64(block.timestamp));
    }
}
