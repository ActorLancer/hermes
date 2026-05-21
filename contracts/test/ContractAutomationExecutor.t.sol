// SPDX-License-Identifier: MIT
pragma solidity ^0.8.25;

import {Test} from "forge-std/Test.sol";

import {ContractAutomationExecutor} from "../src/ContractAutomationExecutor.sol";

contract ContractAutomationExecutorTest is Test {
    ContractAutomationExecutor private executor;

    address private admin = address(151);
    address private automation = address(152);

    function setUp() public {
        vm.startPrank(admin);
        executor = new ContractAutomationExecutor(admin);
        executor.grantRole(executor.AUTOMATION_ROLE(), automation);
        vm.stopPrank();
    }

    function _hash(string memory v) private pure returns (bytes32) {
        return keccak256(bytes(v));
    }

    function testScheduleAndExecute() public {
        bytes memory payload = abi.encode("expire_license", bytes32(uint256(1)));
        bytes32 action = _hash("action-1");

        vm.prank(automation);
        executor.scheduleAction(
            action, _hash("expire_license"), _hash("license"), keccak256(payload), uint64(block.timestamp), 0
        );

        vm.prank(automation);
        executor.executeAction(action, payload);

        ContractAutomationExecutor.AutomationAction memory a = executor.getAction(action);
        assertTrue(a.executed);
    }

    function testExecuteFailures() public {
        bytes memory payload = abi.encode("payload");
        bytes32 action1 = _hash("a1");

        vm.warp(5 days);

        vm.prank(automation);
        executor.scheduleAction(
            action1,
            _hash("expire_license"),
            _hash("target"),
            keccak256(payload),
            uint64(block.timestamp + 1 days),
            uint64(block.timestamp + 2 days)
        );

        vm.prank(automation);
        vm.expectRevert();
        executor.executeAction(action1, payload);

        bytes32 action2 = _hash("a2");
        vm.prank(automation);
        executor.scheduleAction(
            action2,
            _hash("expire_license"),
            _hash("target"),
            keccak256(payload),
            uint64(block.timestamp - 2 days),
            uint64(block.timestamp - 1 days)
        );

        vm.prank(automation);
        vm.expectRevert();
        executor.executeAction(action2, payload);

        bytes32 action3 = _hash("a3");
        vm.prank(automation);
        executor.scheduleAction(
            action3, _hash("expire_license"), _hash("target"), keccak256(payload), uint64(block.timestamp), 0
        );

        vm.prank(automation);
        vm.expectRevert();
        executor.executeAction(action3, abi.encode("other"));

        vm.prank(automation);
        executor.executeAction(action3, payload);

        vm.prank(automation);
        vm.expectRevert();
        executor.executeAction(action3, payload);
    }
}
