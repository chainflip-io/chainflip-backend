import path from 'path';
import { JoinNodeOptions } from 'shared/join_node';

// Every per-node resource is derived from the node's index: `localnet/init/scripts` allocate the
// same ports in the same order.
const LOCALNET_NODES = ['bashful', 'doc', 'dopey'] as const;
export type LocalnetNode = (typeof LOCALNET_NODES)[number];

const BASE_RPC_PORT = 9944;
const BASE_ENGINE_HEALTH_PORT = 5555;
const KEYS_DIR = path.join(import.meta.dirname, '..', '..', 'localnet', 'init', 'keys');

/** The nodes of a localnet of `nodeCount` nodes that aren't genesis authorities. */
export function nodesToJoin(nodeCount: number): LocalnetNode[] {
  return LOCALNET_NODES.slice(1, nodeCount);
}

export function isLocalnetNode(name: string): name is LocalnetNode {
  return (LOCALNET_NODES as readonly string[]).includes(name);
}

export function localnetJoinOptions(node: LocalnetNode): JoinNodeOptions {
  const index = LOCALNET_NODES.indexOf(node);
  return {
    name: node,
    signingKeyFile: path.join(KEYS_DIR, node, 'signing_key_file'),
    nodeRpcUrl: `http://localhost:${BASE_RPC_PORT + index}`,
    engineHealthUrl: `http://localhost:${BASE_ENGINE_HEALTH_PORT + index}/health`,
  };
}
