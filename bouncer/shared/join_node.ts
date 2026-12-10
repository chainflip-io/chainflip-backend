import { readFileSync } from 'fs';
import path from 'path';
import { createStateChainKeypair, sleep, waitForNodeHealthy } from 'shared/utils';
import { fundFlip } from 'shared/fund_flip';
import { getChainflipApi } from 'shared/utils/substrate';
import { ChainflipIO } from 'shared/utils/chainflip_io';
import { accountRolesAccountRoleRegisteredEvent } from 'generated/events/accountRoles/accountRoleRegistered';
import { validatorStartedBiddingEvent } from 'generated/events/validator/startedBidding';

// Every per-node resource is derived from the node's index: `localnet/init/scripts` allocate the
// same ports in the same order.
const LOCALNET_NODES = ['bashful', 'doc', 'dopey'] as const;
export type LocalnetNode = (typeof LOCALNET_NODES)[number];

const BASE_RPC_PORT = 9944;
const BASE_ENGINE_HEALTH_PORT = 5555;
const KEYS_DIR = path.join(import.meta.dirname, '..', '..', 'localnet', 'init', 'keys');

// Matches the genesis authority's funding, so that joining doesn't lower the bond.
const FUNDING_AMOUNT_FLIP = '5000';
// The engine submits its first heartbeat a minute after its account gets the Validator role.
const ENGINE_READY_TIMEOUT_SECONDS = 240;

/** The nodes of a localnet of `nodeCount` nodes that aren't genesis authorities. */
export function nodesToJoin(nodeCount: number): LocalnetNode[] {
  return LOCALNET_NODES.slice(1, nodeCount);
}

export function isLocalnetNode(name: string): name is LocalnetNode {
  return (LOCALNET_NODES as readonly string[]).includes(name);
}

/** Generates session keys in the node's own keystore, with a proof that `owner` holds them. */
async function generateSessionKeys(rpcPort: number, owner: Uint8Array) {
  const response = await fetch(`http://localhost:${rpcPort}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({
      jsonrpc: '2.0',
      id: 1,
      method: 'author_rotateKeysWithOwner',
      params: [`0x${Buffer.from(owner).toString('hex')}`],
    }),
  });
  const { result, error } = (await response.json()) as {
    result?: { keys: `0x${string}`; proof?: `0x${string}` | null };
    error?: unknown;
  };
  if (!result) {
    throw new Error(`author_rotateKeysWithOwner failed: ${JSON.stringify(error)}`);
  }
  // Opaque session keys are the concatenated public keys, in the order the runtime declares them.
  const keys = result.keys.slice(2);
  if (keys.length !== 128) {
    throw new Error(`Expected an aura and a grandpa key, got ${result.keys}`);
  }
  return {
    keys: {
      aura: `0x${keys.slice(0, 64)}` as const,
      grandpa: `0x${keys.slice(64)}` as const,
    },
    proof: result.proof ?? '0x',
  };
}

async function engineIsRunning(healthPort: number): Promise<boolean> {
  try {
    const response = await fetch(`http://localhost:${healthPort}/health`);
    return (await response.text()).trim() === 'RUNNING';
  } catch {
    return false;
  }
}

/**
 * Takes a running localnet node and engine that are not part of the network yet, and makes the
 * node's account a validator that qualifies for the next auction.
 *
 * Everything the auction checks is in place when this returns: funds, the Validator role, session
 * keys, and (submitted by the node's engine) a peer id, a CFE version and a heartbeat.
 * Steps that are already done are skipped, so it can be re-run.
 */
export async function joinNode<A = []>(parentCf: ChainflipIO<A>, node: LocalnetNode) {
  const index = LOCALNET_NODES.indexOf(node);
  const rpcPort = BASE_RPC_PORT + index;
  const healthPort = BASE_ENGINE_HEALTH_PORT + index;

  const seed = readFileSync(path.join(KEYS_DIR, node, 'signing_key_file'), 'utf8').trim();
  const keypair = createStateChainKeypair(`0x${seed}`);
  const { address } = keypair;
  const cf = parentCf.withChildLogger(node).with({ account: { name: node, keypair } });

  await waitForNodeHealthy(cf.logger, true, 'http://localhost', rpcPort);
  await using chainflip = await getChainflipApi();

  if ((await chainflip.query.flip.account(address)).balance === 0n) {
    cf.info(`Funding ${address} with ${FUNDING_AMOUNT_FLIP} FLIP`);
    await fundFlip(cf, address, FUNDING_AMOUNT_FLIP);
  }

  const role = await chainflip.query.accountRoles.accountRoles(address);
  if (role === undefined || role === 'Unregistered') {
    cf.info('Registering as a validator');
    await cf.submitExtrinsic({
      extrinsic: (api) => api.tx.validator.registerAsValidator(),
      expectedEvent: accountRolesAccountRoleRegisteredEvent.refine(
        (event) => event.accountId === address,
      ),
    });
  } else if (role !== 'Validator') {
    throw new Error(`${address} can't join as a validator: it already has the ${role} role`);
  }

  if ((await chainflip.query.session.nextKeys(address)) === undefined) {
    cf.info('Setting session keys');
    const { keys, proof } = await generateSessionKeys(rpcPort, keypair.publicKey);
    await cf.submitExtrinsic({ extrinsic: (api) => api.tx.validator.setKeys(keys, proof) });
  }

  cf.info('Waiting for the engine to register its peer id and CFE version, and to heartbeat');
  const engineIsReady = async () => {
    const [peerId, cfeVersion, lastHeartbeat] = await Promise.all([
      chainflip.query.validator.accountPeerMapping(address),
      chainflip.query.validator.nodeCFEVersion(address),
      chainflip.query.reputation.lastHeartbeat(address),
    ]);
    return (
      (await engineIsRunning(healthPort)) &&
      peerId !== undefined &&
      cfeVersion.major + cfeVersion.minor + cfeVersion.patch > 0 &&
      lastHeartbeat !== undefined
    );
  };
  for (let waited = 0; !(await engineIsReady()); waited += 3) {
    if (waited >= ENGINE_READY_TIMEOUT_SECONDS) {
      throw new Error(
        `${node}'s engine was not ready after ${ENGINE_READY_TIMEOUT_SECONDS}s. Check /tmp/chainflip/${node}/chainflip-engine.*log`,
      );
    }
    await sleep(3000);
  }

  if (!(await chainflip.query.validator.activeBidder()).some((bidder) => bidder.eq(address))) {
    cf.info('Starting to bid');
    await cf.submitExtrinsic({
      extrinsic: (api) => api.tx.validator.startBidding(),
      expectedEvent: validatorStartedBiddingEvent.refine((event) => event.accountId === address),
    });
  }

  cf.info(`${node} (${address}) is ready for the next auction`);
}
