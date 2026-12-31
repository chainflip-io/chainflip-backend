import assert from 'assert';
import Web3 from 'web3';
import {
  PublicKey,
  SystemProgram,
  Transaction,
  TransactionInstruction,
  LAMPORTS_PER_SOL,
} from '@solana/web3.js';
import {
  Chain,
  getContractAddress,
  getTronWhaleKeyPair,
  getSolWhaleKeyPair,
  encodeSolAddress,
  solanaNumberOfNonces,
  solanaNumberOfAdditionalNonces,
} from 'shared/utils';
import { sendSol, signAndSendTxSol } from 'shared/send_sol';
import { getSolanaVaultIdl, getKeyManagerAbi } from 'shared/contract_interfaces';
import { signAndSendTxEvm } from 'shared/send_evm';
import { submitGovernanceExtrinsicPolkadot } from 'shared/cf_governance';
import { observeEvent } from 'shared/utils/substrate';
import { Logger } from 'shared/utils/logger';
import { TronWeb } from 'tronweb';

// These use polkadot.js because dedot can't encode a call to a pallet where no call takes arguments:
// it sends `InitializeChain`, but its codec expects `initialize_chain`.

export async function initializeArbitrumChain(logger: Logger) {
  logger.info('Initializing Arbitrum');
  const arbInitializationRequest = observeEvent(logger, 'arbitrumVault:ChainInitialized').event;
  await submitGovernanceExtrinsicPolkadot((api) => api.tx.arbitrumVault.initializeChain());
  await arbInitializationRequest;
}

export async function initializeSolanaChain(logger: Logger) {
  logger.info('Initializing Solana');
  const solInitializationRequest = observeEvent(logger, 'solanaVault:ChainInitialized').event;
  await submitGovernanceExtrinsicPolkadot((api) => api.tx.solanaVault.initializeChain());
  await solInitializationRequest;
}

export async function initializeTronChain(logger: Logger) {
  logger.info('Initializing Tron');
  const tronInitializationRequest = observeEvent(logger, 'tronVault:ChainInitialized').event;
  await submitGovernanceExtrinsicPolkadot((api) => api.tx.tronVault.initializeChain());
  await tronInitializationRequest;
}

export async function initializeAssethubChain(logger: Logger) {
  logger.info('Initializing Assethub');
  const hubInitializationRequest = observeEvent(logger, 'assethubVault:ChainInitialized').event;
  await submitGovernanceExtrinsicPolkadot((api) => api.tx.assethubVault.initializeChain());
  await hubInitializationRequest;
}

export async function initializeBscChain(logger: Logger) {
  logger.info('Initializing BSC');
  const bscInitializationRequest = observeEvent(logger, 'bscVault:ChainInitialized').event;
  await submitGovernanceExtrinsicPolkadot((api) => api.tx.bscVault.initializeChain());
  await bscInitializationRequest;
}

export async function initializeEvmContracts(
  logger: Logger,
  chain: Chain,
  client: Web3,
  key: { pubKeyX: string; pubKeyYParity: string },
) {
  const keyManagerAddress = getContractAddress(chain, 'KEY_MANAGER');

  const keyManagerContract = new client.eth.Contract(
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    (await getKeyManagerAbi()) as any,
    keyManagerAddress,
  );
  const txData = keyManagerContract.methods
    .setAggKeyWithGovKey({
      pubKeyX: key.pubKeyX,
      pubKeyYParity: key.pubKeyYParity === 'Odd' ? 1 : 0,
    })
    .encodeABI();
  await signAndSendTxEvm(logger, chain, { to: keyManagerAddress, value: '0', data: txData });
}

export async function initializeTronContracts(
  tronClient: TronWeb,
  tronKey: { pubKeyX: string; pubKeyYParity: string },
) {
  const keyManagerAddress = getContractAddress('Tron', 'KEY_MANAGER');
  const keyManagerContract = tronClient.contract(
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    (await getKeyManagerAbi()) as any,
    keyManagerAddress,
  );
  await keyManagerContract
    .setAggKeyWithGovKey([tronKey.pubKeyX, tronKey.pubKeyYParity === 'Odd' ? 1 : 0])
    .send({ feeLimit: 100_000_000 }, getTronWhaleKeyPair().privkey);
}

function numberToBuffer(bytes: number, number: number): Buffer {
  const buf = Buffer.alloc(bytes);
  if (bytes === 2) {
    buf.writeUInt16LE(number, 0);
  } else if (bytes === 4) {
    buf.writeUInt32LE(number, 0);
  } else {
    throw new Error('Unsupported byte length');
  }
  return buf;
}

function bigNumberToU64Buffer(number: bigint): Buffer {
  const buf = Buffer.alloc(8);
  buf.writeBigUInt64LE(number, 0);
  return buf;
}

export async function initializeSolanaPrograms(logger: Logger, solKey: string) {
  function createUpgradeAuthorityInstruction(
    programId: PublicKey,
    upgradeAuthority: PublicKey,
    newUpgradeAuthority: PublicKey,
  ): TransactionInstruction {
    const BPF_UPGRADE_LOADER_ID = new PublicKey('BPFLoaderUpgradeab1e11111111111111111111111');
    const [programDataAddress] = PublicKey.findProgramAddressSync(
      [programId.toBuffer()],
      BPF_UPGRADE_LOADER_ID,
    );

    const keys = [
      {
        pubkey: programDataAddress,
        isWritable: true,
        isSigner: false,
      },
      {
        pubkey: upgradeAuthority,
        isWritable: false,
        isSigner: true,
      },
      {
        pubkey: newUpgradeAuthority,
        isWritable: false,
        isSigner: false,
      },
    ];
    return new TransactionInstruction({
      keys,
      programId: BPF_UPGRADE_LOADER_ID,
      data: Buffer.from([4, 0, 0, 0]), // SetAuthority instruction bincode
    });
  }

  const solanaVaultProgramId = new PublicKey(getContractAddress('Solana', 'VAULT'));
  const dataAccount = new PublicKey(getContractAddress('Solana', 'DATA_ACCOUNT'));
  const whaleKeypair = getSolWhaleKeyPair();

  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const vaultIdl: any = await getSolanaVaultIdl();

  const initializeDiscriminatorString = vaultIdl.instructions.find(
    (instruction: { name: string }) => instruction.name === 'initialize',
  ).discriminator;
  const initializeDiscriminator = new Uint8Array(initializeDiscriminatorString.map(Number));

  const solKeyBuffer = Buffer.from(solKey.slice(2), 'hex');
  const newAggKey = new PublicKey(encodeSolAddress(solKey));
  const tokenVaultPda = new PublicKey(getContractAddress('Solana', 'TOKEN_VAULT_PDA'));
  const upgradeSignerPda = new PublicKey('H7G2avdmRSQyVxPcgZJPGXVCPhC61TMAKdvYBRF42zJ9');

  // Fund new Solana Agg key
  logger.info('Funding Solana new aggregate key:', newAggKey.toString());
  await sendSol(logger, solKey, '100');

  // Initialize Vault program
  let tx = new Transaction().add(
    new TransactionInstruction({
      data: Buffer.concat([
        Buffer.from(initializeDiscriminator.buffer),
        solKeyBuffer,
        whaleKeypair.publicKey.toBuffer(), // govkey
        tokenVaultPda.toBuffer(),
        Buffer.from([255]), // tokenVaultPda bump
        upgradeSignerPda.toBuffer(),
        Buffer.from([255]), // upgradeSignerPda bump
        Buffer.from([0]), // suspendedVault (false)
        Buffer.from([1]), // suspendedLegacySwaps (true)
        Buffer.from([0]), // suspendedEventSwaps (false)
        bigNumberToU64Buffer(5n * (BigInt(LAMPORTS_PER_SOL) / 10n)), // minNativeSwapAmount
        numberToBuffer(2, 64), // maxDstAddressLen
        numberToBuffer(4, 10000), // maxCcmMessageLen
        numberToBuffer(4, 1000), // maxCfParametersLen
        numberToBuffer(4, 500), // max_event_accounts
      ]),
      keys: [
        { pubkey: dataAccount, isSigner: false, isWritable: true },
        { pubkey: whaleKeypair.publicKey, isSigner: true, isWritable: false },
        { pubkey: SystemProgram.programId, isSigner: false, isWritable: false },
      ],
      programId: solanaVaultProgramId,
    }),
  );
  await signAndSendTxSol(logger, tx);

  // Set nonce authority to the new AggKey
  const nonceTransactions: Transaction[] = [];
  for (const [nonceNumber, prefix] of [
    [solanaNumberOfNonces, ''],
    [solanaNumberOfAdditionalNonces, '-add-nonce'],
  ]) {
    for (let i = 0; i < Number(nonceNumber); i++) {
      const seed = prefix + i.toString();
      const nonceAccountPubKey = await PublicKey.createWithSeed(
        whaleKeypair.publicKey,
        seed,
        SystemProgram.programId,
      );

      nonceTransactions.push(
        new Transaction().add(
          SystemProgram.nonceAuthorize({
            noncePubkey: nonceAccountPubKey,
            authorizedPubkey: whaleKeypair.publicKey,
            newAuthorizedPubkey: newAggKey,
          }),
        ),
      );
    }
  }
  logger.info(`Updating ${nonceTransactions.length} Solana nonce authorities`);
  await Promise.all(
    nonceTransactions.map(async (nonceTx) => {
      const receipt = await signAndSendTxSol(logger, nonceTx);
      assert.strictEqual(receipt?.meta?.err, null);
    }),
  );

  // Set Vault's upgrade authority to upgradeSignerPda and enable token support
  tx = new Transaction().add(
    createUpgradeAuthorityInstruction(
      solanaVaultProgramId,
      whaleKeypair.publicKey,
      upgradeSignerPda,
    ),
  );

  // Add token support
  const enableTokenSupportDiscriminatorString = vaultIdl.instructions.find(
    (instruction: { name: string }) => instruction.name === 'enable_token_support',
  ).discriminator;
  const enableTokenSupportDiscriminator = new Uint8Array(
    enableTokenSupportDiscriminatorString.map(Number),
  );

  const tokenAndSupportedAccounts = [
    [
      new PublicKey(getContractAddress('Solana', 'SolUsdc')),
      new PublicKey(getContractAddress('Solana', 'SolUsdcTokenSupport')),
    ],
    [
      new PublicKey(getContractAddress('Solana', 'SolUsdt')),
      new PublicKey(getContractAddress('Solana', 'SolUsdtTokenSupport')),
    ],
  ];

  for (const [tokenMintPubkey, tokenSupportedAccount] of tokenAndSupportedAccounts) {
    tx.add(
      new TransactionInstruction({
        data: Buffer.concat([
          Buffer.from(enableTokenSupportDiscriminator.buffer),
          bigNumberToU64Buffer(5n * 10n ** 6n), // minTokenSwapAmount
        ]),
        keys: [
          { pubkey: dataAccount, isSigner: false, isWritable: true },
          { pubkey: whaleKeypair.publicKey, isSigner: true, isWritable: false },
          { pubkey: tokenSupportedAccount, isSigner: false, isWritable: true },
          { pubkey: tokenMintPubkey, isSigner: false, isWritable: false },
          { pubkey: SystemProgram.programId, isSigner: false, isWritable: false },
        ],
        programId: solanaVaultProgramId,
      }),
    );
  }
  await signAndSendTxSol(logger, tx);

  // Set Governance authority to the new AggKey (State Chain)
  const setGovKeyWithGovKeyDiscriminatorString = vaultIdl.instructions.find(
    (instruction: { name: string }) => instruction.name === 'set_gov_key_with_gov_key',
  ).discriminator;
  const setGovKeyWithGovKeyDiscriminator = new Uint8Array(
    setGovKeyWithGovKeyDiscriminatorString.map(Number),
  );
  tx = new Transaction().add(
    new TransactionInstruction({
      data: Buffer.concat([
        Buffer.from(setGovKeyWithGovKeyDiscriminator.buffer),
        newAggKey.toBuffer(), // newGovKey
      ]),
      keys: [
        { pubkey: dataAccount, isSigner: false, isWritable: true },
        { pubkey: whaleKeypair.publicKey, isSigner: true, isWritable: false },
      ],
      programId: solanaVaultProgramId,
    }),
  );
  await signAndSendTxSol(logger, tx);
}
