#!/usr/bin/env -S pnpm tsx
// INSTRUCTIONS
//
// Joins running localnet nodes to the network as validators: funds their accounts, registers
// them as validators, sets their session keys and starts bidding. The nodes become authorities
// in the next rotation. Several nodes join concurrently.
//
// The node and engine of each given node must already be running.
// For example: ./commands/join_node.ts doc dopey

import { runWithTimeoutAndExit } from 'shared/utils';
import { globalLogger, loggerChild } from 'shared/utils/logger';
import { newChainflipIO } from 'shared/utils/chainflip_io';
import { joinNode } from 'shared/join_node';
import { isLocalnetNode, localnetJoinOptions } from 'shared/localnet_nodes';

async function main(): Promise<void> {
  const nodes = process.argv.slice(2);
  if (nodes.length === 0) {
    throw new Error('Usage: ./commands/join_node.ts <node name>...');
  }

  const cf = await newChainflipIO(loggerChild(globalLogger, 'join_node'), []);
  await cf.all(
    nodes.map((node) => {
      if (!isLocalnetNode(node)) {
        throw new Error(`Unknown localnet node: ${node}`);
      }
      return (subcf) => joinNode(subcf, localnetJoinOptions(node));
    }),
  );
}

await runWithTimeoutAndExit(main(), 600);
