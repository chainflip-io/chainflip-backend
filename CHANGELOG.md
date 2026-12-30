# Changelog

All notable changes included in each Chainflip release will be documented in this file.

## [2.3.14] - 2026-12-29

### Chores

- Turn off CCM support for Assethub. Swaps to Assethub assets that include a CCM are rejected
- Use separate account ID ranges for Assethub deposit channels and CCMs

## [2.3.13] - 2026-12-24

### Fixes

- Emit `OperatorAcceptedByValidator` after `AccountRoleRegistered` when a validator registers by accepting an operator, so that indexers see the registration first ([#7190](https://github.com/chainflip-io/chainflip-backend/issues/7190))

### Chores

- Update the Assethub metadata used by the engine to 2.8.0

## [2.3.12] - 2026-12-17

### Fixes

- Recover rotations from key verification failures that blame nobody: retry the key verification, and restart from keygen when key handover fails with no offenders ([#7168](https://github.com/chainflip-io/chainflip-backend/issues/7168))
- Update the hard-coded fallback prices for fee estimation to current market prices. Assets without an oracle price (FLIP, DOT, TRX, BNB, WBTC and cbBTC) use them when a simulated swap fails

### Chores

- Remove the incident recovery accounting migrations, which ran in 2.3.11, so they can't run again

## [2.3.11] - 2026-12-16

### Features

- Network lockdown: every validator must be managed by an operator, and only governance can register operators. Validators register by accepting an operator's claim, and deregistering an operator deregisters its validators. The upgrade removes operators that aren't on the network's whitelist, together with their validators and delegations, and then removes validators that have no operator
- Incident recovery accounting (Berghain only): closes every pool order, trading strategy, loan, and lending and boost position, records each account's balance in the affected assets as a recovery balance, and records the affected vault balances in `RecoveryFund`. Reconciled in-flight operations are recorded and the affected fetches are restarted

### Fixes

- Backport upstream libzmq fixes to the engine's bundled libzmq: a double free when a pipe is torn down, UBSan alignment fixes, and a cache-line size fallback when `getconf` doesn't report one

## [2.3.10] - 2026-11-25

### Features

- Admit only current and incoming authorities to the engine's p2p network, and connect to peers only when needed. Engines wait one block before sending their first keygen or handover message, so other engines have admitted the rotation candidates by then

### Fixes

- Ignore a ZMTP PING without the mandatory TTL in the engine's bundled libzmq
- Handle the carry when rounding up an all-ones mantissa in limit order calculations, which overflowed
- Update the Perseverance bootnodes after the validator migration
- Cargo audit: bump yamux, serde_json, snow and url, and build curve25519-dalek with its serial backend on x86_64

### Chores

- Package only the current engine library with the engine runner

## [2.3.9] - 2026-11-21

### Features

- Disable sub-accounts pending redesign ([#7143](https://github.com/chainflip-io/chainflip-backend/issues/7143))

### Chores

- Vendor the engine's zmq dependency and build libzmq 4.3.4

## [2.3.8] - 2026-11-17

### Features

- Require the Liquidity Provider role to delegate once governance schedules FLIP 2.1: from then on, `delegate` registers unregistered accounts as Liquidity Providers, and existing delegators are given the role when the activation epoch is set. Liquidity Providers can't deregister while delegating ([#6738](https://github.com/chainflip-io/chainflip-backend/issues/6738))
- Keep the Liquidity Provider role after undelegating ([#7053](https://github.com/chainflip-io/chainflip-backend/issues/7053))
- Let any governance member apply emergency safe-mode presets that only switch features off, without waiting for a vote ([#7092](https://github.com/chainflip-io/chainflip-backend/issues/7092))

### Fixes

- Bond every managed validator at least the epoch bond ([#7106](https://github.com/chainflip-io/chainflip-backend/issues/7106))
- Run every deregistration check regardless of the account's role ([#7070](https://github.com/chainflip-io/chainflip-backend/issues/7070))
- Bound each operator's list of delegation exceptions to 1,000 entries ([#7083](https://github.com/chainflip-io/chainflip-backend/issues/7083))
- Reject operator settings updates during the auction phase, so that delegators always see a fee change before the auction that uses it ([#7127](https://github.com/chainflip-io/chainflip-backend/issues/7127))
- Bump rust-zmq to fix the libzmq assertion that aborts engines ([#7117](https://github.com/chainflip-io/chainflip-backend/issues/7117))
- Only advance block witnessing on new headers, not on resolved optimistic elections, so that a stalled header witness after a reorg can't expire events before their replacement blocks are processed ([#7129](https://github.com/chainflip-io/chainflip-backend/issues/7129))

### Testing

- Close FLIP 2.1 testing gaps, and keep the reason when the FLIP transfer to the gateway is skipped ([#7091](https://github.com/chainflip-io/chainflip-backend/issues/7091))

## [2.3.7] - 2026-11-10

### Fixes

- Refund BSC broadcasts sent as legacy transactions, which engines signing with ethers-rs produce on BSC ([#7104](https://github.com/chainflip-io/chainflip-backend/issues/7104))

## [2.3.6] - 2026-11-09

### Fixes

- Get `cf_supported_assets` from the runtime, so a node upgraded ahead of the runtime doesn't advertise assets the runtime doesn't support yet ([#7093](https://github.com/chainflip-io/chainflip-backend/issues/7093))
- Value in-flight liquidations per loan as if settled, so the liquidation fee no longer depends on the order the liquidation swaps execute in ([#7065](https://github.com/chainflip-io/chainflip-backend/issues/7065))
- Don't let the finalized-head watcher block scope exit, which made `chainflip-cli` commands hang after completing ([#7088](https://github.com/chainflip-io/chainflip-backend/issues/7088))

## [2.3.5] - 2026-11-05

### Features

- Delay refunds of rejected deposits, with the delay and the deposit channel cleanup retry interval set through pallet config governance ([#6929](https://github.com/chainflip-io/chainflip-backend/issues/6929))

## [2.3.4] - 2026-11-04

### Fixes

- Handle failed Solana egress transactions ([#7080](https://github.com/chainflip-io/chainflip-backend/issues/7080))
- Use the 200ms Solana slot time ([#7061](https://github.com/chainflip-io/chainflip-backend/issues/7061))
- Make EIP-712 signing hashes commit to every array element ([#6917](https://github.com/chainflip-io/chainflip-backend/issues/6917))
- Round down in delegation `distribute` so payouts never exceed the total ([#6985](https://github.com/chainflip-io/chainflip-backend/issues/6985))
- List enabled assets for Amber in safe mode set JSON ([#7066](https://github.com/chainflip-io/chainflip-backend/issues/7066))
- Only re-sign failed calls on EVM chains, so an aborted Assethub call can't be paid out a second time.
- Charge the transaction fee for non-native signed calls.
- Don't let a delegator shed its bond before the next rotation: LPs can't deregister while bonded, brokers can't delegate, delegators can't register as brokers, and a bonded account can't open a private BTC channel.

### Refactor

- Speed up EIP-712 payload construction and hashing ([#6920](https://github.com/chainflip-io/chainflip-backend/issues/6920))
- Read Solana state at `finalized` commitment instead of `confirmed` ([#7079](https://github.com/chainflip-io/chainflip-backend/issues/7079))

## [2.3.3] - 2026-10-27

### Features

- Broker recovery accounts for failed deposits ([#6954](https://github.com/chainflip-io/chainflip-backend/issues/6954))
- Witness finalized blocks for BSC ([#6969](https://github.com/chainflip-io/chainflip-backend/issues/6969))
- Reset assethub election on perseverance and sisyphos ([#6972](https://github.com/chainflip-io/chainflip-backend/issues/6972))
- Migration to set witness margin on running networks
- Batch election instances votes into one engine extrinsic call ([#6844](https://github.com/chainflip-io/chainflip-backend/issues/6844))
- Range order minimum ([#6892](https://github.com/chainflip-io/chainflip-backend/issues/6892))

### Fixes

- Guard reward and slash distribution against a missing epoch bond ([#6942](https://github.com/chainflip-io/chainflip-backend/issues/6942))
- Remove old trading strategies and add a maximum tick limit ([#6949](https://github.com/chainflip-io/chainflip-backend/issues/6949))
- Harden composite vote reconstruction in cf-elections ([#6931](https://github.com/chainflip-io/chainflip-backend/issues/6931))
- Clear failed CCM call on late broadcast success ([#6965](https://github.com/chainflip-io/chainflip-backend/issues/6965))
- Bound BHW vote length at decode ([#7020](https://github.com/chainflip-io/chainflip-backend/issues/7020))
- Mark channel as `Pending` only when fetch construction succeeds ([#7014](https://github.com/chainflip-io/chainflip-backend/issues/7014))
- Avoid producing a change UTXO with amount < DUST_LIMIT ([#7013](https://github.com/chainflip-io/chainflip-backend/issues/7013))
- Assethub reorg detection ([#7002](https://github.com/chainflip-io/chainflip-backend/issues/7002))
- Monitoring api version check ([#6935](https://github.com/chainflip-io/chainflip-backend/issues/6935))
- Set bsc safety margin at genesis
- Transfer flip on chain checks whitelist ([#6946](https://github.com/chainflip-io/chainflip-backend/issues/6946))
- Use the actual 2s Assethub block time ([#6934](https://github.com/chainflip-io/chainflip-backend/issues/6934))
- Bound the cost of validating non-native signed calls ([#6918](https://github.com/chainflip-io/chainflip-backend/issues/6918))
- Reject eth_getLogs responses that don't match the filter ([#6910](https://github.com/chainflip-io/chainflip-backend/issues/6910))
- Derive affiliate account id from the withdrawal address ([#6909](https://github.com/chainflip-io/chainflip-backend/issues/6909))
- Always update solana delta ingress properties
- Don't let a validator accept a deregistered operator
- Don't let a single authority set the MonotonicChange block height
- Refund the fee of an external transaction at most once
- Bound the length of SC Utils calls
- Only accept GRANDPA equivocation reports against the current validators
- Don't panic on a SignatureAccepted event from a contract creation
- Don't drop egress fees withheld during reconciliation
- Return utxos to the pool when consolidation isn't worth the fee
- Keep accounts with a pending redemption alive
- Don't panic in `delegate` when operator settings are missing
- Don't panic on a missing redemption reserve in the witnessed redemption paths
- Keep pending auction stake locked until the new epoch bonds it
- Compound per-leg oracle deltas in live price protection
- Never emit best headers from the finalized head subscription
- Prevent abandoned requests from deadlocking the Assethub RPC client
- Bound EncodedAddress::Btc length
- Assign BTC UTXOs to the correct key
- Reject non-standard Bitcoin refund scripts
- Engine p2p router heartbeat + keyed routing ([#6921](https://github.com/chainflip-io/chainflip-backend/issues/6921))

### Refactor

- Build RejectCall inside a storage layer, matching AllBatch ([#6915](https://github.com/chainflip-io/chainflip-backend/issues/6915))

## [2.3.2] - 2026-09-17

### Features

- Additional debug logs for multisig ([#6871](https://github.com/chainflip-io/chainflip-backend/issues/6871))
- Bouncer seedable ccm ([#6822](https://github.com/chainflip-io/chainflip-backend/issues/6822))
- Aggregate commitments before deriving party pubkeys in keygen ([#6882](https://github.com/chainflip-io/chainflip-backend/issues/6882))

### Fixes

- Count pending interest as debt in lending risk checks ([#6873](https://github.com/chainflip-io/chainflip-backend/issues/6873))
- Report the underlying error when the retrier gives up ([#6838](https://github.com/chainflip-io/chainflip-backend/issues/6838))
- Report bad bitcoin RPC responses instead of decode errors (([PRO-1083](https://linear.app/chainflip/issue/PRO-1083))) ([#6802](https://github.com/chainflip-io/chainflip-backend/issues/6802))
- Do not remove active zmq connection prematurely ([#6861](https://github.com/chainflip-io/chainflip-backend/issues/6861))
- Cap managed validator bids by max_bid in cf_operator_info ([#6855](https://github.com/chainflip-io/chainflip-backend/issues/6855))
- Reject multiple deposits sharing the same tx_id (#6826) ([#6826](https://github.com/chainflip-io/chainflip-backend/issues/6826))

## [2.3.1] - 2026-08-31

### Fixes

- Support for splitting Engine runner args with equal sign.

## [2.3.0] - 2026-08-28

### Features

- Include Chain in FailedToBroadcastTransaction ([#6810](https://github.com/chainflip-io/chainflip-backend/issues/6810))
- Add `validator rotate-keys` subcommand ([#6806](https://github.com/chainflip-io/chainflip-backend/issues/6806))
- Ensure broadcasts are retried a minimum number of times ([#6808](https://github.com/chainflip-io/chainflip-backend/issues/6808))
- Auto deregister lp when redeem all ([#6809](https://github.com/chainflip-io/chainflip-backend/issues/6809))
- Bouncer advanced commands ([#6722](https://github.com/chainflip-io/chainflip-backend/issues/6722))
- Runtime profiling feature ([#6801](https://github.com/chainflip-io/chainflip-backend/issues/6801))
- Add fee rewards activation script ([#6764](https://github.com/chainflip-io/chainflip-backend/issues/6764))
- Extrinsic for moving funds from vault to native balance ([#6789](https://github.com/chainflip-io/chainflip-backend/issues/6789))
- Update bsc gas estimation constants ([#6784](https://github.com/chainflip-io/chainflip-backend/issues/6784))
- Assethub elections ([#6740](https://github.com/chainflip-io/chainflip-backend/issues/6740))
- Inventory strategy support for different decimal assets ([#6772](https://github.com/chainflip-io/chainflip-backend/issues/6772))
- Validator max bid ([#6727](https://github.com/chainflip-io/chainflip-backend/issues/6727))
- Relocate bound broker addresses to cf-asset-balances ([#6734](https://github.com/chainflip-io/chainflip-backend/issues/6734))
- Flip 2.1 ([#6603](https://github.com/chainflip-io/chainflip-backend/issues/6603))
- Update bsc contract addresses ([#6733](https://github.com/chainflip-io/chainflip-backend/issues/6733))
- Bouncer aggregate/generic events ([#6691](https://github.com/chainflip-io/chainflip-backend/issues/6691))
- Add cbbtc support ([#6713](https://github.com/chainflip-io/chainflip-backend/issues/6713))
- Asset withdrawal whitelist ([#6708](https://github.com/chainflip-io/chainflip-backend/issues/6708))
- Bouncer type safe client ([#6668](https://github.com/chainflip-io/chainflip-backend/issues/6668))
- Set bsc min fee per gas ([#6719](https://github.com/chainflip-io/chainflip-backend/issues/6719))
- Support more types in migration system ([#6682](https://github.com/chainflip-io/chainflip-backend/issues/6682))
- Trading strategy on idle weight calculation ([#6695](https://github.com/chainflip-io/chainflip-backend/issues/6695))
- Add min to order amount ([#6620](https://github.com/chainflip-io/chainflip-backend/issues/6620))
- Automatic cherry picks from release to main ([#6664](https://github.com/chainflip-io/chainflip-backend/issues/6664))
- Bsc integration ([#6396](https://github.com/chainflip-io/chainflip-backend/issues/6396))
- Collect outstanding interest on settlement ([#6665](https://github.com/chainflip-io/chainflip-backend/issues/6665))
- Introduce migration system ([#6601](https://github.com/chainflip-io/chainflip-backend/issues/6601))
- Bouncer improvements ([#6662](https://github.com/chainflip-io/chainflip-backend/issues/6662))
- Open deposit channel defence-in-depth checks ([#6671](https://github.com/chainflip-io/chainflip-backend/issues/6671))
- Configurable per-chain refund multiplier ([#6675](https://github.com/chainflip-io/chainflip-backend/issues/6675))
- Simplify lending network fee collection ([#6631](https://github.com/chainflip-io/chainflip-backend/issues/6631))
- Don't refund rejection below dust egress limit ([#6642](https://github.com/chainflip-io/chainflip-backend/issues/6642))
- Remove lending whitelist ([#6650](https://github.com/chainflip-io/chainflip-backend/issues/6650))
- Remove unused broker_fee fields ([#6637](https://github.com/chainflip-io/chainflip-backend/issues/6637))
- Grandpa delegation benchmarks ([#6645](https://github.com/chainflip-io/chainflip-backend/issues/6645))
- Version bump to 2.3 and remove old migrations ([#6611](https://github.com/chainflip-io/chainflip-backend/issues/6611))

### Fixes

- Only treat AlreadyImported as broadcast-submit success on Assethub ([#6807](https://github.com/chainflip-io/chainflip-backend/issues/6807))
- Ensure Flip is credited to account when opening channel with FLIP ([#6790](https://github.com/chainflip-io/chainflip-backend/issues/6790))
- Enforce withdrawal safe mode on affiliate withdrawals ([#6773](https://github.com/chainflip-io/chainflip-backend/issues/6773))
- Redemption edge case ([#6787](https://github.com/chainflip-io/chainflip-backend/issues/6787))
- Bouncer resubmit assethub txs that fail to be included ([#6782](https://github.com/chainflip-io/chainflip-backend/issues/6782))
- Solana nonce test flakiness ([#6788](https://github.com/chainflip-io/chainflip-backend/issues/6788))
- Improve BHW startup consensus ([#6774](https://github.com/chainflip-io/chainflip-backend/issues/6774))
- Validate lending interest payment interval (([PRO-2966](https://linear.app/chainflip/issue/PRO-2966))) ([#6785](https://github.com/chainflip-io/chainflip-backend/issues/6785))
- Update Solana localnet connection to use 127.0.0.1 ([#6777](https://github.com/chainflip-io/chainflip-backend/issues/6777))
- Implement more selective process killing in localnet scripts ([#6778](https://github.com/chainflip-io/chainflip-backend/issues/6778))
- Save generated keys before displaying them (([PRO-2955](https://linear.app/chainflip/issue/PRO-2955))) ([#6781](https://github.com/chainflip-io/chainflip-backend/issues/6781))
- Increase timeout for `CheckAvailabilityAllSolanaNonces` test. ([#6780](https://github.com/chainflip-io/chainflip-backend/issues/6780))
- Gate generated Arbitrary impls on the proptest feature ([#6779](https://github.com/chainflip-io/chainflip-backend/issues/6779))
- Scale StablecoinDefaults to each asset's decimals ([#6768](https://github.com/chainflip-io/chainflip-backend/issues/6768))
- Retry assethub vault creation extrinsic on startup ([#6769](https://github.com/chainflip-io/chainflip-backend/issues/6769))
- Resubmit pending Assethub broadcasts and re-enable Assethub in AllSwaps ([#6741](https://github.com/chainflip-io/chainflip-backend/issues/6741))
- Lp deregistration checks in-progress swap ([#6746](https://github.com/chainflip-io/chainflip-backend/issues/6746))
- Handle BSC in `cf_ingress_egress_events` rpc. ([#6743](https://github.com/chainflip-io/chainflip-backend/issues/6743))
- Clear next epoch snapshots when rotation starts ([#6732](https://github.com/chainflip-io/chainflip-backend/issues/6732))
- Continue accruing interest even if oracle prices aren't available ([#6730](https://github.com/chainflip-io/chainflip-backend/issues/6730))
- Call outer witness function instead of inner for vault swaps ([#6725](https://github.com/chainflip-io/chainflip-backend/issues/6725))
- Correctly finalise boosted vault deposits when lost ([#6715](https://github.com/chainflip-io/chainflip-backend/issues/6715))
- Cf_lp_total_balances no longer double counts supply funds ([#6716](https://github.com/chainflip-io/chainflip-backend/issues/6716))
- Vote extrinsic benchmark correctly process n votes ([#6717](https://github.com/chainflip-io/chainflip-backend/issues/6717))
- Remove implicit sqrt price conversions ([#6581](https://github.com/chainflip-io/chainflip-backend/issues/6581))
- Move lp agg stats update to on_idle hook ([#6710](https://github.com/chainflip-io/chainflip-backend/issues/6710))
- Limit witness culling ([#6705](https://github.com/chainflip-io/chainflip-backend/issues/6705))
- Account for db reads/writes in benchmark weight analysis ([#6703](https://github.com/chainflip-io/chainflip-backend/issues/6703))
- Implement on_idle hook for pruning expired vault start block numbers ([#6641](https://github.com/chainflip-io/chainflip-backend/issues/6641))
- Assethub balance witnessing ([#6618](https://github.com/chainflip-io/chainflip-backend/issues/6618))
- Small lending refactors/optimisations ([#6652](https://github.com/chainflip-io/chainflip-backend/issues/6652))
- Cleanup oracle and inventory based ASS ([#6617](https://github.com/chainflip-io/chainflip-backend/issues/6617))
- Zero price defense ([#6596](https://github.com/chainflip-io/chainflip-backend/issues/6596))
- Is oracle supported function for price feed api ([#6607](https://github.com/chainflip-io/chainflip-backend/issues/6607))

## [2.2.19] - 2026-10-14

### Fixes

- Keep pending auction stake locked until the new epoch bonds it.
- Don't panic on a missing redemption reserve when witnessing a redemption.
- Don't panic when delegating to an operator with missing settings.
- Keep accounts with a pending redemption alive until the redemption is settled.
- Return UTXOs to the pool when consolidating them isn't worth the fee.
- Keep egress fees withheld during reconciliation.
- Engine: don't panic on a `SignatureAccepted` event from a contract creation (EVM and Tron).
- Only accept GRANDPA equivocation reports against the current validators.
- Limit SC Utils calls to 100 bytes.
- Refund the fee of an external transaction at most once.
- Don't let a single authority set the `MonotonicChange` block height.
- Don't let a validator accept a deregistered operator.
- Refresh Solana ingress election totals after ready consensus changes, so a temporary balance regression does not leave a stale vote baseline that suppresses fresh ingress votes.

## [2.2.18] - 2026-10-08

### Fixes

- Correct compound per-leg oracle deltas for Live Price Protection

## [2.2.17] - 2026-10-02

### Fixes

- Fix a deadlock in the Assethub RPC client that could stall Assethub chain tracking, deposit witnessing and broadcasting until the engine was restarted.
- Assethub chain tracking: never treat an unfinalized block as finalized when filling gaps in the finalized head subscription, witness a deterministic subset of finalized blocks so validators vote on the same heights, skip heights too far behind to matter, and wait longer for finality before restarting the subscription.
- Use the actual 2s Assethub block time for the genesis broadcast timeout and deposit channel lifetimes.

## [2.2.16] - 2026-10-01

- bound EncodedAddress::Btc length

## [2.2.15] - 2026-09-24

### Fixes

- Preserve the correct signing key when recording Bitcoin vault outputs as available UTXOs.
- Reject non-standard bitcoin scripts.
- Use finalized block subscription for assethub chain tracking

## [2.2.14] - 2026-09-16

## [2.2.13] - 2026-09-11

### Fixes

- Circuit breaker for fee price estimates: a price estimate derived by probing the pools is discarded in favour of the hard-coded reference price if it deviates from it by more than 4x. Prevents fees being charged from implausible prices when a pool is thin or manipulated ([#6821](https://github.com/chainflip-io/chainflip-backend/issues/6821)).
- Refreshed the hard-coded reference prices used for fee estimation. These are the fallback when a pool cannot be probed, and the reference the circuit breaker above compares against.
- Only accept Tron vault swaps from direct transfers to the Vault.
- Close trxUSDT trading strategies, cancel all trxUSDT pool orders and take LP trxUSDT balances
  into a snapshot.
- Repay trxUSDT loans and return trxUSDT lending supply before the snapshot is taken.

## [2.2.12] - 2026-09-04

### Fixes

- Update Assethub metadata file

## [2.2.11] - 2026-09-03

### Fixes

- Limit Keygen complaints to 1/3 of shares
- bound PublickeyShares0 to MAX_AUTHORITIES

## [2.2.10] - 2026-08-24

### Fixes

- don't finalise fetch on CCM broadcast.

## [2.2.9] - 2026-08-19

### Fixes

- Further ceremony hardening.

## [2.2.8] - 2026-08-11

### Fixes

- Broadcast verification requires 2/3 majority.
- Key handover non receiver hardening.
- Only allow (un-)delegation if rotation status is idle.
- Registering account as operator or validator is only possible if not delegating.
- Performance improvements ([#6756](https://github.com/chainflip-io/chainflip-backend/issues/6756))

## [2.2.7] - 2026-07-03

### Fixes

- Submission finality block ([#6692](https://github.com/chainflip-io/chainflip-backend/issues/6692))
- Emit log message when order fills fails to decode ([#6669](https://github.com/chainflip-io/chainflip-backend/issues/6669))
- Bump anyhow version ([#6697](https://github.com/chainflip-io/chainflip-backend/issues/6697))

## [2.2.6] - 2026-06-25

## [2.2.5] - 2026-06-24

### Fixes

- Updated Tron refund multiple
- Apply message size limits in p2p protocol ([#6673](https://github.com/chainflip-io/chainflip-backend/issues/6673))
- Track screening report cleanup weights ([#6648](https://github.com/chainflip-io/chainflip-backend/issues/6648))
- Better error output for swap simulation ([#6672](https://github.com/chainflip-io/chainflip-backend/issues/6672))
- Update assethub metadata to 2.3 ([#6666](https://github.com/chainflip-io/chainflip-backend/issues/6666))

## [2.2.4] - 2026-06-17

### Fixes

- Set ONLY_PREALLOCATE_FROM_POOL to true for Tron deposit channels.
- Set Tron refund multiplier to 15.

## [2.2.3] - 2026-06-02

### Features

- Utilisation cap applies to borrowed asset only ([#6630](https://github.com/chainflip-io/chainflip-backend/issues/6630))
- Reject loan origination when pool can't cover network fee ([#6613](https://github.com/chainflip-io/chainflip-backend/issues/6613))
- Add screening broker ids in tron migration

### Fixes

- Move `RealisticCallParams` type to its own file and update compilation guard. ([#6602](https://github.com/chainflip-io/chainflip-backend/issues/6602))
- Treat AncientBirthBlock as recoverable in submission_watcher ([#6622](https://github.com/chainflip-io/chainflip-backend/issues/6622))
- Invalidate nonce when a submission is removed from the pool ([#6636](https://github.com/chainflip-io/chainflip-backend/issues/6636))
- Tron Vault expiry handing.

## [2.2.2] - 2026-05-20

### Features

- Add broker_id to LoanCreated event.
- cf_account_info includes collateral in supply-only accounts.

## [2.2.1] - 2026-05-20

### Fixes

- RPC backwards compatibility for cf_boost_pool_details and cf_boost_pool_pending_fees

## [2.2.0] - 2026-05-18

### Features

- Tron deposit monitoring ([#6584](https://github.com/chainflip-io/chainflip-backend/issues/6584))
- Changed LPP behaviour with stale prices ([#6586](https://github.com/chainflip-io/chainflip-backend/issues/6586))
- Collect just enough collateral for liquidation ([#6566](https://github.com/chainflip-io/chainflip-backend/issues/6566))
- New `cf_all_account_infos` rpc call to get account info for all accounts ([#6565](https://github.com/chainflip-io/chainflip-backend/issues/6565))
- Lending hardening ([#6568](https://github.com/chainflip-io/chainflip-backend/issues/6568))
- Tron ([#6508](https://github.com/chainflip-io/chainflip-backend/issues/6508))
- Remove collateral auto-topup ([#6560](https://github.com/chainflip-io/chainflip-backend/issues/6560))
- Lending broker fees ([#6549](https://github.com/chainflip-io/chainflip-backend/issues/6549))
- Grandpa vote delegation support ([#6496](https://github.com/chainflip-io/chainflip-backend/issues/6496))
- Scheduled swaps rpc uses oracle price for estimation ([#6554](https://github.com/chainflip-io/chainflip-backend/issues/6554))
- Add extra fields to SystemLiquidationExcessAmount ([#6557](https://github.com/chainflip-io/chainflip-backend/issues/6557))
- Utilisation cap ([#6546](https://github.com/chainflip-io/chainflip-backend/issues/6546))
- No passive collateral ([#6536](https://github.com/chainflip-io/chainflip-backend/issues/6536))
- Exclude nodes failing keygen from delegation snapshots ([#6166](https://github.com/chainflip-io/chainflip-backend/issues/6166))
- Lending pools can be used in boosting ([#6498](https://github.com/chainflip-io/chainflip-backend/issues/6498))
- Remove ingress-egress-tracker and old witnessing code ([#6460](https://github.com/chainflip-io/chainflip-backend/issues/6460))
- Add asset based basic rpc tests ([#6524](https://github.com/chainflip-io/chainflip-backend/issues/6524))
- Add signed payload to CallResigned event ([#6520](https://github.com/chainflip-io/chainflip-backend/issues/6520))
- Election dashboard ([#6512](https://github.com/chainflip-io/chainflip-backend/issues/6512))
- Add basic rpc_tests to fast_bouncer ([#6521](https://github.com/chainflip-io/chainflip-backend/issues/6521))
- Oracle stable coin strategy ([#6423](https://github.com/chainflip-io/chainflip-backend/issues/6423))
- Allow broker affiliate deregistration ([#6459](https://github.com/chainflip-io/chainflip-backend/issues/6459))
- Add tron and bsc assets support to bouncer ([#6478](https://github.com/chainflip-io/chainflip-backend/issues/6478))
- Refactor deregistration checks ([#6427](https://github.com/chainflip-io/chainflip-backend/issues/6427))
- Supplied funds can be used as collateral ([#6410](https://github.com/chainflip-io/chainflip-backend/issues/6410))

### Fixes

- Correct accounting in some rare edge cases ([#6582](https://github.com/chainflip-io/chainflip-backend/issues/6582))
- Ed25519 point deserialisation checks prime-order subgroup member… ([#6573](https://github.com/chainflip-io/chainflip-backend/issues/6573))
- Use full swap logic for get scheduled swaps rpc ([#6531](https://github.com/chainflip-io/chainflip-backend/issues/6531))
- Emit operator removed event when validator deregisters ([#6519](https://github.com/chainflip-io/chainflip-backend/issues/6519))
- Set solana ingress delay to 10 blocks in bouncer ([#6439](https://github.com/chainflip-io/chainflip-backend/issues/6439))
- Demote log to info ([#6480](https://github.com/chainflip-io/chainflip-backend/issues/6480))
- Use correct asset for contract deployment ([#6463](https://github.com/chainflip-io/chainflip-backend/issues/6463))
- Prevent duplicate Authorization header in benchmark PR creation ([#6442](https://github.com/chainflip-io/chainflip-backend/issues/6442))

## [2.1.20] - 2026-05-18

- Prevent re-use of expired BTC channels.
- Re-impose per-ceremony DKG coefficient-commitment length check
- Prevent in-block transaction replay of non-native tx

## [2.1.19] - 2026-05-13

### Fixes

- Apply depth limit when decoding untrusted Assethub calls.
- Assethub CCM restricted to XCM calls only.

## [2.1.18] - 2026-05-11

### Fixes

- Bump Polkadot dependency to latest tag.

## [2.1.17] - 2026-05-08

### Fixes

- Ignore address mismatch during Solana fetches.
- Clamp range order prices at boundaries.

## [2.1.16] - 2026-05-06

### Features

- Drop vote tasks for closed elections ([#6525](https://github.com/chainflip-io/chainflip-backend/issues/6525))
- Restart hub voter process
- Deduplicate scheduled set/close orders for the same order ([#6548](https://github.com/chainflip-io/chainflip-backend/issues/6548))
- Impl is_vote_needed for state machine ES ([#6511](https://github.com/chainflip-io/chainflip-backend/issues/6511))
- Simplify nonce tracking & timeout after ImmediatelyDropped ([#6500](https://github.com/chainflip-io/chainflip-backend/issues/6500))
- Follow up on transaction submission ([#6474](https://github.com/chainflip-io/chainflip-backend/issues/6474))
- Add spawn_with_restart + use it for election witnessing tasks ([#6453](https://github.com/chainflip-io/chainflip-backend/issues/6453))

### Fixes

- Properly track submissions in case of POOL_ALREADY_IMPORTED error ([#6488](https://github.com/chainflip-io/chainflip-backend/issues/6488))
- Extrinsic submitter sometimes not finding events ([#6494](https://github.com/chainflip-io/chainflip-backend/issues/6494))
- cf_btc_utxos RPC checks all the available callbacks ([#6506](https://github.com/chainflip-io/chainflip-backend/issues/6506))
- Handle all TransactionStatus ([#6503](https://github.com/chainflip-io/chainflip-backend/issues/6503))
- GRANDPA RPC initialization ([#6495](https://github.com/chainflip-io/chainflip-backend/issues/6495))
- Scheduled swaps takes safe mode into account ([#6484](https://github.com/chainflip-io/chainflip-backend/issues/6484))
- Unify evm tx sending and add semaphore ([#6458](https://github.com/chainflip-io/chainflip-backend/issues/6458))
- Don't report order fills if prev pool could not be decoded ([#6485](https://github.com/chainflip-io/chainflip-backend/issues/6485))
- Ignore bad vault swap data instead of propagating the error ([#6479](https://github.com/chainflip-io/chainflip-backend/issues/6479))

## [2.1.15] - 2026-05-05

### Fixes

- Prevent Bitcoin signature verification spoof.

## [2.1.14] - 2026-04-30

### Fixes

## [2.1.13] - 2026-04-23

### Fixes

- Update Assethub metadata.
- Unify Assethub channel ID source across swap and ccm channels.
- Consistent account derivation within assethub ccm calls.
- Correctly Enforce max Validators per operator.

## [2.1.12] - 2026-04-20

### Fixes

- Handle edge case when bitcoin OP_RETURN contains invalid script.
- Graceful recovery when Solana SPL address is owned by System program.

## [2.1.11] - 2026-04-13

- Apply unsigned validation checks during pre-dispatch.

## [2.1.10] - 2026-03-23

### Fixes

- Upgrade Assethub metadata to 2.1.1

## [2.1.9] - 2026-03-18

### Fixes

- Don't panic in cf_scheduled_swaps rpc
- Map network fee calculation error to the correct reason it failed
- Don't use BTC oracle price for WBTC.

## [2.1.8] - 2026-03-13

### Fixes

- Improved logging on startup.

## [2.1.7] - 2026-03-13

### Fixes

- Optimistically increment nonce for engine submissions.
- Add timeout for ImmediatelyDropped error.
- Handle ImmediatelyDropped error.

## [2.1.6] - 2026-03-12

### Fixes

- Make safe mode RPC backwards compatible.
- Always sweep on free_balance query.

## [2.1.5] - 2026-03-10

### Fixes

- Log and ignore invalid EVM vault swaps.

## [2.1.4] - 2026-03-03

### Fixes

- RPC backwards compatibility for cf_liquidity_provider_info and cf_free_balances.

## [2.1.3] - 2026-03-03

### Fixes

- Better RPC backwards compatibility for account_info and related RPCs.

## [2.1.2] - 2026-03-03

### Fixes

- switch to deposit channel origin for `account_creation_deposit_channels` ([#6452](https://github.com/chainflip-io/chainflip-backend/issues/6452))

## [2.1.1] - 2026-03-02

### Fixes

- Fix an issue with light RPC mode.

## [2.1.0] - 2026-02-23

### Features

- Default oracle price protection ([#6400](https://github.com/chainflip-io/chainflip-backend/issues/6400))
- Upgrade polkadot-sdk ([#6342](https://github.com/chainflip-io/chainflip-backend/issues/6342))
- Add deregistration check for lending pools ([#6426](https://github.com/chainflip-io/chainflip-backend/issues/6426))
- Remove callbacks ([#6414](https://github.com/chainflip-io/chainflip-backend/issues/6414))
- Add RPC to replace Ingress-Egress tracker ([#6354](https://github.com/chainflip-io/chainflip-backend/issues/6354))
- Migrate vault_swap_tests to chainflip io ([#6419](https://github.com/chainflip-io/chainflip-backend/issues/6419))
- Invalidate liveness elections on epoch change ([#6406](https://github.com/chainflip-io/chainflip-backend/issues/6406))
- Add `block_height` to `Deployed` status ([#6391](https://github.com/chainflip-io/chainflip-backend/issues/6391))
- Add Wbtc, ArbUsdt and SolUsdt assets ([#6299](https://github.com/chainflip-io/chainflip-backend/issues/6299))
- Add lp ema stats ([#6245](https://github.com/chainflip-io/chainflip-backend/issues/6245))
- Localnet defaults to most recent build ([#6389](https://github.com/chainflip-io/chainflip-backend/issues/6389))
- Use processedUpTo for eth/arb ([#6380](https://github.com/chainflip-io/chainflip-backend/issues/6380))
- LPP per leg with no fees ([#6376](https://github.com/chainflip-io/chainflip-backend/issues/6376))
- Ethereum elections ([#6257](https://github.com/chainflip-io/chainflip-backend/issues/6257))
- Lending and boost minimum update amounts ([#6355](https://github.com/chainflip-io/chainflip-backend/issues/6355))
- Parallelism-aware logging in ChainflipIO ([#6364](https://github.com/chainflip-io/chainflip-backend/issues/6364))
- Bound redeem address for broker ([#6353](https://github.com/chainflip-io/chainflip-backend/issues/6353))
- Always sweep when debiting LPs ([#6347](https://github.com/chainflip-io/chainflip-backend/issues/6347))
- Add swap-request-id to liquidation events ([#6348](https://github.com/chainflip-io/chainflip-backend/issues/6348))
- Run turbo chainflip node in separate CI bouncer run ([#6344](https://github.com/chainflip-io/chainflip-backend/issues/6344))
- Limit order fees cleanup ([#6334](https://github.com/chainflip-io/chainflip-backend/issues/6334))
- Use ChainflipIO for swapping tests (`observeSwapRequested`) ([#6340](https://github.com/chainflip-io/chainflip-backend/issues/6340))
- Use ChainflipIO for swapping tests (`requestNewSwap`) ([#6339](https://github.com/chainflip-io/chainflip-backend/issues/6339))
- New "find event" functionality in bouncer using indexer + `ChainflipIO` ([#6296](https://github.com/chainflip-io/chainflip-backend/issues/6296))
- Build bitcoin image with various speeds for localnet ([#6333](https://github.com/chainflip-io/chainflip-backend/issues/6333))
- Cherry-pick latest from release branch ([#6329](https://github.com/chainflip-io/chainflip-backend/issues/6329))
- Fee/gas estimation uses oracle with hard coded price fallback ([#6300](https://github.com/chainflip-io/chainflip-backend/issues/6300))
- Enforce min delegation amount ([#6319](https://github.com/chainflip-io/chainflip-backend/issues/6319))
- Cf_lending_pools to expose owed_to_network ([#6316](https://github.com/chainflip-io/chainflip-backend/issues/6316))
- Add loan_id to a variant of CollateralAdded ([#6317](https://github.com/chainflip-io/chainflip-backend/issues/6317))
- Explicit governance threshold ([#6290](https://github.com/chainflip-io/chainflip-backend/issues/6290))
- Add `turbo` feature flag to chainflip state-chain ([#6309](https://github.com/chainflip-io/chainflip-backend/issues/6309))
- Add price status to rpc ([#6318](https://github.com/chainflip-io/chainflip-backend/issues/6318))
- Cherry pick release branch changes from 2.0.0 to 2.0.2 to main ([#6306](https://github.com/chainflip-io/chainflip-backend/issues/6306))
- Reorganise runtime configs and better runtime api version handling ([#6289](https://github.com/chainflip-io/chainflip-backend/issues/6289))

### Fixes

- Add transactional attribute to purge_account_balance ([#6420](https://github.com/chainflip-io/chainflip-backend/issues/6420))
- Simulated swap price estimation ([#6421](https://github.com/chainflip-io/chainflip-backend/issues/6421))
- Disable fee withdrawal test in `vault_swap_tests.ts`. ([#6422](https://github.com/chainflip-io/chainflip-backend/issues/6422))
- Interest rate includes network fee in cf_lending_pools rpc ([#6415](https://github.com/chainflip-io/chainflip-backend/issues/6415))
- Apply safe mode migration ([#6394](https://github.com/chainflip-io/chainflip-backend/issues/6394))
- Validator-deregistration ([#6386](https://github.com/chainflip-io/chainflip-backend/issues/6386))
- Move fees vec to swap request ([#6384](https://github.com/chainflip-io/chainflip-backend/issues/6384))
- EIP712 ([#6375](https://github.com/chainflip-io/chainflip-backend/issues/6375))
- Amm-math test flag with mocks ([#6374](https://github.com/chainflip-io/chainflip-backend/issues/6374))
- Correctly read number of pools in a pre migration check ([#6377](https://github.com/chainflip-io/chainflip-backend/issues/6377))
- Correctly reschedule fee swaps ([#6363](https://github.com/chainflip-io/chainflip-backend/issues/6363))
- ExecWithLog checks error code ([#6328](https://github.com/chainflip-io/chainflip-backend/issues/6328))
- Handle reorg into empty headers correctly ([#6325](https://github.com/chainflip-io/chainflip-backend/issues/6325)) ([#6326](https://github.com/chainflip-io/chainflip-backend/issues/6326))
- Validator apy rpc takes delegation into account ([#6321](https://github.com/chainflip-io/chainflip-backend/issues/6321))
- Special case for range order fees ([#6307](https://github.com/chainflip-io/chainflip-backend/issues/6307))
- Configurable max retry duration for engine's retrier client ([#6292](https://github.com/chainflip-io/chainflip-backend/issues/6292))
- Nonces only in static accounts SIMD-0242 ([#6287](https://github.com/chainflip-io/chainflip-backend/issues/6287))

## [2.0.12] - 2026-02-13

### Fixes

- Stricter limits on scheduled order updates.

## [2.0.11] - 2026-02-10

### Fixes

- Do dust check on CCM egress.

## [2.0.10] - 2026-02-09

### Fixes

- Fix overflow bug in AMM.

## [2.0.9] - 2026-02-04

### Fixes

- Fix Assethub signature extraction during egress witnessing.

## [2.0.8] - 2026-02-03

### Fixes

- Update Assethub Metadata

## [2.0.7] - 2026-01-29

### Fixes

- EIP712 Ledger compatibility fix ([#6375](https://github.com/chainflip-io/chainflip-backend/issues/6375))
- Correctly reschedule fee swaps ([#6363](https://github.com/chainflip-io/chainflip-backend/issues/6363))

## [2.0.6] - 2026-01-05

### Fixes

- Make lending-pools rpc backwards compatible.

## [2.0.5] - 2025-12-22

### Fixes

- Fix underflow panic in order fills subscription.

## [2.0.4] - 2025-12-20

### Fixes

- Eject unspendable bitcoin utxos.

## [2.0.3] - 2025-12-15

### Fixes

- Delete old stale solana elections on sisyphos/perseverance (Egress witnessing and Nonce witnessing)
- Correct handling of bitcoin reorg into empty headers.

## [2.0.2] - 2025-12-09

### Fixes

- Revert Polkadot-SDK blocks pruning.

## [2.0.1] - 2025-12-07

### Fixes

- Make cf_liquidity_provider_info RPC backwards-compatible.

## [2.0.0] - 2025-12-01

### Features

- Solana nonces only in static accounts simd-0242 (#6291)
- Historical signing ([#6276](https://github.com/chainflip-io/chainflip-backend/issues/6276))
- Faster EIP encoding implementation ([#6277](https://github.com/chainflip-io/chainflip-backend/issues/6277))
- Oracle prices not required for interest payments ([#6280](https://github.com/chainflip-io/chainflip-backend/issues/6280))
- Increase max length for operational extrinsics. ([#6274](https://github.com/chainflip-io/chainflip-backend/issues/6274))
- Add statechain indexer as optional feature to bouncer. ([#6270](https://github.com/chainflip-io/chainflip-backend/issues/6270))
- Eip encoding matches test ([#6218](https://github.com/chainflip-io/chainflip-backend/issues/6218))
- Liquidations safe mode ([#6269](https://github.com/chainflip-io/chainflip-backend/issues/6269))
- Allow stale price for some low risk lending actions ([#6263](https://github.com/chainflip-io/chainflip-backend/issues/6263))
- Eip712-stringify-numbers-json ([#6233](https://github.com/chainflip-io/chainflip-backend/issues/6233))
- Optional collateral topup asset ([#6261](https://github.com/chainflip-io/chainflip-backend/issues/6261))
- Always ingress wrongly encoded BTC vault deposits ([#6248](https://github.com/chainflip-io/chainflip-backend/issues/6248))
- Add `request_account_creation_deposit_address` to broker API ([#6254](https://github.com/chainflip-io/chainflip-backend/issues/6254))
- Oracle price cache ([#6243](https://github.com/chainflip-io/chainflip-backend/issues/6243))
- Deposit channel based account creation ([#6170](https://github.com/chainflip-io/chainflip-backend/issues/6170))
- Whitelist for lending ([#6239](https://github.com/chainflip-io/chainflip-backend/issues/6239))
- Hard liquidation swaps use different chunk size ([#6236](https://github.com/chainflip-io/chainflip-backend/issues/6236))
- Interest interval tied to loan creation ([#6237](https://github.com/chainflip-io/chainflip-backend/issues/6237))
- Encode data in the runtime and unify build functions ([#6227](https://github.com/chainflip-io/chainflip-backend/issues/6227))
- Lending benchmarks for upkeep and new extrinsics ([#6229](https://github.com/chainflip-io/chainflip-backend/issues/6229))
- Cf_lending_pool_supply_balances ([#6234](https://github.com/chainflip-io/chainflip-backend/issues/6234))
- Make dot witnessing no-op ([#6232](https://github.com/chainflip-io/chainflip-backend/issues/6232))
- Remove polkadot witnessing ([#6225](https://github.com/chainflip-io/chainflip-backend/issues/6225))
- Voluntary liquidation ([#6221](https://github.com/chainflip-io/chainflip-backend/issues/6221))
- Cherry picks from 1.12.2 release ([#6223](https://github.com/chainflip-io/chainflip-backend/issues/6223))
- Upgrade chainflip polkadot-sdk to pull in light-rpc mode improvements ([#6178](https://github.com/chainflip-io/chainflip-backend/issues/6178))
- Charge fees for non-native calls ([#6200](https://github.com/chainflip-io/chainflip-backend/issues/6200))
- Ensure loan asset has refund address ([#6185](https://github.com/chainflip-io/chainflip-backend/issues/6185))
- Explicit option to repay loan in full ([#6202](https://github.com/chainflip-io/chainflip-backend/issues/6202))
- Benchmarks for lending ([#6177](https://github.com/chainflip-io/chainflip-backend/issues/6177))
- Ensure last interest charge never fails ([#6201](https://github.com/chainflip-io/chainflip-backend/issues/6201))
- [cherry-pick] BLS for Solana ([#6162](https://github.com/chainflip-io/chainflip-backend/issues/6162)) ([#6203](https://github.com/chainflip-io/chainflip-backend/issues/6203))
- Take all lending fees in loan asset ([#6186](https://github.com/chainflip-io/chainflip-backend/issues/6186))
- Ethereum EIP712 Encoding ([#6146](https://github.com/chainflip-io/chainflip-backend/issues/6146))
- Charge any pending interest before settling a loan ([#6171](https://github.com/chainflip-io/chainflip-backend/issues/6171))
- Lending minimum loan ([#6155](https://github.com/chainflip-io/chainflip-backend/issues/6155))
- Improve rpc encoding non native calls ([#6172](https://github.com/chainflip-io/chainflip-backend/issues/6172))
- Update primary collateral extrinsic ([#6169](https://github.com/chainflip-io/chainflip-backend/issues/6169))
- Core Lending ([#6061](https://github.com/chainflip-io/chainflip-backend/issues/6061))
- Support for signed runtime calls and batching ([#6141](https://github.com/chainflip-io/chainflip-backend/issues/6141))

### Fixes

- Asset converter 2 leg swap for flip funding ([#6281](https://github.com/chainflip-io/chainflip-backend/issues/6281))
- More accurate error variant ([#6271](https://github.com/chainflip-io/chainflip-backend/issues/6271))
- Ensure different broker URI to avoid race conditions ([#6266](https://github.com/chainflip-io/chainflip-backend/issues/6266))
- Optional auto-topup ([#6258](https://github.com/chainflip-io/chainflip-backend/issues/6258))
- Throw an error if rpc response not json ([#6249](https://github.com/chainflip-io/chainflip-backend/issues/6249))
- Correctly handle a rare edge case with multiple liquidation swaps ([#6256](https://github.com/chainflip-io/chainflip-backend/issues/6256))
- Do check price staleness ([#6242](https://github.com/chainflip-io/chainflip-backend/issues/6242))
- Return error for non native calls ([#6235](https://github.com/chainflip-io/chainflip-backend/issues/6235))
- Lp_total_balances includes ass and lending ([#6230](https://github.com/chainflip-io/chainflip-backend/issues/6230))
- Allow balance to drop below escrow amount ([#6226](https://github.com/chainflip-io/chainflip-backend/issues/6226))
- Solana ingress egress fee rpc ([#6228](https://github.com/chainflip-io/chainflip-backend/issues/6228))
- Use string to represent unsigned ints ([#6214](https://github.com/chainflip-io/chainflip-backend/issues/6214))
- Color escape codes ([#6210](https://github.com/chainflip-io/chainflip-backend/issues/6210))
- Updates reviewer for cherry-pick 🍒 ([#6208](https://github.com/chainflip-io/chainflip-backend/issues/6208))
- Correctly write off unrecoverable debt ([#6198](https://github.com/chainflip-io/chainflip-backend/issues/6198))
- Do emit SwapRequestCompleted when swap request is aborted ([#6195](https://github.com/chainflip-io/chainflip-backend/issues/6195))
- Pass chainspec name when restarting nodes in `upgrade-network.ts` ([#6182](https://github.com/chainflip-io/chainflip-backend/issues/6182))

### Refactor

- Simpler rejection refund flow ([#6204](https://github.com/chainflip-io/chainflip-backend/issues/6204))
- Lending misc improvements ([#6197](https://github.com/chainflip-io/chainflip-backend/issues/6197))

### Testing

- More lending unit tests ([#6279](https://github.com/chainflip-io/chainflip-backend/issues/6279))
- Lending bouncer test ([#6164](https://github.com/chainflip-io/chainflip-backend/issues/6164))
- Repayment during liquidation ([#6275](https://github.com/chainflip-io/chainflip-backend/issues/6275))
- Soft to hard liquidation escalation ([#6267](https://github.com/chainflip-io/chainflip-backend/issues/6267))
- Muli-loan multi-collateral liquidation ([#6264](https://github.com/chainflip-io/chainflip-backend/issues/6264))
- Liquidation with multiple collateral assets ([#6259](https://github.com/chainflip-io/chainflip-backend/issues/6259))
- Lending integration test ([#6250](https://github.com/chainflip-io/chainflip-backend/issues/6250))
- Extra tests for lending ([#6196](https://github.com/chainflip-io/chainflip-backend/issues/6196))

## [1.12.1] - 2025-10-30

### Features

- Expose ingress delay via environment rpc.
- Expose boost delay via environment rpc.

### Fixes

- Remove all operator associations when operator removes validator.
- Fix color escape codes.

## [1.12.0] - 2025-10-22

### Features

- BLS for Solana ([#6162](https://github.com/chainflip-io/chainflip-backend/issues/6162))
- Use oracle price to estimate gas ([#6131](https://github.com/chainflip-io/chainflip-backend/issues/6131))

### Fixes

- Use correct nonce for one of the sol localnet nonce accounts. ([#6134](https://github.com/chainflip-io/chainflip-backend/issues/6134))

### Refactor

- Better channel action handling in ingress-egress pallet ([#6144](https://github.com/chainflip-io/chainflip-backend/issues/6144))

### Testing

- Ensure that swapping out of and into the same asset works ([#6156](https://github.com/chainflip-io/chainflip-backend/issues/6156))

## [1.11.12] - 2025-10-07

- Downgrade CCM construction error to warning and print error.

## [1.11.11] - 2025-10-07

- Always create oracle price elections for both Eth and Arb. ([#6153](https://github.com/chainflip-io/chainflip-backend/issues/6153))

## [1.11.10] - 2025-10-02

- Prevent duplication of polkadot rpc client.

## [1.11.9] - 2025-10-02

### Fixes

- Use http client where appropriate for polkadot rpcs.

## [1.11.8] - 2025-10-01

### Fixes

- Use correct input asset when calculating network fee in swap_rate_v3.

## [1.11.7] - 2025-10-01

### CI

- `cmake` installation on M2 runners ([#6151](https://github.com/chainflip-io/chainflip-backend/issues/6151))

## [1.11.6] - 2025-10-01

### Fixes

- Correctly update exceptions list with existing delegators
- Ensure bond for managed validators is distributed correctly

## [1.11.5] - 2025-09-24

## Fixes

- Make voting for optimistic elections work independently of best_block_height ([#5995](https://github.com/chainflip-io/chainflip-backend/issues/5995)).

## [1.11.4] - 2025-09-23

### Features

- Use oracle_price if available for fee estimation.
- Add `cf_simulate_auction` rpc ([#6124](https://github.com/chainflip-io/chainflip-backend/issues/6124))

### Fixes

- Filter out zero-value rewards and slashes
- Better sampling of txs for btc fees if mempool is almost empty ([#6132](https://github.com/chainflip-io/chainflip-backend/issues/6132))

## [1.11.3] - 2025-09-18

### Features

- Replace solana by arbitrum (oracle price chain) ([#6126](https://github.com/chainflip-io/chainflip-backend/issues/6126))

### Fixes

- Default account role to unregistered in account_info rpc

## [1.11.2] - 2025-09-15

- Use fresh WS connection for each dot/hub request.

## [1.11.1] - 2025-09-15

- Allow Engine witnessing streams to end when there are no more vaults. ([#6117](https://github.com/chainflip-io/chainflip-backend/issues/6117))

## [1.11.0] - 2025-09-11

### Features

- Deprecate polkadot ([#6020](https://github.com/chainflip-io/chainflip-backend/issues/6020))
- Allow `lp_subscribe_order_fills` to return best blocks ([#6101](https://github.com/chainflip-io/chainflip-backend/issues/6101))
- Update account_info rpc with delegation and redemption estimate ([#6099](https://github.com/chainflip-io/chainflip-backend/issues/6099))
- Use correct origin to dispatch broadcastSuccessCallback for bitcoin ([#6106](https://github.com/chainflip-io/chainflip-backend/issues/6106))
- Update auction state rpc ([#6104](https://github.com/chainflip-io/chainflip-backend/issues/6104))
- Limit number of validators per operator to 20 ([#6094](https://github.com/chainflip-io/chainflip-backend/issues/6094))
- Replace delegation capacity factor with bond and limit operator settings updates ([#6093](https://github.com/chainflip-io/chainflip-backend/issues/6093))
- Absolute min val stake and min auction bid ([#6095](https://github.com/chainflip-io/chainflip-backend/issues/6095))
- Precise bitcoin mempool fee estimations ([#6089](https://github.com/chainflip-io/chainflip-backend/issues/6089))
- Iteratively run auction to optimize operator bids ([#6079](https://github.com/chainflip-io/chainflip-backend/issues/6079))
- Run CI on all PRs not just PRs into main or release ([#6092](https://github.com/chainflip-io/chainflip-backend/issues/6092))
- Emit event on FLIP mints ([#6088](https://github.com/chainflip-io/chainflip-backend/issues/6088))
- Add new vote storage ([#6030](https://github.com/chainflip-io/chainflip-backend/issues/6030))
- Delegation capacity factor ([#6073](https://github.com/chainflip-io/chainflip-backend/issues/6073))
- Spam protection for block/allow delegator ([#6029](https://github.com/chainflip-io/chainflip-backend/issues/6029))
- Oracle swap refund params validation ([#6080](https://github.com/chainflip-io/chainflip-backend/issues/6080))
- Oracle delta ([#6065](https://github.com/chainflip-io/chainflip-backend/issues/6065))
- Slashes and rewards are shared with delegators ([#6001](https://github.com/chainflip-io/chainflip-backend/issues/6001))
- Print logs of failed test when error is thrown in bouncer test. ([#6071](https://github.com/chainflip-io/chainflip-backend/issues/6071))
- Improve and clean the dot client ([#6033](https://github.com/chainflip-io/chainflip-backend/issues/6033))
- Swap aborted event ([#6044](https://github.com/chainflip-io/chainflip-backend/issues/6044))
- Remove backup nodes and associated storage and traits. ([#6048](https://github.com/chainflip-io/chainflip-backend/issues/6048))
- Configurable poll intervall for unsafe median ([#6032](https://github.com/chainflip-io/chainflip-backend/issues/6032))
- Support localnet with static dev chainspec ⛓️ ([#6047](https://github.com/chainflip-io/chainflip-backend/issues/6047))
- Redemption via ethereum ([#6053](https://github.com/chainflip-io/chainflip-backend/issues/6053))
- Contracts and engine logic for Flip delegation ([#5992](https://github.com/chainflip-io/chainflip-backend/issues/5992))
- Oracle swaps ([#6039](https://github.com/chainflip-io/chainflip-backend/issues/6039))
- Delegated staking auction integration ([#6022](https://github.com/chainflip-io/chainflip-backend/issues/6022))
- Generate backspin chain spec ([#6041](https://github.com/chainflip-io/chainflip-backend/issues/6041))
- Add operator to validator info ([#6040](https://github.com/chainflip-io/chainflip-backend/issues/6040))
- Support for DCA 1 block interval ([#6025](https://github.com/chainflip-io/chainflip-backend/issues/6025))
- Added account balance of operator ([#6035](https://github.com/chainflip-io/chainflip-backend/issues/6035))
- Price oracle elections ([#5971](https://github.com/chainflip-io/chainflip-backend/issues/5971))
- Don't error if tx is Confirmed ([#6019](https://github.com/chainflip-io/chainflip-backend/issues/6019))
- Delegate and undelegate ([#6006](https://github.com/chainflip-io/chainflip-backend/issues/6006))
- CFE check for CF chain node connection ([#6014](https://github.com/chainflip-io/chainflip-backend/issues/6014))
- Allow warp sync from single peer ([#6017](https://github.com/chainflip-io/chainflip-backend/issues/6017))
- Add script to get a summary of election votes ([#6012](https://github.com/chainflip-io/chainflip-backend/issues/6012))
- Cli validator commands for operator acceptance/removal ([#6008](https://github.com/chainflip-io/chainflip-backend/issues/6008))
- Add btc elections to the election-tracker ([#6007](https://github.com/chainflip-io/chainflip-backend/issues/6007))
- Operator role + management extrinsic ([#5986](https://github.com/chainflip-io/chainflip-backend/issues/5986))
- CCM refunds ([#5816](https://github.com/chainflip-io/chainflip-backend/issues/5816))
- Add min bid to RPCs ([#5998](https://github.com/chainflip-io/chainflip-backend/issues/5998))
- ([PRO-2309](https://linear.app/chainflip/issue/PRO-2309)) - Subaccounts ([#5932](https://github.com/chainflip-io/chainflip-backend/issues/5932))

### Fixes

- Swap rate network fee calculation ([#6100](https://github.com/chainflip-io/chainflip-backend/issues/6100))
- Min and max operator commisions ([#6108](https://github.com/chainflip-io/chainflip-backend/issues/6108))
- Update epoch state rpc ([#6107](https://github.com/chainflip-io/chainflip-backend/issues/6107))
- Don't emit undelegated event when delegator is unchanged ([#6105](https://github.com/chainflip-io/chainflip-backend/issues/6105))
- Fix migrations for 1.11 ([#6103](https://github.com/chainflip-io/chainflip-backend/issues/6103))
- Cargo audit RUSTSEC-2025-0057 ([#6102](https://github.com/chainflip-io/chainflip-backend/issues/6102))
- Test swaps to assethub sequentially. ([#6098](https://github.com/chainflip-io/chainflip-backend/issues/6098))
- API changes (increase/decrease; remove set_max_bid) & delegator account cleanup ([#6077](https://github.com/chainflip-io/chainflip-backend/issues/6077))
- Use dedicated wallet for BLS tests. ([#6091](https://github.com/chainflip-io/chainflip-backend/issues/6091))
- Print logs from all childloggers with a `tag` if the test itself has none ([#6084](https://github.com/chainflip-io/chainflip-backend/issues/6084))
- RUSTSEC-2025-0055 - update tracing-subscriber ([#6085](https://github.com/chainflip-io/chainflip-backend/issues/6085))
- Make SpecialBitcoinSwaps test less flaky: ([#6083](https://github.com/chainflip-io/chainflip-backend/issues/6083))
- Use LP withdrawal to test ETH broadcasts during rotation ([#6070](https://github.com/chainflip-io/chainflip-backend/issues/6070))
- Better try-runtime logging in upgrade test ([#6078](https://github.com/chainflip-io/chainflip-backend/issues/6078))
- Delegation review ([#6050](https://github.com/chainflip-io/chainflip-backend/issues/6050))
- Allow multiple UTXOs spending to the same deposit channel ([#6063](https://github.com/chainflip-io/chainflip-backend/issues/6063))
- RUSTSEC-2025-0052 - remove async-std dependency ([#6072](https://github.com/chainflip-io/chainflip-backend/issues/6072))
- Make multiple members gov test serial ([#6069](https://github.com/chainflip-io/chainflip-backend/issues/6069))
- Bouncer flakiness in observe-event ([#5997](https://github.com/chainflip-io/chainflip-backend/issues/5997))
- Disable ArbUsdc BLS tests. ([#6066](https://github.com/chainflip-io/chainflip-backend/issues/6066))
- Disable XCM bouncer test ([#6059](https://github.com/chainflip-io/chainflip-backend/issues/6059))
- Backspin chainspec and unify localnet env var injection 🐛 ([#6058](https://github.com/chainflip-io/chainflip-backend/issues/6058))
- Respect internal_swap parameter when estimating ingress egress fees in simulate_swap ([#6018](https://github.com/chainflip-io/chainflip-backend/issues/6018))
- Only wait for balance increases, ignore `performSwap()` exceptions. ([#6054](https://github.com/chainflip-io/chainflip-backend/issues/6054))
- Use fewer proptest iterations to decrease CI times. ([#6052](https://github.com/chainflip-io/chainflip-backend/issues/6052))
- Remove race condition in bouncer observe event ([#6023](https://github.com/chainflip-io/chainflip-backend/issues/6023))
- Use `any::Asset` instead of `ChainlinkAssetpair` in internal price API ([#6034](https://github.com/chainflip-io/chainflip-backend/issues/6034))
- Ensure correct lifecycle tracking of sub-accounts ([#5994](https://github.com/chainflip-io/chainflip-backend/issues/5994))
- Liveness ES to use SC block number ([#5996](https://github.com/chainflip-io/chainflip-backend/issues/5996))
- Boost details rpc incorporates network fee deduction ([#6002](https://github.com/chainflip-io/chainflip-backend/issues/6002))
- Upload event log for both bouncer runs ([#5993](https://github.com/chainflip-io/chainflip-backend/issues/5993))
- M2 build should use old cmake ([#5987](https://github.com/chainflip-io/chainflip-backend/issues/5987))
- Correct versioning for electoral runtime api methods ([#5990](https://github.com/chainflip-io/chainflip-backend/issues/5990))
- Increase the eth fee tracking window to 5 blocks ([#5984](https://github.com/chainflip-io/chainflip-backend/issues/5984))
- Skip elections setup if pallet not found ([#5985](https://github.com/chainflip-io/chainflip-backend/issues/5985))
- Reduce some more potential race conditions in bouncer ([#5976](https://github.com/chainflip-io/chainflip-backend/issues/5976))

### Refactor

- Concise fee estimation trait ([#6086](https://github.com/chainflip-io/chainflip-backend/issues/6086))
- Non-const code red and green ([#6090](https://github.com/chainflip-io/chainflip-backend/issues/6090))
- Swap expiry enum ([#6055](https://github.com/chainflip-io/chainflip-backend/issues/6055))
- Return `Ok(None)` instead of error if sol egress witnessing cannot find a tx ([#6036](https://github.com/chainflip-io/chainflip-backend/issues/6036))

### CI

- Only run perseverance release job on x.y.z semver tag (no suffix) ([#6111](https://github.com/chainflip-io/chainflip-backend/issues/6111))
- Adds development artifact upload 🚀 ([#6110](https://github.com/chainflip-io/chainflip-backend/issues/6110))
- Removes merge commit summary job 🧹 ([#6097](https://github.com/chainflip-io/chainflip-backend/issues/6097))
- Updates nodejs action version ⬆️ ([#6096](https://github.com/chainflip-io/chainflip-backend/issues/6096))
- Improve secret passing 🥷 ([#6042](https://github.com/chainflip-io/chainflip-backend/issues/6042))
- Make benchmark binary source configurable 🎛️ ([#6000](https://github.com/chainflip-io/chainflip-backend/issues/6000))
- Append commit sha to automated benchmark branch name 🪾 ([#5999](https://github.com/chainflip-io/chainflip-backend/issues/5999))

## [1.10.1] - 2025-07-16

- Boost details rpc incorporates network fee deduction ([#6002](https://github.com/chainflip-io/chainflip-backend/issues/6002))

## [1.10.0] - 2025-07-07

- Skip elections setup if pallet not found ([#5985](https://github.com/chainflip-io/chainflip-backend/issues/5985))
- Increase the eth fee tracking window to 5 blocks ([#5984](https://github.com/chainflip-io/chainflip-backend/issues/5984))
- Create aliases for runtime api methods that were renamed in 1.10.
- Make voting for optimistic elections work independently of best_block_height.
- Add option to wait for finality when opening deposit channel ([#5833](https://github.com/chainflip-io/chainflip-backend/issues/5833))
- Decode vault swap rpc ([#5817](https://github.com/chainflip-io/chainflip-backend/issues/5817))
- Add swap-after-disconnect test for assethub ([#5838](https://github.com/chainflip-io/chainflip-backend/issues/5838))
- Protect against priority fee spikes ([#5842](https://github.com/chainflip-io/chainflip-backend/issues/5842))
- Upgrade Solana vault swaps ([#5845](https://github.com/chainflip-io/chainflip-backend/issues/5845))
- Timestamp in block update ([#5855](https://github.com/chainflip-io/chainflip-backend/issues/5855))
- Add redeemable balance to rpc call ([#5853](https://github.com/chainflip-io/chainflip-backend/issues/5853))
- Solana/CCM user-specified lookup tables ([#5635](https://github.com/chainflip-io/chainflip-backend/issues/5635))
- Update BLS test for deposit-monitor 0.2.0 [main] ([#5831](https://github.com/chainflip-io/chainflip-backend/issues/5831))
- Minor bouncer test improvements ([#5858](https://github.com/chainflip-io/chainflip-backend/issues/5858))
- Add rpc + broker api call to encode cf_parameter ([#5856](https://github.com/chainflip-io/chainflip-backend/issues/5856))
- Limit order auto expire ([#5836](https://github.com/chainflip-io/chainflip-backend/issues/5836))
- Refund fee in refund events ([#5859](https://github.com/chainflip-io/chainflip-backend/issues/5859))
- Make transaction building transactional ([#5854](https://github.com/chainflip-io/chainflip-backend/issues/5854))
- Custom network fee for any asset ([#5865](https://github.com/chainflip-io/chainflip-backend/issues/5865))
- Simple asymmetric stable strategy ([#5900](https://github.com/chainflip-io/chainflip-backend/issues/5900))
- Support for internal swaps and asset specific network fees in swap rate RPC ([#5882](https://github.com/chainflip-io/chainflip-backend/issues/5882))
- Validator reform 1 ([#5880](https://github.com/chainflip-io/chainflip-backend/issues/5880))
- Add standalone aggregator engine witnessing logic ([#5925](https://github.com/chainflip-io/chainflip-backend/issues/5925))
- Point to custom polkadot-sdk that includes light-rpc sync mode ([#5944](https://github.com/chainflip-io/chainflip-backend/issues/5944))
- Minimum auction bid ([#5914](https://github.com/chainflip-io/chainflip-backend/issues/5914))
- Bouncer deposit liquidity timeout ([#5943](https://github.com/chainflip-io/chainflip-backend/issues/5943))
- Inventory based dynamic strategy ([#5937](https://github.com/chainflip-io/chainflip-backend/issues/5937))
- Bitcoin elections ([#5964](https://github.com/chainflip-io/chainflip-backend/issues/5964))
- Bouncer retry send liquidity transaction ([#5965](https://github.com/chainflip-io/chainflip-backend/issues/5965))
- Check not terminated before polling ([#5813](https://github.com/chainflip-io/chainflip-backend/issues/5813))
- Use ci-benchmarks-release instead of ci-benchmarks ([#5819](https://github.com/chainflip-io/chainflip-backend/issues/5819))
- Auto-sweep at the beginning of the next block ([#5818](https://github.com/chainflip-io/chainflip-backend/issues/5818))
- Add hubUsdt and hubUsdc to StablecoinDefaults ([#5823](https://github.com/chainflip-io/chainflip-backend/issues/5823))
- Sweep in lp total balances and strategies rpc ([#5825](https://github.com/chainflip-io/chainflip-backend/issues/5825))
- Disable USDC as base asset when creating a strategy ([#5857](https://github.com/chainflip-io/chainflip-backend/issues/5857))
- Better strategy funding validation ([#5873](https://github.com/chainflip-io/chainflip-backend/issues/5873))
- Add new target field to BTC VerboseBlock ([#5889](https://github.com/chainflip-io/chainflip-backend/issues/5889))
- Don't filter affiliates with 0 BPS in events ([#5870](https://github.com/chainflip-io/chainflip-backend/issues/5870)) ([#5917](https://github.com/chainflip-io/chainflip-backend/issues/5917))
- Can close orders after sweeping ([#5901](https://github.com/chainflip-io/chainflip-backend/issues/5901)) ([#5918](https://github.com/chainflip-io/chainflip-backend/issues/5918))
- Cargo audit issue RUSTSEC-2024-0442 ([#5933](https://github.com/chainflip-io/chainflip-backend/issues/5933))
- Deposit channels finality bug fix ([#5896](https://github.com/chainflip-io/chainflip-backend/issues/5896))
- Make all JS includes in bouncer absolute ([#5938](https://github.com/chainflip-io/chainflip-backend/issues/5938))
- Add token approval address for EVM vault swaps ([#5647](https://github.com/chainflip-io/chainflip-backend/issues/5647)) ([#5946](https://github.com/chainflip-io/chainflip-backend/issues/5946))
- Estimate ingress fee for eth usdt and usdc if pool empty ([#5952](https://github.com/chainflip-io/chainflip-backend/issues/5952))
- Change old_version to 1.9.7 for more reliable upgrade test ([#5969](https://github.com/chainflip-io/chainflip-backend/issues/5969))
- Bouncer boost tests improved diagnostics ([#5967](https://github.com/chainflip-io/chainflip-backend/issues/5967))
- Fix polkadot.js decoding for various bitcoin election types ([#5972](https://github.com/chainflip-io/chainflip-backend/issues/5972))
- Revamp swap fees ([#5815](https://github.com/chainflip-io/chainflip-backend/issues/5815))
- Unify network fee storage ([#5826](https://github.com/chainflip-io/chainflip-backend/issues/5826))
- Solana alt auction uses a BTreeSet instead of Vec as key ([#5866](https://github.com/chainflip-io/chainflip-backend/issues/5866))
- Boost pools ([#5886](https://github.com/chainflip-io/chainflip-backend/issues/5886))

## [1.9.7] - 2025-06-25

- Update bouncer tests from main to allow CI checks to pass.

## [1.9.6] - 2025-06-05

### Fixes

- Fix order close bug preventing closing Automated Stablecoin Strategies in some cases. ([#[5901](https://github.com/chainflip-io/chainflip-backend/pull/5901)])
- Update types for new Assethub and Polkadot XCM runtime upgrade release. ([#[5911](https://github.com/chainflip-io/chainflip-backend/pull/5911)])

## [1.9.5] - 2025-05-28

### Fixes

- Fix: Correctly deserialize BTC getblock response after 0.29.0 Bitcoin update: ([#5891](https://github.com/chainflip-io/chainflip-backend/pull/5891))

## [1.9.4] - 2025-05-21

### Fixes

- fix strategy funding validation

## [1.9.3] - 2025-05-16

### Fixes

- RPC endpoint now report ingress/egress fees for HubUSDC and HubUSDT in correct curreny
- Adjusted egress fee calculation for Assethub CCM calls

## [1.9.2] - 2025-04-29

### Features

- Upgrade Solana vault swaps ([#5845](https://github.com/chainflip-io/chainflip-backend/issues/5845))
- Decode vault swap rpc ([#5817](https://github.com/chainflip-io/chainflip-backend/issues/5817))

## [1.9.1] - 2025-04-29

### Features

- Add option to wait finality when opening deposit channel ([#5835](https://github.com/chainflip-io/chainflip-backend/issues/5835))

### Fixes

- Sweep in lp total balances and strategies rpc ([#5834](https://github.com/chainflip-io/chainflip-backend/issues/5834))

## [1.9.0] - 2025-04-24

### Features

- Add base for versioned solana transaction ([#5599](https://github.com/chainflip-io/chainflip-backend/issues/5599))
- Refresh solana elections instead of recreate ([#5629](https://github.com/chainflip-io/chainflip-backend/issues/5629))
- Use vitest to run bouncer ([#5610](https://github.com/chainflip-io/chainflip-backend/issues/5610))
- On chain swaps ([#5595](https://github.com/chainflip-io/chainflip-backend/issues/5595))
- Solana backoff deposit witnessing ([#5636](https://github.com/chainflip-io/chainflip-backend/issues/5636))
- Generate traces for solana elections ([#5639](https://github.com/chainflip-io/chainflip-backend/issues/5639))
- Pino logging in bouncer ([#5643](https://github.com/chainflip-io/chainflip-backend/issues/5643))
- Upgrade subxt to 0.39.0 ([#5625](https://github.com/chainflip-io/chainflip-backend/issues/5625))
- Bouncer run test command ([#5675](https://github.com/chainflip-io/chainflip-backend/issues/5675))
- Refund fee ([#5661](https://github.com/chainflip-io/chainflip-backend/issues/5661))
- Add `cargo nextest` 🧪 ([#5696](https://github.com/chainflip-io/chainflip-backend/issues/5696))
- Arbitrum ingress-egress tracking ([#5702](https://github.com/chainflip-io/chainflip-backend/issues/5702))
- Add option hash to get open swap channels ([#5699](https://github.com/chainflip-io/chainflip-backend/issues/5699))
- Enforce minimum swap amount for on-chain swaps ([#5691](https://github.com/chainflip-io/chainflip-backend/issues/5691))
- Use environment variable to choose deposit-monitor image tag. ([#5706](https://github.com/chainflip-io/chainflip-backend/issues/5706))
- On chain swap in lp api ([#5738](https://github.com/chainflip-io/chainflip-backend/issues/5738))
- Update subxt to >0.41.0 with breaking changes fixes ([#5739](https://github.com/chainflip-io/chainflip-backend/issues/5739))
- Add RPC to return all current vault addresses ([#5711](https://github.com/chainflip-io/chainflip-backend/issues/5711)) ([#5741](https://github.com/chainflip-io/chainflip-backend/issues/5741))
- Core Functionality for Trading Strategies ([#5715](https://github.com/chainflip-io/chainflip-backend/issues/5715))
- Trading strategy benchmarks ([#5748](https://github.com/chainflip-io/chainflip-backend/issues/5748))
- Solana versioned transaction without user alt logic ([#5753](https://github.com/chainflip-io/chainflip-backend/issues/5753))
- Safe mode for trading strategies ([#5755](https://github.com/chainflip-io/chainflip-backend/issues/5755))
- Rpc to get trading strategies ([#5754](https://github.com/chainflip-io/chainflip-backend/issues/5754))
- Reuse decode_cf_parameters ([#5765](https://github.com/chainflip-io/chainflip-backend/issues/5765))
- Trading strategy limits ([#5758](https://github.com/chainflip-io/chainflip-backend/issues/5758))
- Trading strategy limits rpc ([#5766](https://github.com/chainflip-io/chainflip-backend/issues/5766))
- Single tick trading strategy ([#5767](https://github.com/chainflip-io/chainflip-backend/issues/5767))
- Dynamically scale transaction fees for LP calls ([#5708](https://github.com/chainflip-io/chainflip-backend/issues/5708))
- Rpc 2.0 move lp and broker apis to node ([#5781](https://github.com/chainflip-io/chainflip-backend/issues/5781))
- Generic typeinfo ([#5775](https://github.com/chainflip-io/chainflip-backend/issues/5775))
- Instance specific voter logs ([#5790](https://github.com/chainflip-io/chainflip-backend/issues/5790))
- Change minimum network fee to be per request ([#5778](https://github.com/chainflip-io/chainflip-backend/issues/5778))
- Ethereum broker level screening ([#5700](https://github.com/chainflip-io/chainflip-backend/issues/5700))
- Ignore redemption tax when redeem all ([#5761](https://github.com/chainflip-io/chainflip-backend/issues/5761))
- Remove pool fee for limit orders ([#5770](https://github.com/chainflip-io/chainflip-backend/issues/5770))
- Asset hub chain implementation ([#5473](https://github.com/chainflip-io/chainflip-backend/issues/5473))
- Safe mode for internal swaps ([#5792](https://github.com/chainflip-io/chainflip-backend/issues/5792))
- Different network fee for internal swaps ([#5793](https://github.com/chainflip-io/chainflip-backend/issues/5793))
- Combine eth/btc mocks for ingress-egress pallet ([#5771](https://github.com/chainflip-io/chainflip-backend/issues/5771))
- Vault swap minimum broker fee ([#5796](https://github.com/chainflip-io/chainflip-backend/issues/5796))
- Provide Partial Vote most of the time ([#5809](https://github.com/chainflip-io/chainflip-backend/issues/5809))
- Ability to delay boost ([#5804](https://github.com/chainflip-io/chainflip-backend/issues/5804))

### Fixes

- Swap after disconnect polkadot bouncer issue ([#5616](https://github.com/chainflip-io/chainflip-backend/issues/5616))
- Bump versions, remove old migrations and organise remaining ones ([#5619](https://github.com/chainflip-io/chainflip-backend/issues/5619))
- Don't block fetches ([#5632](https://github.com/chainflip-io/chainflip-backend/issues/5632))
- Typo 💅 ([#5656](https://github.com/chainflip-io/chainflip-backend/issues/5656))
- Pick hotfixes from 1.8 branch ([#5645](https://github.com/chainflip-io/chainflip-backend/issues/5645))
- Cancel_orders_batch benchmarking ([#5682](https://github.com/chainflip-io/chainflip-backend/issues/5682))
- Spec version checker 🐛 ([#5684](https://github.com/chainflip-io/chainflip-backend/issues/5684))
- Address RUSTSEC-2025-0009 ([#5710](https://github.com/chainflip-io/chainflip-backend/issues/5710))
- Explicitly install rust toolchain on M2 Runners 🐛 ([#5718](https://github.com/chainflip-io/chainflip-backend/issues/5718))
- Cargo audit issue RUSTSEC-2025-0014 ([#5723](https://github.com/chainflip-io/chainflip-backend/issues/5723))
- Use .asc sig instead of .sig ([#5730](https://github.com/chainflip-io/chainflip-backend/issues/5730))
- More robust cancellation of strategy orders ([#5744](https://github.com/chainflip-io/chainflip-backend/issues/5744))
- Throw error if runtime upgrade test fails ([#5769](https://github.com/chainflip-io/chainflip-backend/issues/5769))
- Correctly estimate input amount in scheduled swaps ([#5782](https://github.com/chainflip-io/chainflip-backend/issues/5782))
- Bump openssl to fix RUSTSEC-2025-0022 ([#5788](https://github.com/chainflip-io/chainflip-backend/issues/5788))
- Order_fills_for_block fix to show error only when result is none ([#5773](https://github.com/chainflip-io/chainflip-backend/issues/5773))
- Refresh evm replay protection with correct contract address ([#5797](https://github.com/chainflip-io/chainflip-backend/issues/5797))
- Changed bouncer test name from VaultSwapFeeCollection to VaultSwaps ([#5802](https://github.com/chainflip-io/chainflip-backend/issues/5802))
- Prevent subscriptions dropping by properly unpinning blocks ([#5760](https://github.com/chainflip-io/chainflip-backend/issues/5760)) ([#5774](https://github.com/chainflip-io/chainflip-backend/issues/5774))
- Lru cache fixes in the subscription gc ([#5807](https://github.com/chainflip-io/chainflip-backend/issues/5807))
- Correctly clean up TransactionOutIdToBroadcastId storage ([#5806](https://github.com/chainflip-io/chainflip-backend/issues/5806))
- Correctly clear pending boosts if full witness arrives early ([#5811](https://github.com/chainflip-io/chainflip-backend/issues/5811))
- Auto-sweep at the beginning of the next block
- Add hubUsdt and hubUsdc to StablecoinDefaults ([#5822](https://github.com/chainflip-io/chainflip-backend/issues/5822))

### Refactor

- ExecAsync ([#5680](https://github.com/chainflip-io/chainflip-backend/issues/5680))
- Move common rpc and state chain client types to separate crates ([#5673](https://github.com/chainflip-io/chainflip-backend/issues/5673))
- Make refund_params mandatory ([#5630](https://github.com/chainflip-io/chainflip-backend/issues/5630))
- Initialise when necessary ([#5693](https://github.com/chainflip-io/chainflip-backend/issues/5693))
- Make custom rpc logic shareable ([#5743](https://github.com/chainflip-io/chainflip-backend/issues/5743))
- Include expire block in liquidity deposit details ([#5737](https://github.com/chainflip-io/chainflip-backend/issues/5737))
- Improve cancel order batch sweeping ([#5726](https://github.com/chainflip-io/chainflip-backend/issues/5726))
- Vault swap refund instead of ignoring the deposit ([#5507](https://github.com/chainflip-io/chainflip-backend/issues/5507))
- Move rpc api defining traits to new crate ([#5805](https://github.com/chainflip-io/chainflip-backend/issues/5805))

### CI

- Move to nsc container registry 🏎️ ([#5649](https://github.com/chainflip-io/chainflip-backend/issues/5649))
- Enable CI Runner Cache 💰 ([#5668](https://github.com/chainflip-io/chainflip-backend/issues/5668))
- Make localnet startup logs easier to access in CI [([PLA-1820](https://linear.app/chainflip/issue/PLA-1820))] ([#5725](https://github.com/chainflip-io/chainflip-backend/issues/5725))
- ([PLA-1835](https://linear.app/chainflip/issue/PLA-1835)): limit start-deposit-monitor.sh retries in CI ([#5763](https://github.com/chainflip-io/chainflip-backend/issues/5763))

### Testing

- Trading strategies integration test ([#5752](https://github.com/chainflip-io/chainflip-backend/issues/5752))

## [1.8.2] - 2025-02-12

- Prevent blocking of fetches due to small edge case ([#5631](https://github.com/chainflip-io/chainflip-backend/pull/5631))

## [1.8.1] - 2025-02-11

### Features

- Refresh solana ingress elections instead of recreate.

### Fixes

- Remove incorrect ccm gas warning ([#5628](https://github.com/chainflip-io/chainflip-backend/issues/5628))

## [1.8.0] - 2025-02-07

### Features

- Bond brokers for private channels ([#5416](https://github.com/chainflip-io/chainflip-backend/issues/5416))
- Extend Evm Vault swaps functionality ([#5344](https://github.com/chainflip-io/chainflip-backend/issues/5344))
- Private Broker Channel Witnessing ([#5383](https://github.com/chainflip-io/chainflip-backend/issues/5383))
- New vault swap encoding RPC & bouncer test ([#5384](https://github.com/chainflip-io/chainflip-backend/issues/5384))
- EVM Vault swaps support for Broker and affiliates ([#5408](https://github.com/chainflip-io/chainflip-backend/issues/5408))
- Boost Support for Vault Swaps ([#5437](https://github.com/chainflip-io/chainflip-backend/issues/5437))
- Add boost_fee and broker_fees to events ([#5483](https://github.com/chainflip-io/chainflip-backend/issues/5483))
- Network Fee from Boost ([#5495](https://github.com/chainflip-io/chainflip-backend/issues/5495))
- Improve ccm gas calculations and refactors ([#5462](https://github.com/chainflip-io/chainflip-backend/issues/5462))
- BTC contract swap encoding ([#5311](https://github.com/chainflip-io/chainflip-backend/issues/5311))
- Handle rotation tx construction failures ([#5307](https://github.com/chainflip-io/chainflip-backend/issues/5307))
- Expose deposit transaction hash from ingress-egress-tracker ([#5320](https://github.com/chainflip-io/chainflip-backend/issues/5320))
- Solana CCM fallback ([#5316](https://github.com/chainflip-io/chainflip-backend/issues/5316))
- Witnessing btc smart contract swaps ([#5331](https://github.com/chainflip-io/chainflip-backend/issues/5331))
- Broker can encode btc smart contract call ([#5329](https://github.com/chainflip-io/chainflip-backend/issues/5329))
- Submit a slot number alongside nonce ([#5297](https://github.com/chainflip-io/chainflip-backend/issues/5297))
- Structured error return types for rpcs ([#5346](https://github.com/chainflip-io/chainflip-backend/issues/5346))
- Tainted transaction reporting ([#5310](https://github.com/chainflip-io/chainflip-backend/issues/5310))
- Engine-runner verifies gpg signature of old dylib when downloaded ([#5339](https://github.com/chainflip-io/chainflip-backend/issues/5339))
- Add/update contract swaps parameters ([#5343](https://github.com/chainflip-io/chainflip-backend/issues/5343))
- Add sol chain tracking metric ([#5366](https://github.com/chainflip-io/chainflip-backend/issues/5366))
- Support for opening/closing private broker channels ([#5361](https://github.com/chainflip-io/chainflip-backend/issues/5361))
- Update custom_rpc, runtime_api and broker api for broker level screening ([#5341](https://github.com/chainflip-io/chainflip-backend/issues/5341))
- Add version and affiliates to UTXO encoding ([#5385](https://github.com/chainflip-io/chainflip-backend/issues/5385))
- Runtime API versioning for monitoring API ([#5393](https://github.com/chainflip-io/chainflip-backend/issues/5393))
- `cf_pool_swap_rate_v3` with broker fee and DCA support ([#5386](https://github.com/chainflip-io/chainflip-backend/issues/5386))
- Add cf-parameters versioning ([#5392](https://github.com/chainflip-io/chainflip-backend/issues/5392))
- Add ability to configure DepositChannelLifetime via governance ([#5395](https://github.com/chainflip-io/chainflip-backend/issues/5395))
- Solana Vault swaps (base PR) ([#5309](https://github.com/chainflip-io/chainflip-backend/issues/5309))
- Affiliate Broker Registration and Lookup for Vault Swaps ([#5389](https://github.com/chainflip-io/chainflip-backend/issues/5389))
- Btc vault swap bouncer test can open a private channel ([#5410](https://github.com/chainflip-io/chainflip-backend/issues/5410))
- Deposit channel recycling for Solana ([#5411](https://github.com/chainflip-io/chainflip-backend/issues/5411))
- Custom runtime api versioning + struct versioning ([#5415](https://github.com/chainflip-io/chainflip-backend/issues/5415))
- Btc vault swap with affiliates ([#5413](https://github.com/chainflip-io/chainflip-backend/issues/5413))
- Allow for providing params to ElectoralSystem test checks ([#5441](https://github.com/chainflip-io/chainflip-backend/issues/5441))
- Try-state hook for elections pallet ([#5440](https://github.com/chainflip-io/chainflip-backend/issues/5440))
- Solana Vault Swaps Elections ([#5355](https://github.com/chainflip-io/chainflip-backend/issues/5355))
- Add assethub to localnet ([#5443](https://github.com/chainflip-io/chainflip-backend/issues/5443))
- Check all restricted balances are above minimum when redeeming ([#5444](https://github.com/chainflip-io/chainflip-backend/issues/5444))
- Cleanup VaultStartBlockNumbers upon epoch expiry ([#5450](https://github.com/chainflip-io/chainflip-backend/issues/5450))
- Custom rpc finalized block subscriptions ([#5466](https://github.com/chainflip-io/chainflip-backend/issues/5466))
- Runtime metadata hash verification ([#5467](https://github.com/chainflip-io/chainflip-backend/issues/5467))
- Add private channel address to account info rpc ([#5489](https://github.com/chainflip-io/chainflip-backend/issues/5489))
- Move order fills api to custom rpc ([#5493](https://github.com/chainflip-io/chainflip-backend/issues/5493))
- Added affiliates to cf_account_info rpc ([#5491](https://github.com/chainflip-io/chainflip-backend/issues/5491))
- Vault swap broker-api / rpc call ([#5481](https://github.com/chainflip-io/chainflip-backend/issues/5481))
- Expose vault swaps from ingress-egress-tracker ([#5463](https://github.com/chainflip-io/chainflip-backend/issues/5463))
- Add expires_at field to request swap parameter encoding ([#5506](https://github.com/chainflip-io/chainflip-backend/issues/5506))
- Min network fee ([#5518](https://github.com/chainflip-io/chainflip-backend/issues/5518))
- Support backwards compatible vault_swap_requests ([#5514](https://github.com/chainflip-io/chainflip-backend/issues/5514))
- Vault swap rpc call for building EVM call ([#5509](https://github.com/chainflip-io/chainflip-backend/issues/5509))
- Add bond to broker cf_account_info ([#5532](https://github.com/chainflip-io/chainflip-backend/issues/5532))
- Check if node is bonded before deregistering ([#5529](https://github.com/chainflip-io/chainflip-backend/issues/5529))
- Add fetch SOL for Solana Vault swaps ([#5541](https://github.com/chainflip-io/chainflip-backend/issues/5541))
- Disable engine Solana fee reporting ([#5576](https://github.com/chainflip-io/chainflip-backend/issues/5576))
- Affiliate account registering and withdrawal functionality ([#5527](https://github.com/chainflip-io/chainflip-backend/issues/5527))
- Solana ccm improvements ([#5597](https://github.com/chainflip-io/chainflip-backend/issues/5597))
- `VoterApi::vote` now returns an Option. ([#5589](https://github.com/chainflip-io/chainflip-backend/issues/5589))

### Fixes

- Keyholder check should use `HistoricalActiveEpochs` ([#5325](https://github.com/chainflip-io/chainflip-backend/issues/5325))
- Don't exit if we can't remove a file that already doesn't exist ([#5328](https://github.com/chainflip-io/chainflip-backend/issues/5328))
- Pool orderbook panic ([#5510](https://github.com/chainflip-io/chainflip-backend/issues/5510))
- Scale types for pending ceremonies ([#5286](https://github.com/chainflip-io/chainflip-backend/issues/5286))
- Ignore dust underflows in order fills rpc ([#5352](https://github.com/chainflip-io/chainflip-backend/issues/5352))
- Expire all previous epochs ([#5279](https://github.com/chainflip-io/chainflip-backend/issues/5279))
- Features for test-externalities ([#5365](https://github.com/chainflip-io/chainflip-backend/issues/5365))
- Separate lp account for lp api ([#5354](https://github.com/chainflip-io/chainflip-backend/issues/5354))
- Remove is_vote_valid ([#5363](https://github.com/chainflip-io/chainflip-backend/issues/5363))
- `request_swap_deposit_address_with_affiliates` refund address is consistent with destination address type ([#5360](https://github.com/chainflip-io/chainflip-backend/issues/5360))
- Make boost detection more accurate ([#5369](https://github.com/chainflip-io/chainflip-backend/issues/5369))
- Always sweep on RPC free balance ([#5376](https://github.com/chainflip-io/chainflip-backend/issues/5376))
- Rpc subscription return types ([#5374](https://github.com/chainflip-io/chainflip-backend/issues/5374))
- Retry with search history enabled after some attempts ([#5370](https://github.com/chainflip-io/chainflip-backend/issues/5370))
- Take into account only active suspensions ([#5359](https://github.com/chainflip-io/chainflip-backend/issues/5359))
- Use correct trait object ([#5396](https://github.com/chainflip-io/chainflip-backend/issues/5396))
- Rpc error message displaying as "{error}" ([#5399](https://github.com/chainflip-io/chainflip-backend/issues/5399))
- Use ParityDbWeight instead of RocksDbWeight. ([#5404](https://github.com/chainflip-io/chainflip-backend/issues/5404))
- Upload compressed artefacts under different name 🐛 ([#5420](https://github.com/chainflip-io/chainflip-backend/issues/5420))
- Remove affiilate mappings ([#5422](https://github.com/chainflip-io/chainflip-backend/issues/5422))
- Solana get_block transaction version ([#5424](https://github.com/chainflip-io/chainflip-backend/issues/5424))
- Add `--max-runtime-instances` 🐛 ([#5431](https://github.com/chainflip-io/chainflip-backend/issues/5431))
- Polkadot 134 update fix ([#5434](https://github.com/chainflip-io/chainflip-backend/issues/5434))
- Bouncer btc client mutex for vault swaps ([#5436](https://github.com/chainflip-io/chainflip-backend/issues/5436))
- No intermediary swap amount for single-legs ([#5438](https://github.com/chainflip-io/chainflip-backend/issues/5438))
- Don't remove while iterating ([#5460](https://github.com/chainflip-io/chainflip-backend/issues/5460))
- Return correct exit code on engine error ([#5470](https://github.com/chainflip-io/chainflip-backend/issues/5470))
- Downgrade parity-scale-codec dependencies ([#5472](https://github.com/chainflip-io/chainflip-backend/issues/5472))
- Allow insecure connections with subxt ([#5479](https://github.com/chainflip-io/chainflip-backend/issues/5479))
- Cargo audit ([#5496](https://github.com/chainflip-io/chainflip-backend/issues/5496))
- Expose error detail when swap simulation fails ([#5485](https://github.com/chainflip-io/chainflip-backend/issues/5485))
- Lp_cancel_orders_batch to accepts OrderId as string/hex ([#5504](https://github.com/chainflip-io/chainflip-backend/issues/5504))
- Expire previous epochs and rename epoch duration ([#5371](https://github.com/chainflip-io/chainflip-backend/issues/5371))
- Ccm validity check for vault swaps ([#5531](https://github.com/chainflip-io/chainflip-backend/issues/5531))
- Broker get affiliates rpc ([#5536](https://github.com/chainflip-io/chainflip-backend/issues/5536))
- Ingress egress tracker refund address encoding ([#5542](https://github.com/chainflip-io/chainflip-backend/issues/5542))
- Break out of the loop if we can't refund anymore ([#5533](https://github.com/chainflip-io/chainflip-backend/issues/5533))
- Return an error for BTC vault swaps with CCM ([#5547](https://github.com/chainflip-io/chainflip-backend/issues/5547))
- Log UtxoSelectionError as warning instead of error ([#5544](https://github.com/chainflip-io/chainflip-backend/issues/5544))
- Revert solana recycling ([#5554](https://github.com/chainflip-io/chainflip-backend/issues/5554))
- Revert adding expires_at to vault swap details ([#5555](https://github.com/chainflip-io/chainflip-backend/issues/5555))
- Only apply minimum deposit check on deposit process if it hasn't been boosted ([#5553](https://github.com/chainflip-io/chainflip-backend/issues/5553))
- Add ingress-egress pallet config metadata ([#5566](https://github.com/chainflip-io/chainflip-backend/issues/5566))
- Map node communication port for polkadot localnet outside of chainflip network range ([#5568](https://github.com/chainflip-io/chainflip-backend/issues/5568))
- Retry submission on StateDiscarded error ([#5575](https://github.com/chainflip-io/chainflip-backend/issues/5575))
- Use ccm params in a partial refund ([#5582](https://github.com/chainflip-io/chainflip-backend/issues/5582))
- Disable broker-level-screening tests for boosted deposits. ([#5593](https://github.com/chainflip-io/chainflip-backend/issues/5593))
- Audit vulnerability RUSTSEC-2025-0004 ([#5601](https://github.com/chainflip-io/chainflip-backend/issues/5601))
- Ensure lp account is registered for transfers ([#5605](https://github.com/chainflip-io/chainflip-backend/issues/5605))
- Use chain-specific account type for refund params ([#5560](https://github.com/chainflip-io/chainflip-backend/issues/5560))
- No gaps in root btc source ([#5609](https://github.com/chainflip-io/chainflip-backend/issues/5609))
- Solana elections efficiency improvements ([#5585](https://github.com/chainflip-io/chainflip-backend/issues/5585))
- Make naming more consistent for request_swap_parameter_encoding ([#5615](https://github.com/chainflip-io/chainflip-backend/issues/5615))
- Add migration for delta bases ingress changes
- Corrupted state in electoral system migration
- Change_utxo not always present ([#5340](https://github.com/chainflip-io/chainflip-backend/issues/5340))

### Refactor

- Invert the sol rpc hash check conditions + remove url from error messages ([#5379](https://github.com/chainflip-io/chainflip-backend/issues/5379))
- Split out composite electoral system trait ([#5334](https://github.com/chainflip-io/chainflip-backend/issues/5334))
- Deduplicate event finding logic ([#5412](https://github.com/chainflip-io/chainflip-backend/issues/5412))
- Vault_swap should take TransactionInId ([#5409](https://github.com/chainflip-io/chainflip-backend/issues/5409))
- Move amm math into its own crate ([#5418](https://github.com/chainflip-io/chainflip-backend/issues/5418))
- Remove op codes from btc vault swap encoding ([#5465](https://github.com/chainflip-io/chainflip-backend/issues/5465))
- Move broker api subscription to custom-rpc ([#5474](https://github.com/chainflip-io/chainflip-backend/issues/5474))
- Pull out ccm decoding into function ([#5551](https://github.com/chainflip-io/chainflip-backend/issues/5551))
- Extract commonalities of ElectoralSystem and ElectoralSystemRunner into its own trait ([#5588](https://github.com/chainflip-io/chainflip-backend/issues/5588))
- Always search history for signature statuses ([#5590](https://github.com/chainflip-io/chainflip-backend/issues/5590))
- Use `EncodedAddress` for `cf_get_open_deposit_channels` ([#5540](https://github.com/chainflip-io/chainflip-backend/issues/5540))
- Rename ScheduledTxForReject to ScheduledTransactionsForRejection ([#5535](https://github.com/chainflip-io/chainflip-backend/issues/5535))

### CI

- Upgrade action version to supress deprecation warnings ⚙️ ([#5330](https://github.com/chainflip-io/chainflip-backend/issues/5330))
- Combine deploying runner machine and running benchmarks 💅 ([#5520](https://github.com/chainflip-io/chainflip-backend/issues/5520))
- Add semantic PR check 🕵🏻‍♂️ ([#5522](https://github.com/chainflip-io/chainflip-backend/issues/5522))
- Pin the version of `actionlint` 📌 ([#5523](https://github.com/chainflip-io/chainflip-backend/issues/5523))

### Testing

- Add test for new utility ([#5324](https://github.com/chainflip-io/chainflip-backend/issues/5324))
- Fix submission watcher test ([#5358](https://github.com/chainflip-io/chainflip-backend/issues/5358))
- Bouncer test for broker level screening ([#5377](https://github.com/chainflip-io/chainflip-backend/issues/5377))
- Solana's delta-based-ingress electoral System ([#5445](https://github.com/chainflip-io/chainflip-backend/issues/5445))
- Start paused retrier test ([#5464](https://github.com/chainflip-io/chainflip-backend/issues/5464))
- Update bouncer to use the Broker Api for Solana Vault Swaps ([#5525](https://github.com/chainflip-io/chainflip-backend/issues/5525))
- Bouncer vault swap fee collection test ([#5550](https://github.com/chainflip-io/chainflip-backend/issues/5550))
- Bouncer fix ccm gas limit test ([#5600](https://github.com/chainflip-io/chainflip-backend/issues/5600))
- Added check of swap requests and egress pipelines ([#5606](https://github.com/chainflip-io/chainflip-backend/issues/5606))

## [1.7.1] - 2024-11-07

### Features

- Solana chain tracking events ([#5195](https://github.com/chainflip-io/chainflip-backend/issues/5195))
- Run benchmarks on merge queue to main ([#5197](https://github.com/chainflip-io/chainflip-backend/issues/5197))
- Upload all artifacts of release builds to s3 - not just dylibs ([#5202](https://github.com/chainflip-io/chainflip-backend/issues/5202))
- Elections pallet tests ([#5186](https://github.com/chainflip-io/chainflip-backend/issues/5186))
- Dont start a new rotation if previous rotation still pending ([#5211](https://github.com/chainflip-io/chainflip-backend/issues/5211))
- Uze zip archives for artifacts on s3 ([#5225](https://github.com/chainflip-io/chainflip-backend/issues/5225))
- Added a swap_request_id to the CcmFailed event ([#5254](https://github.com/chainflip-io/chainflip-backend/issues/5254))
- Add boosted deposit lost event ([#5260](https://github.com/chainflip-io/chainflip-backend/issues/5260))
- Change broadcast timeout to be a storage value. ([#5258](https://github.com/chainflip-io/chainflip-backend/issues/5258))
- Provide ValidatorIds to ElectoralSystem::check_consensus ([#5259](https://github.com/chainflip-io/chainflip-backend/issues/5259))
- Refactor delta based ingress generics ([#5265](https://github.com/chainflip-io/chainflip-backend/issues/5265))
- Pool fills rpc subscription ([#5214](https://github.com/chainflip-io/chainflip-backend/issues/5214))
- Support use of zepter for feature checks ([#5266](https://github.com/chainflip-io/chainflip-backend/issues/5266))
- Move contract swap extrinsics into ingress-egress pallet ([#5263](https://github.com/chainflip-io/chainflip-backend/issues/5263))
- Localnet scripts to create and recreate easier ([#5284](https://github.com/chainflip-io/chainflip-backend/issues/5284))
- Add solana monitoring data ([#5277](https://github.com/chainflip-io/chainflip-backend/issues/5277))
- Remove swap and retry batch on price impact ([#5285](https://github.com/chainflip-io/chainflip-backend/issues/5285))
- Liveness electoral system ([#5278](https://github.com/chainflip-io/chainflip-backend/issues/5278))
- Minimum chunk size setting ([#5314](https://github.com/chainflip-io/chainflip-backend/issues/5314))
- Cleanup aborted broadcasts ([#5301](https://github.com/chainflip-io/chainflip-backend/issues/5301))
- Handle rotation tx construction failures ([#5307](https://github.com/chainflip-io/chainflip-backend/issues/5307))
- Expose deposit transaction hash from ingress-egress-tracker ([#5320](https://github.com/chainflip-io/chainflip-backend/issues/5320))
- Solana CCM fallback ([#5316](https://github.com/chainflip-io/chainflip-backend/issues/5316))
- Submit a slot number alongside nonce ([#5297](https://github.com/chainflip-io/chainflip-backend/issues/5297))
- Structured error return types for rpcs ([#5346](https://github.com/chainflip-io/chainflip-backend/issues/5346))
- Transaction screening ([#5310](https://github.com/chainflip-io/chainflip-backend/issues/5310))
- Engine-runner verifies gpg signature of old dylib when downloaded ([#5339](https://github.com/chainflip-io/chainflip-backend/issues/5339))
- Add sol chain tracking metric ([#5366](https://github.com/chainflip-io/chainflip-backend/issues/5366))
- Update custom_rpc, runtime_api and broker api for broker level screening ([#5341](https://github.com/chainflip-io/chainflip-backend/issues/5341))
- Runtime API versioning for monitoring API ([#5393](https://github.com/chainflip-io/chainflip-backend/issues/5393))
- `cf_pool_swap_rate_v3` with broker fee and DCA support ([#5386](https://github.com/chainflip-io/chainflip-backend/issues/5386))
- Added EVM transfer/fetch limit ([#5237](https://github.com/chainflip-io/chainflip-backend/issues/5237))

### Fixes

- Make build-m2 blocking for upload artifacts 🐛 ([#5217](https://github.com/chainflip-io/chainflip-backend/issues/5217))
- Change try_from_iter into from_iter_or_default ([#5219](https://github.com/chainflip-io/chainflip-backend/issues/5219))
- Only call monotonic median hook if state is updated. ([#5223](https://github.com/chainflip-io/chainflip-backend/issues/5223))
- CcmFailed event erased due to storage rollback ([#5242](https://github.com/chainflip-io/chainflip-backend/issues/5242))
- Decrease broadcast timeout constants for sol and arb ([#5228](https://github.com/chainflip-io/chainflip-backend/issues/5228))
- Workflow name should be berghain ([#5246](https://github.com/chainflip-io/chainflip-backend/issues/5246))
- Triple ledger size local sol node ([#5249](https://github.com/chainflip-io/chainflip-backend/issues/5249))
- Allow artefact overrides 🐛 ([#5247](https://github.com/chainflip-io/chainflip-backend/issues/5247))
- Set_range_order now returns an error if no position is created ([#4540](https://github.com/chainflip-io/chainflip-backend/issues/4540))
- Correct consensus for egress witnessing (no unanimity required) ([#5274](https://github.com/chainflip-io/chainflip-backend/issues/5274))
- Force version bump endpoint ([#5280](https://github.com/chainflip-io/chainflip-backend/issues/5280))
- Filter out stale bitcoin utxos ([#5291](https://github.com/chainflip-io/chainflip-backend/issues/5291))
- Add audit exception for RUSTSEC-2024-0375 ([#5303](https://github.com/chainflip-io/chainflip-backend/issues/5303))
- Redemption amount printed not consistent in rounding ([#5296](https://github.com/chainflip-io/chainflip-backend/issues/5296))
- Only install solana if `run-job` is true 🐛 ([#5304](https://github.com/chainflip-io/chainflip-backend/issues/5304))
- Ensure unused sol deposit channels are closed ([#5312](https://github.com/chainflip-io/chainflip-backend/issues/5312))
- Increase init timeout for backup test ([#5317](https://github.com/chainflip-io/chainflip-backend/issues/5317))
- Keyholder check should use `HistoricalActiveEpochs` ([#5325](https://github.com/chainflip-io/chainflip-backend/issues/5325))
- Don't exit if we can't remove a file that already doesn't exist ([#5328](https://github.com/chainflip-io/chainflip-backend/issues/5328))
- Scale types for pending ceremonies ([#5286](https://github.com/chainflip-io/chainflip-backend/issues/5286))
- Ignore dust underflows in order fills rpc ([#5352](https://github.com/chainflip-io/chainflip-backend/issues/5352))
- Features for test-externalities ([#5365](https://github.com/chainflip-io/chainflip-backend/issues/5365))
- Separate lp account for lp api ([#5354](https://github.com/chainflip-io/chainflip-backend/issues/5354))
- Remove is_vote_valid ([#5363](https://github.com/chainflip-io/chainflip-backend/issues/5363))
- Make boost detection more accurate ([#5369](https://github.com/chainflip-io/chainflip-backend/issues/5369))
- Always sweep on RPC free balance ([#5376](https://github.com/chainflip-io/chainflip-backend/issues/5376))
- Rpc subscription return types ([#5374](https://github.com/chainflip-io/chainflip-backend/issues/5374))
- Retry with search history enabled after some attempts ([#5370](https://github.com/chainflip-io/chainflip-backend/issues/5370))
- Take into account only active suspensions ([#5359](https://github.com/chainflip-io/chainflip-backend/issues/5359))
- Change_utxo not always present ([#5340](https://github.com/chainflip-io/chainflip-backend/issues/5340))

## [1.6.7] - 2024-09-25

### Fixes

- Add missing broker fees migration.
- Close expired Solana channels.

## [1.6.6] - 2024-09-24

### Fixes

- Prevent stale utxos from being selected for egress.

## [1.6.5] - 2024-09-10

### Fixes

- Correct consensus for egress witnessing (no unanimity required)

## [1.6.4] - 2024-09-06

### Fixes

- Consensus for Change elections should not require unanimity

## [1.6.3] - 2024-09-04

### Fixes

- Decrease broadcast timeout constants for sol and arb
- More accurate compute unit limits for Solana
- Only call monotonic median hook if state is updated. ([#5223](https://github.com/chainflip-io/chainflip-backend/issues/5223))
- Remove WS endpoint from Solana settings as it's not used.

## [1.6.2] - 2024-08-30

### Fixes

- Change try_from_iter into from_iter_or_default

## [1.6.1] - 2024-08-30

### Fixes

- Downgrade log message severity for voting / retrier

## [1.6.0] - 2024-08-23

### Features

- Solana gas tweaks ([#5140](https://github.com/chainflip-io/chainflip-backend/issues/5140))
- Core DCA ([#5106](https://github.com/chainflip-io/chainflip-backend/issues/5106))
- Add DCA details to scheduled swaps subscription ([#5182](https://github.com/chainflip-io/chainflip-backend/issues/5182))
- Solana deployments ([#5188](https://github.com/chainflip-io/chainflip-backend/issues/5188))
- Charging broker fee per chunk and in USDC ([#5161](https://github.com/chainflip-io/chainflip-backend/issues/5161))
- FoK for CCM swaps ([#5187](https://github.com/chainflip-io/chainflip-backend/issues/5187))
- Return early if no client ready on retry limited requests ([#5057](https://github.com/chainflip-io/chainflip-backend/issues/5057))
- Expose zero remaining value orders from cf_pool_orders RPC ([#5042](https://github.com/chainflip-io/chainflip-backend/issues/5042))
- Upload `chainflip-engine` shared libraries to S3 💾 ([#5061](https://github.com/chainflip-io/chainflip-backend/issues/5061))
- Exclude validators with negative rep from auction ([#5062](https://github.com/chainflip-io/chainflip-backend/issues/5062))
- RPC to return available pools ([#5065](https://github.com/chainflip-io/chainflip-backend/issues/5065))
- Add boost balances to account info ([#5028](https://github.com/chainflip-io/chainflip-backend/issues/5028))
- Apicall stores signer, store current on chain key ([#5063](https://github.com/chainflip-io/chainflip-backend/issues/5063))
- Allow arbitrary accounts to be used as affiliate broker ([#5097](https://github.com/chainflip-io/chainflip-backend/issues/5097))
- Add FoK config items to `cf_swapping_environment` ([#5099](https://github.com/chainflip-io/chainflip-backend/issues/5099))
- Emit swap request first ([#5102](https://github.com/chainflip-io/chainflip-backend/issues/5102))
- Solana chain integration ([#4849](https://github.com/chainflip-io/chainflip-backend/issues/4849))
- Governance extrinsic to recover Solana Durable Nonces ([#5130](https://github.com/chainflip-io/chainflip-backend/issues/5130))
- Add maybe_ccm_limit ([#5151](https://github.com/chainflip-io/chainflip-backend/issues/5151))
- Solana resigning ([#5124](https://github.com/chainflip-io/chainflip-backend/issues/5124))
- Sol event encoding tests ([#5156](https://github.com/chainflip-io/chainflip-backend/issues/5156))
- DCA parameter validation ([#5144](https://github.com/chainflip-io/chainflip-backend/issues/5144))
- Move asset balances into asset-balances pallet (([PRO-1422](https://linear.app/chainflip/issue/PRO-1422))) ([#5083](https://github.com/chainflip-io/chainflip-backend/issues/5083))
- Bouncer can observe past events ([#5136](https://github.com/chainflip-io/chainflip-backend/issues/5136))
- Generic configurable election-based witnessing pallet ([#5060](https://github.com/chainflip-io/chainflip-backend/issues/5060))
- Added benchmark for delete vote ([#5189](https://github.com/chainflip-io/chainflip-backend/issues/5189))
- Use encoded address in ccm deposit metadata in events ([#5192](https://github.com/chainflip-io/chainflip-backend/issues/5192))
- Add the ability to close all open orders ([#5038](https://github.com/chainflip-io/chainflip-backend/issues/5038))
- Solana chain tracking events ([#5195](https://github.com/chainflip-io/chainflip-backend/issues/5195))

### Fixes

- Add missing Arbitrum block_height ([#5126](https://github.com/chainflip-io/chainflip-backend/issues/5126))
- Account deletion logic to keep boost funds into consideration ([#5059](https://github.com/chainflip-io/chainflip-backend/issues/5059))
- Grep correct spec_version ([#5070](https://github.com/chainflip-io/chainflip-backend/issues/5070))
- 3-node localnet in CI 🥽 ([#5085](https://github.com/chainflip-io/chainflip-backend/issues/5085))
- Pallet versions should match release + bump old dylib version to 1.5.1 ([#5142](https://github.com/chainflip-io/chainflip-backend/issues/5142))
- Qualify nodes based on reputation ([#5118](https://github.com/chainflip-io/chainflip-backend/issues/5118))
- Don't panic in SCC extrinsic detection (([PRO-1250](https://linear.app/chainflip/issue/PRO-1250))) ([#5146](https://github.com/chainflip-io/chainflip-backend/issues/5146))
- Use encoded addresses in refund params for events ([#5138](https://github.com/chainflip-io/chainflip-backend/issues/5138))
- Expose solana ws rpc endpoint 🐛☀️ ([#5162](https://github.com/chainflip-io/chainflip-backend/issues/5162))
- Allow unswept funds to be used in boost ([#5164](https://github.com/chainflip-io/chainflip-backend/issues/5164))

### Refactor

- Impl_pallet_safe_mode for instantiable pallets ([#5058](https://github.com/chainflip-io/chainflip-backend/issues/5058))
- Bouncer cmd for FoK swap ([#5103](https://github.com/chainflip-io/chainflip-backend/issues/5103))
- Move info to correct environment ([#5115](https://github.com/chainflip-io/chainflip-backend/issues/5115))

### Testing

- Bouncer Fill or Kill test ([#5056](https://github.com/chainflip-io/chainflip-backend/issues/5056))
- FoK 0 refund duration ([#5111](https://github.com/chainflip-io/chainflip-backend/issues/5111))
- Add Solana delta ingress witnessing test to bouncer ([#5155](https://github.com/chainflip-io/chainflip-backend/issues/5155))
- Bouncer test for DCA Swap ([#5137](https://github.com/chainflip-io/chainflip-backend/issues/5137))

## [1.5.1] - 2024-08-13

### Documentation

- Point out localnet debug file location 🕵🏻‍♂️ ([#4850](https://github.com/chainflip-io/chainflip-backend/issues/4850))
- Remove the mention of 1Password and Docker login 😅 ([#4988](https://github.com/chainflip-io/chainflip-backend/issues/4988))
- Comment on the + WitnessPeriod

### Features

- RPC lp total balances ([#4951](https://github.com/chainflip-io/chainflip-backend/issues/4951))
- Make FoK constants configurable ([#5024](https://github.com/chainflip-io/chainflip-backend/issues/5024))
- Require upgrade-check pass on merge queue ([#4878](https://github.com/chainflip-io/chainflip-backend/issues/4878))
- Run upgrade-test on commit of trigger ([#4881](https://github.com/chainflip-io/chainflip-backend/issues/4881))
- Swap rate with limit orders [([WEB-1059](https://linear.app/chainflip/issue/WEB-1059))][([WEB-1062](https://linear.app/chainflip/issue/WEB-1062))] ([#4778](https://github.com/chainflip-io/chainflip-backend/issues/4778))
- NetworkFeeTaken includes swap_id ([#4888](https://github.com/chainflip-io/chainflip-backend/issues/4888))
- Upgrade-check is a blocking check on the merge-queue ([#4899](https://github.com/chainflip-io/chainflip-backend/issues/4899))
- Swap input excludes network fee ([#4887](https://github.com/chainflip-io/chainflip-backend/issues/4887))
- Instantiate solana ([#4763](https://github.com/chainflip-io/chainflip-backend/issues/4763))
- Check binary tomls and spec version accurately on release branches ([#4927](https://github.com/chainflip-io/chainflip-backend/issues/4927))
- Run upgrade-test on push to release branches ([#4940](https://github.com/chainflip-io/chainflip-backend/issues/4940))
- Add monitoring RPCs ([#4919](https://github.com/chainflip-io/chainflip-backend/issues/4919))
- Test benchmarks in CI ([#4944](https://github.com/chainflip-io/chainflip-backend/issues/4944))
- Chain state on bouncer failure ([#4948](https://github.com/chainflip-io/chainflip-backend/issues/4948))
- Return deposit tx_hashes where possible ([#4946](https://github.com/chainflip-io/chainflip-backend/issues/4946))
- Try to submit previous btc broadcasts before our own ([#4978](https://github.com/chainflip-io/chainflip-backend/issues/4978))
- Core fill-or-kill logic ([#4950](https://github.com/chainflip-io/chainflip-backend/issues/4950))
- Scheduled swap sub price estimation fallback ([#4987](https://github.com/chainflip-io/chainflip-backend/issues/4987))
- Polkadot v1.2.5 support ([#5026](https://github.com/chainflip-io/chainflip-backend/issues/5026))
- Add fok params to SwapDepositAddressReady ([#5013](https://github.com/chainflip-io/chainflip-backend/issues/5013))
- RPC safe mode statuses ([#4967](https://github.com/chainflip-io/chainflip-backend/issues/4967))
- Scale to json decoder ([#4889](https://github.com/chainflip-io/chainflip-backend/issues/4889))
- Consistent broker api address strings ([#5030](https://github.com/chainflip-io/chainflip-backend/issues/5030))
- Smart retrier endpoint selection ([#4984](https://github.com/chainflip-io/chainflip-backend/issues/4984))
- Add primary/secondary label to RPC_RETRIER_TOTAL_REQUESTS metric ([#5015](https://github.com/chainflip-io/chainflip-backend/issues/5015))
- Add `chainflip-node` probe scripts 🩺 ([#5033](https://github.com/chainflip-io/chainflip-backend/issues/5033))
- Upload `chainflip-engine` shared libraries to S3 💾 ([#5061](https://github.com/chainflip-io/chainflip-backend/issues/5061)) ([#5067](https://github.com/chainflip-io/chainflip-backend/issues/5067))
- Expose zero remaining value orders from cf_pool_orders RPC ([#5042](https://github.com/chainflip-io/chainflip-backend/issues/5042))
- Protect against pending swaps during upgrade
- Also check PendingCcms
- Add boost balances to account info ([#5028](https://github.com/chainflip-io/chainflip-backend/issues/5028))
- Add FoK config items to `cf_swapping_environment` ([#5099](https://github.com/chainflip-io/chainflip-backend/issues/5099))
- Set Solana ChainState
- Chore: bump openssl ([#5066](https://github.com/chainflip-io/chainflip-backend/issues/5066)) ([#5068](https://github.com/chainflip-io/chainflip-backend/issues/5068))
- Feat: apicall stores signer, store current on chain key ([#5063](https://github.com/chainflip-io/chainflip-backend/issues/5063))

### Fixes

- Wait for new balance on transfer asset ([#4836](https://github.com/chainflip-io/chainflip-backend/issues/4836))
- Consistent boost fee math ([#4857](https://github.com/chainflip-io/chainflip-backend/issues/4857))
- Kill node correctly in upgrade-test ([#4848](https://github.com/chainflip-io/chainflip-backend/issues/4848))
- Use release-persa for upgrade-test ([#4863](https://github.com/chainflip-io/chainflip-backend/issues/4863))
- Add `ca-certificates` to docker images 🐛 ([#4864](https://github.com/chainflip-io/chainflip-backend/issues/4864))
- Engine-runner permissions +x ([#4866](https://github.com/chainflip-io/chainflip-backend/issues/4866))
- Upgrade test same version ([#4868](https://github.com/chainflip-io/chainflip-backend/issues/4868))
- Run Arbitrum migrations ([#4876](https://github.com/chainflip-io/chainflip-backend/issues/4876))
- Remove bad equals ([#4879](https://github.com/chainflip-io/chainflip-backend/issues/4879))
- Check version correctly ([#4871](https://github.com/chainflip-io/chainflip-backend/issues/4871))
- Add merge group for downloading ([#4885](https://github.com/chainflip-io/chainflip-backend/issues/4885))
- Restart node on compatible upgrade ([#4886](https://github.com/chainflip-io/chainflip-backend/issues/4886))
- Update sisyphos genesis hash ([#4900](https://github.com/chainflip-io/chainflip-backend/issues/4900))
- Vault activation and initialization ([#4902](https://github.com/chainflip-io/chainflip-backend/issues/4902))
- Use median for base_fee and gas_fee_multiplier for arbitrum ([#4914](https://github.com/chainflip-io/chainflip-backend/issues/4914))
- Utxo consolidation works without prev key ([#4903](https://github.com/chainflip-io/chainflip-backend/issues/4903))
- Add missing debug.log on recreate in localnet/manage.sh ([#4916](https://github.com/chainflip-io/chainflip-backend/issues/4916))
- More robust governance bouncer test ([#4912](https://github.com/chainflip-io/chainflip-backend/issues/4912))
- Benchmarks artefact name 🐛 ([#4931](https://github.com/chainflip-io/chainflip-backend/issues/4931))
- Change the dylib id so it can be found with rpath ([#4923](https://github.com/chainflip-io/chainflip-backend/issues/4923))
- Correctly refrence `berghain` bin artefact 🐛 ([#4935](https://github.com/chainflip-io/chainflip-backend/issues/4935))
- Change field name ([#4937](https://github.com/chainflip-io/chainflip-backend/issues/4937))
- Mac rpath search should use executable's directory ([#4947](https://github.com/chainflip-io/chainflip-backend/issues/4947))
- Cannot add 0 funds to boost pool ([#4953](https://github.com/chainflip-io/chainflip-backend/issues/4953))
- Package should use old dylibs based on tags ([#4966](https://github.com/chainflip-io/chainflip-backend/issues/4966))
- Btc_utxo_consolidation import ([#4968](https://github.com/chainflip-io/chainflip-backend/issues/4968))
- Print cause of settings error ([#4972](https://github.com/chainflip-io/chainflip-backend/issues/4972))
- Use correct network for version bump check ([#4977](https://github.com/chainflip-io/chainflip-backend/issues/4977))
- Don't ignore arb settings ([#4982](https://github.com/chainflip-io/chainflip-backend/issues/4982))
- Remove prewitnessed deposits migration should migrate boost status ([#4993](https://github.com/chainflip-io/chainflip-backend/issues/4993))
- Use U256 return value for asset volume ([#4986](https://github.com/chainflip-io/chainflip-backend/issues/4986))
- Eagerly prune ExtraCallData ([#4994](https://github.com/chainflip-io/chainflip-backend/issues/4994))
- Only use cache on PRs to main ([#5007](https://github.com/chainflip-io/chainflip-backend/issues/5007))
- Record_fees ([#5011](https://github.com/chainflip-io/chainflip-backend/issues/5011))
- Remove rust cache ([#5010](https://github.com/chainflip-io/chainflip-backend/issues/5010))
- Add latest chainflip-engine `dylib` and `.so` files 🐛 ([#5020](https://github.com/chainflip-io/chainflip-backend/issues/5020))
- Clean up broadcast state on success only ([#4758](https://github.com/chainflip-io/chainflip-backend/issues/4758))
- Use rpath in engine dylib ([#5031](https://github.com/chainflip-io/chainflip-backend/issues/5031))
- Ingress-egress pallet migration co-dependency ([#5032](https://github.com/chainflip-io/chainflip-backend/issues/5032))
- Rpath name on 1.4.5 dylib ([#5046](https://github.com/chainflip-io/chainflip-backend/issues/5046))
- Allow validators to deregister once they no longer have relevant key material ([#5045](https://github.com/chainflip-io/chainflip-backend/issues/5045))
- Cp .so files to /usr/lib ([#5051](https://github.com/chainflip-io/chainflip-backend/issues/5051))
- Account deletion logic to keep boost funds into consideration ([#5059](https://github.com/chainflip-io/chainflip-backend/issues/5059))
- Update dylib id
- Prewitness deposits without delaying for a block
- Ccm transfers should charge broker fee
- Make network fee migration idempotent
- Api call migrations
- Use encoded address for refund_address in events ([#5135](https://github.com/chainflip-io/chainflip-backend/issues/5135))
- Fix: Add missing Arbitrum block_height ([#5126](https://github.com/chainflip-io/chainflip-backend/issues/5126))
- Fix: grep correct spec_version ([#5070](https://github.com/chainflip-io/chainflip-backend/issues/5070)) ([#5071](https://github.com/chainflip-io/chainflip-backend/issues/5071))

### Refactor

- Rename cf_asset_balances to cf_asset_free_balances ([#4837](https://github.com/chainflip-io/chainflip-backend/issues/4837))
- Ensure crypto ready ([#4858](https://github.com/chainflip-io/chainflip-backend/issues/4858))
- Remove storage for prewitnessed deposits ([#4833](https://github.com/chainflip-io/chainflip-backend/issues/4833))
- Migrate file to new observe event ([#4907](https://github.com/chainflip-io/chainflip-backend/issues/4907))
- Remove old observeEvent and observeBadEvent ([#4958](https://github.com/chainflip-io/chainflip-backend/issues/4958))
- Multicast subscriptions ([#4980](https://github.com/chainflip-io/chainflip-backend/issues/4980))
- Bouncer cleanup ([#4901](https://github.com/chainflip-io/chainflip-backend/issues/4901))
- Move collected network fee to swapping pallet ([#5014](https://github.com/chainflip-io/chainflip-backend/issues/5014))
- Move info to correct environment ([#5115](https://github.com/chainflip-io/chainflip-backend/issues/5115))

### Testing

- Adjust btc eth ccm ([#4873](https://github.com/chainflip-io/chainflip-backend/issues/4873))
- Basic runner tests for help and version ([#4983](https://github.com/chainflip-io/chainflip-backend/issues/4983))
- Engine-runner command line args passing filters correctly ([#5001](https://github.com/chainflip-io/chainflip-backend/issues/5001))
- Bouncer Fill or Kill test ([#5056](https://github.com/chainflip-io/chainflip-backend/issues/5056))
- Add retrial mechanism for EVM broadcasts ([#4875](https://github.com/chainflip-io/chainflip-backend/issues/4875))

## [1.4.5] - 2024-07-01

### Fixes

- Fix Polkadot transaction encoding by adding the new CheckMetadataHash field to SignedExtra.

## [1.4.4] - 2024-06-28

### Fixes

- Eager pruning of Chain Tracking witness data. ([#4994](https://github.com/chainflip-io/chainflip-backend/issues/4994))
- Ensure broker fees are credited correctly. ([#5011](https://github.com/chainflip-io/chainflip-backend/issues/5011))

## [1.4.3] - 2024-06-18

### Fixes

- Print cause of settings error ([#4972](https://github.com/chainflip-io/chainflip-backend/issues/4972))

## [1.4.2] - 2024-06-03

### Features

- Add arbitrum support (([PRO-1154](https://linear.app/chainflip/issue/PRO-1154))) ([#4486](https://github.com/chainflip-io/chainflip-backend/issues/4486))
- Per chain safe mode to restrict deposits ([#4819](https://github.com/chainflip-io/chainflip-backend/issues/4819))
- Limit the number of utxos selected for egress ([#4559](https://github.com/chainflip-io/chainflip-backend/issues/4559))
- Rpc endpoint for json-encoded events ([#4610](https://github.com/chainflip-io/chainflip-backend/issues/4610))
- Update sisyphos and perseverance chainspecs ([#4621](https://github.com/chainflip-io/chainflip-backend/issues/4621)) ([#4635](https://github.com/chainflip-io/chainflip-backend/issues/4635))
- Move broker_fee_collection_test inside all_concurrent_test ([#4622](https://github.com/chainflip-io/chainflip-backend/issues/4622))
- Add broker api connection limit option ([#4643](https://github.com/chainflip-io/chainflip-backend/issues/4643))
- RPC for returning scale-encoded System events ([#4638](https://github.com/chainflip-io/chainflip-backend/issues/4638))
- Support account deletion ([#4314](https://github.com/chainflip-io/chainflip-backend/issues/4314))
- Lock `bitcoin` and `polkadot` images to a specific commit 🔒 ([#4686](https://github.com/chainflip-io/chainflip-backend/issues/4686))
- Add chainspecs of all network to docker 📜🐳 ([#4702](https://github.com/chainflip-io/chainflip-backend/issues/4702))
- Update metric's buckets values ([#4708](https://github.com/chainflip-io/chainflip-backend/issues/4708))
- Gas swaps use swapping queue ([#4697](https://github.com/chainflip-io/chainflip-backend/issues/4697))
- Continuous transfer of old utxos ([#4680](https://github.com/chainflip-io/chainflip-backend/issues/4680))
- Handle prewitness deposits ([#4698](https://github.com/chainflip-io/chainflip-backend/issues/4698))
- Emit event to help diagnose failed witnessing reports ([#4741](https://github.com/chainflip-io/chainflip-backend/issues/4741))
- Add prewitness deposit events ([#4745](https://github.com/chainflip-io/chainflip-backend/issues/4745))
- Make price impact limit configurable per pool ([#4750](https://github.com/chainflip-io/chainflip-backend/issues/4750))
- Write snapshot if try runtime check fails ([#4657](https://github.com/chainflip-io/chainflip-backend/issues/4657))
- Add pool created events ([#4761](https://github.com/chainflip-io/chainflip-backend/issues/4761))
- Authorities should be sorted pseudo-randomly ([#4752](https://github.com/chainflip-io/chainflip-backend/issues/4752))
- Cf_boost_pools_depth rpc ([#4771](https://github.com/chainflip-io/chainflip-backend/issues/4771))
- Added safe mode for ingress egress pallet ([#4779](https://github.com/chainflip-io/chainflip-backend/issues/4779))
- Cf_boost_pool_details rpc ([#4780](https://github.com/chainflip-io/chainflip-backend/issues/4780))
- Allow for single binary CFE upgrades ([#4634](https://github.com/chainflip-io/chainflip-backend/issues/4634))
- Optimistic build, streamlined ci-main ([#4806](https://github.com/chainflip-io/chainflip-backend/issues/4806))
- Try-runtime build step on dev ci ([#4807](https://github.com/chainflip-io/chainflip-backend/issues/4807))
- Better diagnostics for bouncer swaps ([#4812](https://github.com/chainflip-io/chainflip-backend/issues/4812))
- Governance extrinsic to create boost pools ([#4816](https://github.com/chainflip-io/chainflip-backend/issues/4816))
- Store boost fees explicitly + rpc ([#4818](https://github.com/chainflip-io/chainflip-backend/issues/4818))
- LP Asset rebalancing (([PRO-1259](https://linear.app/chainflip/issue/PRO-1259))) ([#4784](https://github.com/chainflip-io/chainflip-backend/issues/4784))
- Efficient Arbitrum witnessing (([PRO-1098](https://linear.app/chainflip/issue/PRO-1098))) ([#4811](https://github.com/chainflip-io/chainflip-backend/issues/4811))
- Affiliate Brokers ([#4777](https://github.com/chainflip-io/chainflip-backend/issues/4777))

### Fixes

- Start localnet using correct commit ([#4623](https://github.com/chainflip-io/chainflip-backend/issues/4623))
- Allow OldAsset to support unambiguously encoding Arb USDC and Eth USDC, while maintaining backcompat (([PRO-1237](https://linear.app/chainflip/issue/PRO-1237))) ([#4614](https://github.com/chainflip-io/chainflip-backend/issues/4614))
- Usdt should use new encoding not legacy ([#4633](https://github.com/chainflip-io/chainflip-backend/issues/4633))
- Missing feature flags ([#4639](https://github.com/chainflip-io/chainflip-backend/issues/4639))
- Change pallet ordering to prevent breakage ([#4640](https://github.com/chainflip-io/chainflip-backend/issues/4640))
- Revert changes to sisyphos chainspec ([#4641](https://github.com/chainflip-io/chainflip-backend/issues/4641))
- Return rpc error ([#4637](https://github.com/chainflip-io/chainflip-backend/issues/4637))
- More try-runtime unwraps. ([#4648](https://github.com/chainflip-io/chainflip-backend/issues/4648))
- Publish `chainflip-engine1.3` to debian packages 🐞 ([#4653](https://github.com/chainflip-io/chainflip-backend/issues/4653))
- Correct cfe-events pallet version ([#4658](https://github.com/chainflip-io/chainflip-backend/issues/4658))
- Remove unused cli command line options ([#4644](https://github.com/chainflip-io/chainflip-backend/issues/4644))
- Replace u128 with U256 ([#4656](https://github.com/chainflip-io/chainflip-backend/issues/4656))
- Remove cfe events migration ([#4671](https://github.com/chainflip-io/chainflip-backend/issues/4671))
- Update confusing runtime spec version check 🤦‍♂️ ([#4672](https://github.com/chainflip-io/chainflip-backend/issues/4672))
- Submission watcher could confuse/lose track of submissions ([#4667](https://github.com/chainflip-io/chainflip-backend/issues/4667))
- Cf_pools_environment rpc encoding ([#4674](https://github.com/chainflip-io/chainflip-backend/issues/4674))
- Rename slippage -> price impact ([#4679](https://github.com/chainflip-io/chainflip-backend/issues/4679))
- Replace sepolia usdt address ([#4683](https://github.com/chainflip-io/chainflip-backend/issues/4683))
- Add dummy benchmark for account roles pallet ([#4684](https://github.com/chainflip-io/chainflip-backend/issues/4684))
- Typo in the error message ([#4694](https://github.com/chainflip-io/chainflip-backend/issues/4694))
- Correct perseverance chainspec on main ([#4704](https://github.com/chainflip-io/chainflip-backend/issues/4704))
- Continuous adapter ([#4707](https://github.com/chainflip-io/chainflip-backend/issues/4707))
- Make benchmarks work again ([#4716](https://github.com/chainflip-io/chainflip-backend/issues/4716))
- Uncomment pools pallet migration ([#4725](https://github.com/chainflip-io/chainflip-backend/issues/4725))
- Remove misleading error ([#4726](https://github.com/chainflip-io/chainflip-backend/issues/4726))
- Migration for earned fees ([#4733](https://github.com/chainflip-io/chainflip-backend/issues/4733))
- Broker flakiness on bouncer CI ([#4736](https://github.com/chainflip-io/chainflip-backend/issues/4736))
- Update some obvious gaps / inaccuracies in the main readmes ([#4738](https://github.com/chainflip-io/chainflip-backend/issues/4738))
- Use new perseverance genesis hash ([#4748](https://github.com/chainflip-io/chainflip-backend/issues/4748))
- Set initial arb block ([#4753](https://github.com/chainflip-io/chainflip-backend/issues/4753))
- Initialise ingress egress pallet values for arbitrum ([#4762](https://github.com/chainflip-io/chainflip-backend/issues/4762))
- ([PRO-1330](https://linear.app/chainflip/issue/PRO-1330)) - Move Location::panic() to inside the function, so it outputs the caller of the fn and not of the async block poll fn. ([#4769](https://github.com/chainflip-io/chainflip-backend/issues/4769))
- Arb vault rotation migration ([#4770](https://github.com/chainflip-io/chainflip-backend/issues/4770))
- Use `ubuntu-22.04` for benchmark runner provisioning workflow 🐛 ([#4773](https://github.com/chainflip-io/chainflip-backend/issues/4773))
- Extend upgrade timeout ([#4774](https://github.com/chainflip-io/chainflip-backend/issues/4774))
- Increase concurrent timeout ([#4775](https://github.com/chainflip-io/chainflip-backend/issues/4775))
- Git fetch all before checkout ([#4776](https://github.com/chainflip-io/chainflip-backend/issues/4776))
- Dry run gets fresh runtime version (([PRO-1249](https://linear.app/chainflip/issue/PRO-1249))) ([#4669](https://github.com/chainflip-io/chainflip-backend/issues/4669))
- Dot metadata update ([#4786](https://github.com/chainflip-io/chainflip-backend/issues/4786))
- Take fee on to usdc ([#4801](https://github.com/chainflip-io/chainflip-backend/issues/4801)) ([#4804](https://github.com/chainflip-io/chainflip-backend/issues/4804))
- Sign tx with correct key during rotation ([#4794](https://github.com/chainflip-io/chainflip-backend/issues/4794))
- Don't set code red on "agg-key set by gov-key" ([#4813](https://github.com/chainflip-io/chainflip-backend/issues/4813))
- Improve container pull times ⌚️ ([#4827](https://github.com/chainflip-io/chainflip-backend/issues/4827))
- Dont delete `/sbin` dirs 😵‍💫 ([#4828](https://github.com/chainflip-io/chainflip-backend/issues/4828))
- Upgrade test permissions ([#4838](https://github.com/chainflip-io/chainflip-backend/issues/4838))
- Upgrade test to kill node correctly ([#4865](https://github.com/chainflip-io/chainflip-backend/issues/4865))
- Add `ca-certificates` to docker images 🐛 ([#4867](https://github.com/chainflip-io/chainflip-backend/issues/4867))
- Increase localnet chainflip-node request and response size 1.4 ([#4880](https://github.com/chainflip-io/chainflip-backend/issues/4880))
- Prevent liquidity saturation during fee estimation ([#4834](https://github.com/chainflip-io/chainflip-backend/issues/4834)) ([#4883](https://github.com/chainflip-io/chainflip-backend/issues/4883))
- Increase javascript memory limit for bouncer all_concurrent_tests ([#4904](https://github.com/chainflip-io/chainflip-backend/issues/4904))

### Refactor

- Move vanity names to account roles pallet ([#4719](https://github.com/chainflip-io/chainflip-backend/issues/4719))
- Autodisconnect dot clients ([#4772](https://github.com/chainflip-io/chainflip-backend/issues/4772))
- Minor cleanup of retrier code and vault pallet ([#4803](https://github.com/chainflip-io/chainflip-backend/issues/4803))
- Auto-disconnect client ([#4820](https://github.com/chainflip-io/chainflip-backend/issues/4820))
- Refactor setup ([#4825](https://github.com/chainflip-io/chainflip-backend/issues/4825))

### Documentation

- Fix a typo and minor grammar issue in PRACTICES.md ([#4695](https://github.com/chainflip-io/chainflip-backend/issues/4695))

## [1.3.2] - 2024-03-27

### Features

- Add chainspecs of all network to docker 📜🐳 ([#4705](https://github.com/chainflip-io/chainflip-backend/issues/4705))
- Remove backcompat asset encoding from rpcs (and make them line up with newer Asset encoding) ([#4710](https://github.com/chainflip-io/chainflip-backend/issues/4710)

### Fixes

- Typo in the error message ([#4694](https://github.com/chainflip-io/chainflip-backend/issues/4694))
- Cherry-pick correct chainspecs for sisyphos and perseverance ([#4703](https://github.com/chainflip-io/chainflip-backend/issues/4703))
- Continuous adapter ([#4707](https://github.com/chainflip-io/chainflip-backend/issues/4707))

## [1.3.1] - 2024-03-22

- Logging: LP-API panic reported in submission watcher ([#4664](https://github.com/chainflip-io/chainflip-backend/issues/4664))
- Remove unused CLI command line options ([#4644] (<https://github.com/chainflip-io/chainflip-backend/issues/4644>))
- Add USDT to banana mode and update code to reflect storage changes ([#4685](https://github.com/chainflip-io/chainflip-backend/issues/4685))
- Add broker api connection limit option ([#4643](https://github.com/chainflip-io/chainflip-backend/issues/4643))
- Update sisyphos and perseverance chainspecs ([#4621](https://github.com/chainflip-io/chainflip-backend/issues/4621)) ([#4635](https://github.com/chainflip-io/chainflip-backend/issues/4635))
- Update confusing runtime spec version check for releases ([#4672](https://github.com/chainflip-io/chainflip-backend/issues/4672))
- Fix: submission watcher could confuse/lose track of submissions ([#4667](https://github.com/chainflip-io/chainflip-backend/issues/4667))
- Fix: cf_pools_environment rpc encoding ([#4674](https://github.com/chainflip-io/chainflip-backend/issues/4674))
- Revert changes to sisyphos chainspec ([#4641](https://github.com/chainflip-io/chainflip-backend/issues/4641))
- Allow OldAsset to support unambiguously encoding Arb USDC and Eth USDC, while maintaining backcompat (([PRO-1237](https://linear.app/chainflip/issue/PRO-1237))) ([#4614](https://github.com/chainflip-io/chainflip-backend/issues/4614))
- Remove aptly check from publish workflow ([#4650] (<https://github.com/chainflip-io/chainflip-backend/issues/4650>))
- Run CI on `nscloud` runners ([#4505](https://github.com/chainflip-io/chainflip-backend/issues/4505))
- Usdt should use new encoding not legacy ([#4633](https://github.com/chainflip-io/chainflip-backend/issues/4633))
- Publish `chainflip-engine1.3` to debian packages ([#4653](https://github.com/chainflip-io/chainflip-backend/issues/4653)) ([#4654](https://github.com/chainflip-io/chainflip-backend/issues/4654))
- Replace u128 with U256 ([#4656](https://github.com/chainflip-io/chainflip-backend/issues/4656)) ([#4663](https://github.com/chainflip-io/chainflip-backend/issues/4663))
- Update usdt address for testnet ([#4678](https://github.com/chainflip-io/chainflip-backend/issues/4678))
- Scheduled Swaps Subscription ([#4525](https://github.com/chainflip-io/chainflip-backend/issues/4525))
- Added boost_fee param ([#4469](https://github.com/chainflip-io/chainflip-backend/issues/4469))
- Added network fee to swapping environment ([#4470](https://github.com/chainflip-io/chainflip-backend/issues/4470))
- Add boost fee field to DepositChannelDetails ([#4492](https://github.com/chainflip-io/chainflip-backend/issues/4492))
- Expose ingress egress env fees in asset amounts ([#4497](https://github.com/chainflip-io/chainflip-backend/issues/4497))
- Storage migrations for signing refactor. ([#4493](https://github.com/chainflip-io/chainflip-backend/issues/4493))
- Ingress-egress-tracker on localnet startup ([#4481](https://github.com/chainflip-io/chainflip-backend/issues/4481))
- Punish nodes that do not witness in time ([#4507](https://github.com/chainflip-io/chainflip-backend/issues/4507))
- Auto pick non-breaking changes ([#4498](https://github.com/chainflip-io/chainflip-backend/issues/4498))
- Charge a fee for opening swap deposit addresses ([#4512](https://github.com/chainflip-io/chainflip-backend/issues/4512))
- More information added to AllBatchError. (([PRO-1171](https://linear.app/chainflip/issue/PRO-1171))) ([#4535](https://github.com/chainflip-io/chainflip-backend/issues/4535))
- Bump substrate deps to polkadot-sdk 1.6 ([#4504](https://github.com/chainflip-io/chainflip-backend/issues/4504))
- Extensible multi-key rotator ([#4546](https://github.com/chainflip-io/chainflip-backend/issues/4546))
- Debug logs on runtime upgrade test ([#4556](https://github.com/chainflip-io/chainflip-backend/issues/4556))
- Deploy L2 contracts upon localnet startup and send L2 TXs ([#4558](https://github.com/chainflip-io/chainflip-backend/issues/4558))
- Add broker info [([WEB-925](https://linear.app/chainflip/issue/WEB-925))] ([#4560](https://github.com/chainflip-io/chainflip-backend/issues/4560))
- Store prewitnessed deposits with id ([#4496](https://github.com/chainflip-io/chainflip-backend/issues/4496))
- Relative Slippage Limits (([PRO-1207](https://linear.app/chainflip/issue/PRO-1207))) ([#4547](https://github.com/chainflip-io/chainflip-backend/issues/4547))
- Expose tx_hash on BroadcastSuccess event ([#4561](https://github.com/chainflip-io/chainflip-backend/issues/4561))
- Add boost lp account to bouncer and fund it on setup_swaps ([#4552](https://github.com/chainflip-io/chainflip-backend/issues/4552))
- Expose command for broker fee withdrawal ([#4581](https://github.com/chainflip-io/chainflip-backend/issues/4581))
- Add block height and deposit details to PrewitnessedDeposit ([#4606](https://github.com/chainflip-io/chainflip-backend/issues/4606))
- Introduce tx fee multiplier storage item ([#4594](https://github.com/chainflip-io/chainflip-backend/issues/4594))
- Add channel opening fee to DepositAddressReady Events ([#4609](https://github.com/chainflip-io/chainflip-backend/issues/4609))
- Use swapping queue when swapping network fee for burn ([#4584](https://github.com/chainflip-io/chainflip-backend/issues/4584))
- Reputation safe mode should not prevent backup emissions ([#4485](https://github.com/chainflip-io/chainflip-backend/issues/4485))
- Recreate debug.log in build-localnet ([#4487](https://github.com/chainflip-io/chainflip-backend/issues/4487))
- Allow redemption if balance < sum of restricted funds ([#4488](https://github.com/chainflip-io/chainflip-backend/issues/4488))
- Update `snow` package to fix audit issue ([#4506](https://github.com/chainflip-io/chainflip-backend/issues/4506))
- Nicer formatting of dot addresses and payloads ([#4511](https://github.com/chainflip-io/chainflip-backend/issues/4511))
- Downgrade upload/download artifact ([#4516](https://github.com/chainflip-io/chainflip-backend/issues/4516))
- Remove old runtime benchmarks ([#4514](https://github.com/chainflip-io/chainflip-backend/issues/4514))
- Version flag ([#4520](https://github.com/chainflip-io/chainflip-backend/issues/4520))
- Remove old failed ccms ([#4502](https://github.com/chainflip-io/chainflip-backend/issues/4502))
- Pull first ([#4526](https://github.com/chainflip-io/chainflip-backend/issues/4526))
- Re-add version update ([#4533](https://github.com/chainflip-io/chainflip-backend/issues/4533))
- Don't remove `docker-compose.yml` when network stops ([#4541](https://github.com/chainflip-io/chainflip-backend/issues/4541))
- Upgrade-test should restart the chainflip-nodes on an incompatible upgrade ([#4490](https://github.com/chainflip-io/chainflip-backend/issues/4490))
- Ensure channel open fee can be paid in benchmarks ([#4544](https://github.com/chainflip-io/chainflip-backend/issues/4544))
- Activate missing migrations ([#4550](https://github.com/chainflip-io/chainflip-backend/issues/4550))
- Allow test coverage to run ([#4555](https://github.com/chainflip-io/chainflip-backend/issues/4555))
- More lenient max deposit fee in bouncer test ([#4564](https://github.com/chainflip-io/chainflip-backend/issues/4564))
- Wait for ThresholdSignature success before switching to NewKeysActivated ([#4534](https://github.com/chainflip-io/chainflip-backend/issues/4534))
- Continuous adapter (([PRO-684](https://linear.app/chainflip/issue/PRO-684))) ([#4503](https://github.com/chainflip-io/chainflip-backend/issues/4503))
- Remove bounded balance check ([#4575](https://github.com/chainflip-io/chainflip-backend/issues/4575))
- Disable try-state checks ([#4576](https://github.com/chainflip-io/chainflip-backend/issues/4576))
- Runtime upgrade state check uses AllPalletsWithoutSystem ([#4583](https://github.com/chainflip-io/chainflip-backend/issues/4583))
- Just check that the balance after is greater than before ([#4587](https://github.com/chainflip-io/chainflip-backend/issues/4587))
- Remove tight bound for ingress fee on broker test ([#4591](https://github.com/chainflip-io/chainflip-backend/issues/4591))
- Use correct pnpm deps for upgrade-test ([#4596](https://github.com/chainflip-io/chainflip-backend/issues/4596))
- Upgrade test pnpm install from commit ([#4600](https://github.com/chainflip-io/chainflip-backend/issues/4600))
- RUSTSEC-2024-0019 ([#4604](https://github.com/chainflip-io/chainflip-backend/issues/4604))
- Patch 1.2 broker test ([#4607](https://github.com/chainflip-io/chainflip-backend/issues/4607))
- Allow CLI to run in Debug mode ([#4605](https://github.com/chainflip-io/chainflip-backend/issues/4605))
- Swap subscription amounts as hex ([#4611](https://github.com/chainflip-io/chainflip-backend/issues/4611))
- Remove RpcAsset (([PRO-1187](https://linear.app/chainflip/issue/PRO-1187))) ([#4491](https://github.com/chainflip-io/chainflip-backend/issues/4491))
- Use ForeignChainAndAsset ([#4536](https://github.com/chainflip-io/chainflip-backend/issues/4536))
- Pass tx_ref as an extrinsic parameter ([#4579](https://github.com/chainflip-io/chainflip-backend/issues/4579))
- Pass out CFE incompatibility exit information to main ([#4563](https://github.com/chainflip-io/chainflip-backend/issues/4563))
- Update Solana image to latest tag ([#4574](https://github.com/chainflip-io/chainflip-backend/issues/4574))
- Ingress-egress-tracker: Add tx_ref to redis ([#4573](https://github.com/chainflip-io/chainflip-backend/issues/4573))
- Remove Arbitrum from cherry-picked code
- Add USDT ([#4628](https://github.com/chainflip-io/chainflip-backend/issues/4628))

## [1.2.1] - 2024-03-04

### Features

- Price impact protection for swaps ([#4547](https://github.com/chainflip-io/chainflip-backend/pull/4547))

## [1.2.0] - 2024-02-02

### Features

- Decouple CFE from SC events ([#4382](https://github.com/chainflip-io/chainflip-backend/issues/4382))
- Expose ingress and egress fees on events ([#4442](https://github.com/chainflip-io/chainflip-backend/issues/4442))
- BitcoinFeeInfo: Store single field, derive the rest (([PRO-1073](https://linear.app/chainflip/issue/PRO-1073))) ([#4372](https://github.com/chainflip-io/chainflip-backend/issues/4372))
- Track btc fees on success ([#4334](https://github.com/chainflip-io/chainflip-backend/issues/4334))
- Shave fees on ingress ([#4335](https://github.com/chainflip-io/chainflip-backend/issues/4335))
- Add version cmd to all bins ([#4343](https://github.com/chainflip-io/chainflip-backend/issues/4343))
- API Bins check SC compatibility ([#4342](https://github.com/chainflip-io/chainflip-backend/issues/4342))
- Enforce version is greater than release version on PRs to main ([#4351](https://github.com/chainflip-io/chainflip-backend/issues/4351))
- Spec_version of PR is greater than spec version of current release ([#4355](https://github.com/chainflip-io/chainflip-backend/issues/4355))
- End to end network upgrade github action ([#4274](https://github.com/chainflip-io/chainflip-backend/issues/4274))
- Btc utxo consolidation ([#4338](https://github.com/chainflip-io/chainflip-backend/issues/4338))
- Add chaintracking metric ([#4369](https://github.com/chainflip-io/chainflip-backend/issues/4369))
- Order_fills rpc (([PRO-1044](https://linear.app/chainflip/issue/PRO-1044))) ([#4376](https://github.com/chainflip-io/chainflip-backend/issues/4376))
- Track deposit witnesses and egress confirmations [([WEB-715](https://linear.app/chainflip/issue/WEB-715))] ([#4370](https://github.com/chainflip-io/chainflip-backend/issues/4370))
- Nightly bouncer ([#4400](https://github.com/chainflip-io/chainflip-backend/issues/4400))
- Bouncer command to check how many validator witnessed something ([#4408](https://github.com/chainflip-io/chainflip-backend/issues/4408))
- Add witness safety margin [([PRO-1059](https://linear.app/chainflip/issue/PRO-1059))] ([#4438](https://github.com/chainflip-io/chainflip-backend/issues/4438))
- Solana localnet ([#4428](https://github.com/chainflip-io/chainflip-backend/issues/4428))
- Upgrade test can be run from any commit on main ([#4421](https://github.com/chainflip-io/chainflip-backend/issues/4421))
- Improve ceremony metrics ([#4354](https://github.com/chainflip-io/chainflip-backend/issues/4354))
- Upgrade-test can work on releases ([#4453](https://github.com/chainflip-io/chainflip-backend/issues/4453))
- CFE processes SC events in the initial block on startup ([#4228](https://github.com/chainflip-io/chainflip-backend/issues/4228))
- Nightly upgrade ([#4462](https://github.com/chainflip-io/chainflip-backend/issues/4462))
- Run tests in release-mode (pragmatic approach) ([#4441](https://github.com/chainflip-io/chainflip-backend/issues/4441))
- Expose all ignored egresses in ingress-egress pallet ([#4458](https://github.com/chainflip-io/chainflip-backend/issues/4458))

### Fixes

- CFE Witnessing, use parent block metadata when decoding events ([#4331](https://github.com/chainflip-io/chainflip-backend/issues/4331))
- Build sisyphos with production profile ([#4327](https://github.com/chainflip-io/chainflip-backend/issues/4327))
- Sweeping before withdrawal ([#4337](https://github.com/chainflip-io/chainflip-backend/issues/4337))
- Changelog check 🤫 ([#4348](https://github.com/chainflip-io/chainflip-backend/issues/4348))
- Connections can become stale when reconnecting ([#4310](https://github.com/chainflip-io/chainflip-backend/issues/4310))
- Btc witnesser test failing sometimes ([#4353](https://github.com/chainflip-io/chainflip-backend/issues/4353))
- Remove pre-witnessing functionality ([#4358](https://github.com/chainflip-io/chainflip-backend/issues/4358))
- Can timeout when updating CFE version ([#4365](https://github.com/chainflip-io/chainflip-backend/issues/4365))
- Use correct runtime name for upgrade test ([#4378](https://github.com/chainflip-io/chainflip-backend/issues/4378))
- Bitcoin deposit witness code (([PRO-1078](https://linear.app/chainflip/issue/PRO-1078))) ([#4373](https://github.com/chainflip-io/chainflip-backend/issues/4373))
- Ensure api lib version is bumped ([#4387](https://github.com/chainflip-io/chainflip-backend/issues/4387))
- Cargo fmt ([#4392](https://github.com/chainflip-io/chainflip-backend/issues/4392))
- Remove meaningless bearer token ([#4397](https://github.com/chainflip-io/chainflip-backend/issues/4397))
- Avoid SCC "sparse stream" error in CLI when making requests (([PRO-998](https://linear.app/chainflip/issue/PRO-998))) ([#4393](https://github.com/chainflip-io/chainflip-backend/issues/4393))
- Bump subxt version to 0.32.1 ([#4388](https://github.com/chainflip-io/chainflip-backend/issues/4388))
- Return correct error in cf-pool pallet ([#4405](https://github.com/chainflip-io/chainflip-backend/issues/4405))
- Use existing script for upgrade job ([#4403](https://github.com/chainflip-io/chainflip-backend/issues/4403))
- Don't have conflicting redis port with localnet ([#4415](https://github.com/chainflip-io/chainflip-backend/issues/4415))
- Pool_orders rpc filters empty orders (([PRO-1039](https://linear.app/chainflip/issue/PRO-1039))) ([#4377](https://github.com/chainflip-io/chainflip-backend/issues/4377))
- Await finalisation before starting broker ([#4412](https://github.com/chainflip-io/chainflip-backend/issues/4412))
- Bump spec version command only bumps when necessary ([#4422](https://github.com/chainflip-io/chainflip-backend/issues/4422))
- Restore correct restriction on redemption expiry (([PRO-1072](https://linear.app/chainflip/issue/PRO-1072)))
- RUSTSEC-2024-0006 ([#4439](https://github.com/chainflip-io/chainflip-backend/issues/4439))
- Filter incompatible blocks (([PRO-1108](https://linear.app/chainflip/issue/PRO-1108))) ([#4432](https://github.com/chainflip-io/chainflip-backend/issues/4432))
- Use custom subxt config + nextAccountIndex ([#4440](https://github.com/chainflip-io/chainflip-backend/issues/4440))
- :bug: fixed storage version ([#4447](https://github.com/chainflip-io/chainflip-backend/issues/4447))
- Const UNFINALIZED = false; ([#4452](https://github.com/chainflip-io/chainflip-backend/issues/4452))
- Use 127.0.0.1 instead of localhost ([#4457](https://github.com/chainflip-io/chainflip-backend/issues/4457))
- Issues with merge ([#4466](https://github.com/chainflip-io/chainflip-backend/issues/4466))
- Spelling of AssetConversionError::UnsupportedAsset ([#4474](https://github.com/chainflip-io/chainflip-backend/issues/4474))
- Force egress success for benchmarks ([#4480](https://github.com/chainflip-io/chainflip-backend/issues/4480))

### Refactor

- Code cleaniness ([#4389](https://github.com/chainflip-io/chainflip-backend/issues/4389))
- Save data to redis [([WEB-761](https://linear.app/chainflip/issue/WEB-761))] ([#4399](https://github.com/chainflip-io/chainflip-backend/issues/4399))
- Improve panic behaviour ([#4391](https://github.com/chainflip-io/chainflip-backend/issues/4391))
- Give structure [([WEB-761](https://linear.app/chainflip/issue/WEB-761))] ([#4402](https://github.com/chainflip-io/chainflip-backend/issues/4402))
- Configurable expiry times [([WEB-761](https://linear.app/chainflip/issue/WEB-761))] ([#4406](https://github.com/chainflip-io/chainflip-backend/issues/4406))
- Use yargs for all try_runtime_command options ([#4423](https://github.com/chainflip-io/chainflip-backend/issues/4423))
- Remove unnecessary fields ([#4425](https://github.com/chainflip-io/chainflip-backend/issues/4425))

### Documentation

- Correct env vars ([#4416](https://github.com/chainflip-io/chainflip-backend/issues/4416))

### Testing

- Cfe event encoding ([#4429](https://github.com/chainflip-io/chainflip-backend/issues/4429))
- Latest_then adapter testing ([#4322](https://github.com/chainflip-io/chainflip-backend/issues/4322))
- Polkadot runtime update bouncer test ([#4286](https://github.com/chainflip-io/chainflip-backend/issues/4286))
- Ensure DepositIgnored(NotEnoughToPayFees) event is emitted ([#4460](https://github.com/chainflip-io/chainflip-backend/issues/4460))

## [1.1.5] - 2024-01-02

### Fixes

- Ensure all nodes consistently witness Bitcoin deposits ([#4374](https://github.com/chainflip-io/chainflip-backend/issues/4374))

## [1.1.4] - 2023-12-21

### Features

- More accurate btc fees ([#4367](https://github.com/chainflip-io/chainflip-backend/issues/4367))

## [1.1.3] - 2023-12-19

### Fixes

- Remove pre-witnessing functionality ([#4359](https://github.com/chainflip-io/chainflip-backend/issues/4359))

## [1.1.1] - 2023-12-13

### Features

- Track btc fees on success ([#4334](https://github.com/chainflip-io/chainflip-backend/issues/4334))
- Shave fees on ingress ([#4335](https://github.com/chainflip-io/chainflip-backend/issues/4335))

### Fixes

- CFE Witnessing, use parent block metadata when decoding events ([#4331](https://github.com/chainflip-io/chainflip-backend/issues/4331))
- Sweeping before withdrawal ([#4337](https://github.com/chainflip-io/chainflip-backend/issues/4337))

### Testing

- Latest_then adapter testing ([#4322](https://github.com/chainflip-io/chainflip-backend/issues/4322))

## [1.1.0] - 2023-12-07

### Features

- Handle failed vault transfers ([#4304](https://github.com/chainflip-io/chainflip-backend/issues/4304))
- Rpc to get list of supported assets. ([#4222](https://github.com/chainflip-io/chainflip-backend/issues/4222))
- Try-runtime loop ([#4267](https://github.com/chainflip-io/chainflip-backend/issues/4267))
- Original order size and accumulative fees ([#4211](https://github.com/chainflip-io/chainflip-backend/issues/4211))
- Store witness safety margins on SC ([#4260](https://github.com/chainflip-io/chainflip-backend/issues/4260))
- Simulate order book RPC ([#4269](https://github.com/chainflip-io/chainflip-backend/issues/4269))
- Upgrade_network command using prebuilt binaries ([#4280](https://github.com/chainflip-io/chainflip-backend/issues/4280))
- Try runtime in upgrade tool ([#4282](https://github.com/chainflip-io/chainflip-backend/issues/4282))
- Re-sign failed CCMs ([#4277](https://github.com/chainflip-io/chainflip-backend/issues/4277))
- ([PRO-932](https://linear.app/chainflip/issue/PRO-932)): add fee info to cf_pool_orders tpc ([#4295](https://github.com/chainflip-io/chainflip-backend/issues/4295))
- Add max swap amounts to swapping env ([#4306](https://github.com/chainflip-io/chainflip-backend/issues/4306))
- Broadcast barrier ([#4207](https://github.com/chainflip-io/chainflip-backend/issues/4207))
- Add redeeming to LP API ([#4292](https://github.com/chainflip-io/chainflip-backend/issues/4292))
- Try-runtime build to CI ([#4293](https://github.com/chainflip-io/chainflip-backend/issues/4293))
- New Lp Interfaces ([#4313](https://github.com/chainflip-io/chainflip-backend/issues/4313))
- Lp_subscribe_order_fills ([#4319](https://github.com/chainflip-io/chainflip-backend/issues/4319))

### Fixes

- Correlate new and old broadcast ids [([WEB-575](https://linear.app/chainflip/issue/WEB-575))] ([#4221](https://github.com/chainflip-io/chainflip-backend/issues/4221))
- Build sisyphos with production profile ([#4327](https://github.com/chainflip-io/chainflip-backend/issues/4327))
- Substract broker fee from swap ([#4226](https://github.com/chainflip-io/chainflip-backend/issues/4226))
- Reduce permissions of backend token ([#4265](https://github.com/chainflip-io/chainflip-backend/issues/4265))
- No dup chain tracking submissions for reorgs on unsafe stream ([#4268](https://github.com/chainflip-io/chainflip-backend/issues/4268))
- Disable spec version check for try-runtime ([#4272](https://github.com/chainflip-io/chainflip-backend/issues/4272))
- Set_fees ([#4255](https://github.com/chainflip-io/chainflip-backend/issues/4255))
- Add missing migration hook ([#4275](https://github.com/chainflip-io/chainflip-backend/issues/4275))
- Use current MAB for bond ([#4279](https://github.com/chainflip-io/chainflip-backend/issues/4279))
- Typos ([#4283](https://github.com/chainflip-io/chainflip-backend/issues/4283))
- Make restricted address storage optional ([#4285](https://github.com/chainflip-io/chainflip-backend/issues/4285))
- Bump openssl as per cargo audit ([#4289](https://github.com/chainflip-io/chainflip-backend/issues/4289))
- Correct amm migration ([#4288](https://github.com/chainflip-io/chainflip-backend/issues/4288))
- Don't remove awaiting broadcast before retry ([#4291](https://github.com/chainflip-io/chainflip-backend/issues/4291))
- Lp logs in localnet ([#4297](https://github.com/chainflip-io/chainflip-backend/issues/4297))
- Ignore extra btc vouts ([#4296](https://github.com/chainflip-io/chainflip-backend/issues/4296))
- Transaction already in chain reported as success ([#4300](https://github.com/chainflip-io/chainflip-backend/issues/4300))
- Allow deposits to different addresses in the same tx ([#4299](https://github.com/chainflip-io/chainflip-backend/issues/4299))
- Don't block unfinalised dot source when can't find events ([#4301](https://github.com/chainflip-io/chainflip-backend/issues/4301))
- Benchmark ([#4308](https://github.com/chainflip-io/chainflip-backend/issues/4308))
- Update release version on runtime upgrade ([#4281](https://github.com/chainflip-io/chainflip-backend/issues/4281))
- CLI redeem amount rounding error ([#4303](https://github.com/chainflip-io/chainflip-backend/issues/4303))
- Current release version bumped checks ([#4311](https://github.com/chainflip-io/chainflip-backend/issues/4311))
- Threshold sig migrations ([#4312](https://github.com/chainflip-io/chainflip-backend/issues/4312))
- Add migration for PendingRequestInstructions ([#4316](https://github.com/chainflip-io/chainflip-backend/issues/4316))
- Broker endpoint as env var ([#4317](https://github.com/chainflip-io/chainflip-backend/issues/4317))

### Refactor

- Keyless eth rpc client ([#4256](https://github.com/chainflip-io/chainflip-backend/issues/4256))
- Remove generic from AssetPair types ([#4290](https://github.com/chainflip-io/chainflip-backend/issues/4290))

## [1.0.3] - 2023-12-07

### Fixes

- Use current MAB to set bond ([#4276](https://github.com/chainflip-io/chainflip-backend/issues/4276))

## [1.0.2] - 2023-11-21

### Features

- Add MAB to current auction state ([#4253](https://github.com/chainflip-io/chainflip-backend/issues/4253))
- Add SECURITY.md file ([#4263](https://github.com/chainflip-io/chainflip-backend/issues/4263))
- Get new block streams from scc after creation ([#4217](https://github.com/chainflip-io/chainflip-backend/issues/4217))
- Prewitnessing uses unfinalised sc stream ([#4220](https://github.com/chainflip-io/chainflip-backend/issues/4220))
- Improve Dot Existential Deposit Test ([#4195](https://github.com/chainflip-io/chainflip-backend/issues/4195))
- Dynamic min authority count ([#4224](https://github.com/chainflip-io/chainflip-backend/issues/4224))
- User friendly error on asset parse failure ([#4229](https://github.com/chainflip-io/chainflip-backend/issues/4229))
- CLI generate keys outputs peer id ([#4241](https://github.com/chainflip-io/chainflip-backend/issues/4241))
- Maximum Swap amount ([#4238](https://github.com/chainflip-io/chainflip-backend/issues/4238))

### Fixes

- All lp api return NumberOrHex ([#4247](https://github.com/chainflip-io/chainflip-backend/issues/4247))
- Revert restricted balances ([#4237](https://github.com/chainflip-io/chainflip-backend/issues/4237))
- Add missing spans in multisig logs ([#4239](https://github.com/chainflip-io/chainflip-backend/issues/4239))
- Remove bound addresses on account deletion ([#4244](https://github.com/chainflip-io/chainflip-backend/issues/4244))
- Remove existential deposit ([#4243](https://github.com/chainflip-io/chainflip-backend/issues/4243))
- Egress id race condition ([#4235](https://github.com/chainflip-io/chainflip-backend/issues/4235))
- Remove unwrap when getting tx receipt ([#4231](https://github.com/chainflip-io/chainflip-backend/issues/4231))
- Protect against double witnessing after safe mode ([#4254](https://github.com/chainflip-io/chainflip-backend/issues/4254))
- Runtime upgrade utils and migrations ([#4258](https://github.com/chainflip-io/chainflip-backend/issues/4258))

### Documentation

- Deposit channel lifecycle ([#4261](https://github.com/chainflip-io/chainflip-backend/issues/4261))

### Refactor

- Replace latest_finalized_hash with latest_finalized_header ([#4206](https://github.com/chainflip-io/chainflip-backend/issues/4206))
- Use btc rpc client for mempool tracker ([#4227](https://github.com/chainflip-io/chainflip-backend/issues/4227))
- Shared source inside chunked_by adapters ([#4232](https://github.com/chainflip-io/chainflip-backend/issues/4232))

## [1.0.0] - 2023-11-03

### Features

- Don't include dust btc amounts on rotation ([#4063](https://github.com/chainflip-io/chainflip-backend/issues/4063))
- Set pool fees ([#4050](https://github.com/chainflip-io/chainflip-backend/issues/4050))
- Ensure correct process termination in ingress/egress tracker ([#4101](https://github.com/chainflip-io/chainflip-backend/issues/4101))
- Ingress-egress tracking for DOT ([#4121](https://github.com/chainflip-io/chainflip-backend/issues/4121))
- Btc ingress egress tracking ([#4133](https://github.com/chainflip-io/chainflip-backend/issues/4133))
- Wait for registration before starting p2p ([#4160](https://github.com/chainflip-io/chainflip-backend/issues/4160))
- Add dry run CLI and use it in register_account_role ([#3992](https://github.com/chainflip-io/chainflip-backend/issues/3992))
- Shorter protocol id ([#3906](https://github.com/chainflip-io/chainflip-backend/issues/3906))
- New lp interface ([#3886](https://github.com/chainflip-io/chainflip-backend/issues/3886))
- More forgiving dot address parsing ([#3938](https://github.com/chainflip-io/chainflip-backend/issues/3938))
- ([PRO-474](https://linear.app/chainflip/issue/PRO-474)) broadcast safe mode ([#3902](https://github.com/chainflip-io/chainflip-backend/issues/3902))
- Backup RPC ([#3951](https://github.com/chainflip-io/chainflip-backend/issues/3951))
- Governance-pre-authorised-calls ([#3964](https://github.com/chainflip-io/chainflip-backend/issues/3964))
- Threshold signing with specific fixed key ([#3979](https://github.com/chainflip-io/chainflip-backend/issues/3979))
- Add new archive node service file ([#3937](https://github.com/chainflip-io/chainflip-backend/issues/3937))
- Qualify nodes by minimum cfe version ([#4003](https://github.com/chainflip-io/chainflip-backend/issues/4003))
- Update substrate dependency ([#3994](https://github.com/chainflip-io/chainflip-backend/issues/3994)) ([#4004](https://github.com/chainflip-io/chainflip-backend/issues/4004))
- Calculate ccm gas limit ([#3935](https://github.com/chainflip-io/chainflip-backend/issues/3935))
- [([PRO-823](https://linear.app/chainflip/issue/PRO-823))] bind-nodes-executor-to-address ([#3987](https://github.com/chainflip-io/chainflip-backend/issues/3987))
- Witnesser dispatch call filter ([#4001](https://github.com/chainflip-io/chainflip-backend/issues/4001))
- Subcribe_price and depth rpc ([#3978](https://github.com/chainflip-io/chainflip-backend/issues/3978))
- Speedy scc (([PRO-777](https://linear.app/chainflip/issue/PRO-777)) ([PRO-593](https://linear.app/chainflip/issue/PRO-593))) ([#3986](https://github.com/chainflip-io/chainflip-backend/issues/3986))
- Add initiated_at block number for egresses ([#4046](https://github.com/chainflip-io/chainflip-backend/issues/4046))
- Simple pre-witnessing ([#4056](https://github.com/chainflip-io/chainflip-backend/issues/4056))
- Size limit for CCM ([#4015](https://github.com/chainflip-io/chainflip-backend/issues/4015))
- Add WS subscription for prewitnessed swaps ([#4065](https://github.com/chainflip-io/chainflip-backend/issues/4065))
- Added logging server port setting ([#4076](https://github.com/chainflip-io/chainflip-backend/issues/4076))
- Add account roles and LP info to custom RPC ([#4089](https://github.com/chainflip-io/chainflip-backend/issues/4089))
- Add external expiry block to event [([WEB-496](https://linear.app/chainflip/issue/WEB-496))] ([#4097](https://github.com/chainflip-io/chainflip-backend/issues/4097))
- Add websocket eth subscription to deposit tracker ([#4081](https://github.com/chainflip-io/chainflip-backend/issues/4081))
- Catch dot port missing early ([#4082](https://github.com/chainflip-io/chainflip-backend/issues/4082))
- Add expiry block to liquidity channel event ([#4111](https://github.com/chainflip-io/chainflip-backend/issues/4111))
- Use snake case for lp api method names ([#4108](https://github.com/chainflip-io/chainflip-backend/issues/4108))
- Add restricted balances to AccountInfoV2 ([#4048](https://github.com/chainflip-io/chainflip-backend/issues/4048))
- Add flip balance to account info ([#4119](https://github.com/chainflip-io/chainflip-backend/issues/4119))
- Bouncer command for submitting runtime upgrades ([#4122](https://github.com/chainflip-io/chainflip-backend/issues/4122))
- Changelog config file. ([#4095](https://github.com/chainflip-io/chainflip-backend/issues/4095))
- Account_info_v2 APY ([#4112](https://github.com/chainflip-io/chainflip-backend/issues/4112))
- Required changes for multi engine release ([#4123](https://github.com/chainflip-io/chainflip-backend/issues/4123))
- Bouncer, auto bump spec version for runtime upgrades ([#4143](https://github.com/chainflip-io/chainflip-backend/issues/4143))
- Add ingress-egress documentation ([#4140](https://github.com/chainflip-io/chainflip-backend/issues/4140))
- Auto sweep earnings and accurate free balance rpc (([PRO-856](https://linear.app/chainflip/issue/PRO-856))) ([#4145](https://github.com/chainflip-io/chainflip-backend/issues/4145))
- Nested polkadot fetch ([#4006](https://github.com/chainflip-io/chainflip-backend/issues/4006))
- Verify transaction metadata ([#4078](https://github.com/chainflip-io/chainflip-backend/issues/4078))(([PRO-819](https://linear.app/chainflip/issue/PRO-819)))
- Automate compatible CFE upgrades ([#4149](https://github.com/chainflip-io/chainflip-backend/issues/4149))
- Restricted address should override bound restrictions ([#4159](https://github.com/chainflip-io/chainflip-backend/issues/4159))
- Improve environment RPC ([#4154](https://github.com/chainflip-io/chainflip-backend/issues/4154))
- Replace NumberOrHex ([#4163](https://github.com/chainflip-io/chainflip-backend/issues/4163))
- 3-node localnet ([#4086](https://github.com/chainflip-io/chainflip-backend/issues/4086))
- Update slashing values for mainnet ([#4148](https://github.com/chainflip-io/chainflip-backend/issues/4148))
- Optimistic polkadot rotation ([#4182](https://github.com/chainflip-io/chainflip-backend/issues/4182))
- Implement dry-run ([#4155](https://github.com/chainflip-io/chainflip-backend/issues/4155))
- P2p stale connections ([#4189](https://github.com/chainflip-io/chainflip-backend/issues/4189))

### Fixes

- Correct Select Median Implementation ([#3934](https://github.com/chainflip-io/chainflip-backend/issues/3934))
- Ensure existing p2p connection is removed before reconnecting ([#4045](https://github.com/chainflip-io/chainflip-backend/issues/4045))
- Limit ZMQ Buffer Size for Outgoing Messages ([#4051](https://github.com/chainflip-io/chainflip-backend/issues/4051))
- Correctly handle peer updates while waiting to reconnect ([#4052](https://github.com/chainflip-io/chainflip-backend/issues/4052))
- Correct rotation transitions on failure ([#3875](https://github.com/chainflip-io/chainflip-backend/issues/3875))
- Start ARB network and increase polkadot rpc connection limit 🐛🚀 ([#3897](https://github.com/chainflip-io/chainflip-backend/issues/3897))
- Index and hash log ([#3898](https://github.com/chainflip-io/chainflip-backend/issues/3898))
- Strictly monotonic ([#3899](https://github.com/chainflip-io/chainflip-backend/issues/3899))
- Dot decode xt ([#3904](https://github.com/chainflip-io/chainflip-backend/issues/3904))
- Is_qualified should be called for all checks ([#3910](https://github.com/chainflip-io/chainflip-backend/issues/3910))
- Broadcast success should be witnessable after a rotation ([#3921](https://github.com/chainflip-io/chainflip-backend/issues/3921))
- Log error when we try to transfer _more_ than we have fetched ([#3930](https://github.com/chainflip-io/chainflip-backend/issues/3930))
- Independent witnessing startup ([#3913](https://github.com/chainflip-io/chainflip-backend/issues/3913))
- Only burn flip if non zero ([#3932](https://github.com/chainflip-io/chainflip-backend/issues/3932))
- Duplicate logging ([#3939](https://github.com/chainflip-io/chainflip-backend/issues/3939))
- Update substrate ref to use Kademlia fix ([#3941](https://github.com/chainflip-io/chainflip-backend/issues/3941))
- Tweak cli generate-keys output ([#3943](https://github.com/chainflip-io/chainflip-backend/issues/3943))
- CanonicalAssetPair encoding issue ([#3958](https://github.com/chainflip-io/chainflip-backend/issues/3958))
- Prefer finalize_signed_extrinsic in engine ([#3956](https://github.com/chainflip-io/chainflip-backend/issues/3956))
- Scale encoding skip phantom data ([#3967](https://github.com/chainflip-io/chainflip-backend/issues/3967))
- Set limit order to zero ([#3971](https://github.com/chainflip-io/chainflip-backend/issues/3971))
- Clear failed broadcasters after abort ([#3972](https://github.com/chainflip-io/chainflip-backend/issues/3972))
- Submit eip1559 transactions ([#3973](https://github.com/chainflip-io/chainflip-backend/issues/3973))
- Release build ([#3975](https://github.com/chainflip-io/chainflip-backend/issues/3975))
- Fund-redeem test ([#3982](https://github.com/chainflip-io/chainflip-backend/issues/3982))
- Set network fee to 10bps ([#4010](https://github.com/chainflip-io/chainflip-backend/issues/4010))
- Use stderr for cli messages ([#4022](https://github.com/chainflip-io/chainflip-backend/issues/4022))
- Update cfe version record even if Idle ([#4002](https://github.com/chainflip-io/chainflip-backend/issues/4002))
- Use saturating sub while calculating change amount ([#4026](https://github.com/chainflip-io/chainflip-backend/issues/4026))
- Deposit channel expiry ([#3998](https://github.com/chainflip-io/chainflip-backend/issues/3998))
- Polkadot nonce issue ([#4054](https://github.com/chainflip-io/chainflip-backend/issues/4054))
- Warn -> info ([#4060](https://github.com/chainflip-io/chainflip-backend/issues/4060))
- Loop_select conditions (([PRO-587](https://linear.app/chainflip/issue/PRO-587))) ([#4061](https://github.com/chainflip-io/chainflip-backend/issues/4061))
- Take settings backup only if migration required ([#4077](https://github.com/chainflip-io/chainflip-backend/issues/4077))
- Use percentage for eth fee history ([#4071](https://github.com/chainflip-io/chainflip-backend/issues/4071))
- Delete auction phase check for redeem cli command ([#4090](https://github.com/chainflip-io/chainflip-backend/issues/4090))
- Stop LPs without refund addresses for both assets from creating orders in a pool (([PRO-896](https://linear.app/chainflip/issue/PRO-896))) ([#4099](https://github.com/chainflip-io/chainflip-backend/issues/4099))
- Stale error handling for unsigned extrinsics (([PRO-804](https://linear.app/chainflip/issue/PRO-804))) ([#4100](https://github.com/chainflip-io/chainflip-backend/issues/4100))
- Don't abort broadcast if signers are unavailable ([#4104](https://github.com/chainflip-io/chainflip-backend/issues/4104))
- Don't egress empty all_batch calls ([#4102](https://github.com/chainflip-io/chainflip-backend/issues/4102))
- DOT swap output less than existential deposit ([#4062](https://github.com/chainflip-io/chainflip-backend/issues/4062))
- Account_info rpc address conversion ([#4144](https://github.com/chainflip-io/chainflip-backend/issues/4144))
- Add .rpc for consistency in engine settings ([#4158](https://github.com/chainflip-io/chainflip-backend/issues/4158))
- Use sc client to synchronise cfe upgrade ([#4157](https://github.com/chainflip-io/chainflip-backend/issues/4157))
- Don't ignore valid deposits when another one fails ([#4165](https://github.com/chainflip-io/chainflip-backend/issues/4165))
- Sweep broke lp returned events ([#4176](https://github.com/chainflip-io/chainflip-backend/issues/4176))
- Use `ubuntu:22.04` for docker containers 🐛 ([#4188](https://github.com/chainflip-io/chainflip-backend/issues/4188))
- Handle relative path to db ([#4164](https://github.com/chainflip-io/chainflip-backend/issues/4164))
- Change panic to bail on LP and Broker API's ([#4190](https://github.com/chainflip-io/chainflip-backend/issues/4190))

### Documentation

- Metadata fetching ([#3900](https://github.com/chainflip-io/chainflip-backend/issues/3900))
- Update funding readme with redemption restrictions ([#3914](https://github.com/chainflip-io/chainflip-backend/issues/3914))
- Amm and pools pallet ([#4005](https://github.com/chainflip-io/chainflip-backend/issues/4005))

## [0.10.0] - 2023-10-18

### Features

- Backup RPC
  Operators can now configure a backup rpc provider for the engine.
- Qualify nodes by minimum cfe version
  Operators that have not upgraded their Engines can now be excluded from Keygen ceremonies.
- Calculate ccm gas limit
  Cross chain messages now set the correct gas limit on egress.
- Executor address binding
  Accounts can now be irreversibly bound to a specific Redemption Executor.
- Witnesser dispatch call filter
  Enables selective witnessing during safe mode.
- Subcribe_price and depth rpc
  Adds AMM price and depth rpc subscriptions.
- Speedy SCC
  Extrinsic submissions via the apis no longer wait for finality.
- Add initiated_at block number for egresses
  Egress event now contains the block number at which it occurred.
- Size limit for CCM
  Limits the size of cross-chain messages.
- Required changes for multi engine release
  Adds configuration for running two Engines in parallel.

### Fixes

- Ensure existing p2p connection is removed before reconnecting
- Correctly handle peer updates while waiting to reconnect
- Clear failed broadcasters after abort
- Use stderr for cli messages
- Update cfe version record even if Idle
- State Chain client drives runtime upgrade activation
