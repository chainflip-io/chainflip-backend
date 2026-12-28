import { readFileSync } from 'fs';
import { createStateChainKeypair, sleep, waitForNodeHealthy } from 'shared/utils';
import { fundFlip } from 'shared/fund_flip';
import { getChainflipApi } from 'shared/utils/substrate';
import { ChainflipIO, partialAccountFromUri } from 'shared/utils/chainflip_io';
import { AccountRole, setupAccount } from 'shared/setup_account';
import { validatorOperatorAcceptedByValidatorEvent } from 'generated/events/validator/operatorAcceptedByValidator';
import { validatorStartedBiddingEvent } from 'generated/events/validator/startedBidding';
import { validatorValidatorClaimedEvent } from 'generated/events/validator/validatorClaimed';

export type JoinNodeOptions = {
  /** Labels logs and errors, and names the operator that manages the node. */
  name: string;
  /** File holding the hex seed of the node's State Chain account. */
  signingKeyFile: string;
  /** The joining node's own RPC: session keys have to be generated in its keystore. */
  nodeRpcUrl: string;
  engineHealthUrl: string;
  fundingAmountFlip?: string;
  engineReadyTimeoutSeconds?: number;
};

// Matches the funding of a localnet's genesis authority, so that joining doesn't lower the bond.
const DEFAULT_FUNDING_AMOUNT_FLIP = '5000';
// The engine submits its first heartbeat a minute after its account gets the Validator role.
const DEFAULT_ENGINE_READY_TIMEOUT_SECONDS = 240;

/** Generates session keys in the node's own keystore, with a proof that `owner` holds them. */
async function generateSessionKeys(nodeRpcUrl: string, owner: Uint8Array) {
  const response = await fetch(nodeRpcUrl, {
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

async function engineIsRunning(engineHealthUrl: string): Promise<boolean> {
  try {
    const response = await fetch(engineHealthUrl);
    return (await response.text()).trim() === 'RUNNING';
  } catch {
    return false;
  }
}

/**
 * Takes a running node and engine that are not part of the network yet, and makes the node's
 * account a validator that qualifies for the next auction.
 *
 * Everything the auction checks is in place when this returns: funds, the Validator role, session
 * keys, and (submitted by the node's engine) a peer id, a CFE version and a heartbeat.
 * Steps that are already done are skipped, so it can be re-run.
 */
export async function joinNode<A = []>(parentCf: ChainflipIO<A>, options: JoinNodeOptions) {
  const {
    name,
    signingKeyFile,
    nodeRpcUrl,
    engineHealthUrl,
    fundingAmountFlip = DEFAULT_FUNDING_AMOUNT_FLIP,
    engineReadyTimeoutSeconds = DEFAULT_ENGINE_READY_TIMEOUT_SECONDS,
  } = options;

  const seed = readFileSync(signingKeyFile, 'utf8').trim();
  const keypair = createStateChainKeypair(`0x${seed}`);
  const { address } = keypair;
  const cf = parentCf.withChildLogger(name).with({ account: { name, keypair } });

  const rpc = new URL(nodeRpcUrl);
  await waitForNodeHealthy(cf.logger, true, `${rpc.protocol}//${rpc.hostname}`, Number(rpc.port));
  await using chainflip = await getChainflipApi();

  if ((await chainflip.query.flip.account(address)).balance === 0n) {
    cf.info(`Funding ${address} with ${fundingAmountFlip} FLIP`);
    await fundFlip(cf, address, fundingAmountFlip);
  }

  const role = await chainflip.query.accountRoles.accountRoles(address);
  if (role === undefined || role === 'Unregistered') {
    // An account only becomes a validator by accepting the claim of an operator.
    const operatorUri = `//Operator_${name}` as const;
    const operator = (await setupAccount(cf, operatorUri, AccountRole.Operator)).address;

    const claims = await chainflip.query.validator.claimedValidators(address);
    if (!claims.some((claimant) => claimant.eq(operator))) {
      cf.info(`Claiming as a validator of ${operatorUri}`);
      await cf.with({ account: partialAccountFromUri(operatorUri) }).submitExtrinsic({
        extrinsic: (api) => api.tx.validator.claimValidator(address),
        expectedEvent: validatorValidatorClaimedEvent.refine(
          (event) => event.validator === address && event.operator === operator,
        ),
      });
    }

    cf.info(`Registering as a validator of ${operatorUri}`);
    await cf.submitExtrinsic({
      extrinsic: (api) => api.tx.validator.acceptOperator(operator),
      expectedEvent: validatorOperatorAcceptedByValidatorEvent.refine(
        (event) => event.validator === address && event.operator === operator,
      ),
    });
  } else if (role !== 'Validator') {
    throw new Error(`${address} can't join as a validator: it already has the ${role} role`);
  }

  if ((await chainflip.query.session.nextKeys(address)) === undefined) {
    cf.info('Setting session keys');
    const { keys, proof } = await generateSessionKeys(nodeRpcUrl, keypair.publicKey);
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
      (await engineIsRunning(engineHealthUrl)) &&
      peerId !== undefined &&
      cfeVersion.major + cfeVersion.minor + cfeVersion.patch > 0 &&
      lastHeartbeat !== undefined
    );
  };
  for (let waited = 0; !(await engineIsReady()); waited += 3) {
    if (waited >= engineReadyTimeoutSeconds) {
      throw new Error(
        `${name}'s engine (${engineHealthUrl}) was not ready after ${engineReadyTimeoutSeconds}s. Check its log.`,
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

  cf.info(`${name} (${address}) is ready for the next auction`);
}
