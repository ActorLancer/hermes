// SPDX-License-Identifier: MIT
pragma solidity ^0.8.25;

import {Test} from "forge-std/Test.sol";

import {HermesContractRegistry} from "../src/HermesContractRegistry.sol";

contract HermesContractRegistryTest is Test {
    HermesContractRegistry private registry;

    address private admin = address(0xA11CE);
    address private operator = address(0xB0B);
    address private stranger = address(0xC0FFEE);

    bytes32 private constant VERSION_REGISTRY = keccak256("data_version_registry");

    function setUp() public {
        vm.startPrank(admin);
        registry = new HermesContractRegistry(admin);
        registry.grantRole(registry.OPERATOR_ROLE(), operator);
        vm.stopPrank();
    }

    function testRegisterContractByOperator() public {
        vm.expectEmit(true, true, false, true);
        emit HermesContractRegistry.ContractRegistered(
            VERSION_REGISTRY, address(0x1234), "1.0.0", false, uint64(block.timestamp)
        );

        vm.prank(operator);
        registry.registerContract(VERSION_REGISTRY, address(0x1234), "1.0.0");

        (address addr, string memory version, bool active) = registry.getContract(VERSION_REGISTRY);
        assertEq(addr, address(0x1234));
        assertEq(version, "1.0.0");
        assertTrue(active);
    }

    function testNonOperatorCannotRegister() public {
        vm.prank(stranger);
        vm.expectRevert();
        registry.registerContract(VERSION_REGISTRY, address(0x1234), "1.0.0");
    }

    function testDeactivateContract() public {
        vm.prank(operator);
        registry.registerContract(VERSION_REGISTRY, address(0x1234), "1.0.0");

        vm.expectEmit(true, true, false, true);
        emit HermesContractRegistry.ContractDeactivated(VERSION_REGISTRY, address(0x1234), uint64(block.timestamp));

        vm.prank(operator);
        registry.deactivateContract(VERSION_REGISTRY);

        (,, bool active) = registry.getContract(VERSION_REGISTRY);
        assertFalse(active);
    }

    function testPauseBlocksWrites() public {
        vm.prank(admin);
        registry.pause();

        vm.prank(operator);
        vm.expectRevert();
        registry.registerContract(VERSION_REGISTRY, address(0x1234), "1.0.0");
    }

    function testRegisterContractUpdatePathReplacesExistingRecord() public {
        vm.prank(operator);
        registry.registerContract(VERSION_REGISTRY, address(0x1234), "1.0.0");

        vm.expectEmit(true, true, false, true);
        emit HermesContractRegistry.ContractRegistered(
            VERSION_REGISTRY, address(0x5678), "1.1.0", true, uint64(block.timestamp)
        );

        vm.prank(operator);
        registry.registerContract(VERSION_REGISTRY, address(0x5678), "1.1.0");

        (address addr, string memory version, bool active) = registry.getContract(VERSION_REGISTRY);
        assertEq(addr, address(0x5678));
        assertEq(version, "1.1.0");
        assertTrue(active);
    }
}
