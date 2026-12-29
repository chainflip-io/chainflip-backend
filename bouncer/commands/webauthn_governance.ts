#!/usr/bin/env -S pnpm tsx
// Localnet harness for approving governance proposals with a FIDO security key (PRO-3134).
//
// Serves a page at http://localhost:8765 (open it as `localhost`, not 127.0.0.1: the WebAuthn
// relying party id is `localhost`). The page only runs the WebAuthn ceremonies; this process
// talks to the chain. Steps, in order:
//
//   1. Configure: governance sets the relying party id and the Yubico FIDO issuing CAs.
//   2. Register: the key's attestation is submitted by a sponsor (`//WEBAUTHN_SPONSOR`, funded on
//      first use), because the key's account has no native key and doesn't exist yet.
//   3. Join governance: membership becomes {Snow White, key} with threshold 2.
//   4. Propose (Snow White), then approve with the key. The approval is `webAuthn.dispatchAs`,
//      submitted as a general (v5) transaction at extension version 0 that nobody signs: the
//      runtime authorises it with the key's assertion.
//   5. Restore: proposes membership {Snow White} / threshold 1, which the key then approves.
//
// Steps 1-3 rely on Snow White's proposals executing immediately, so run them on a fresh localnet
// with Snow White as the only governance member.
//
// polkadot.js can't build general transactions, so they are encoded here (the layout is pinned by
// `wire_layout_matches_hand_encoding` in `cf-integration-tests`) and submitted over raw JSON-RPC.
// Their hash can't identify them either: the extensions aren't signed, so anyone can change it.
// Approval is detected from the `Dispatched` event instead.
//
// Usage: ./commands/webauthn_governance.ts [port]

import type { EventRecord } from '@polkadot/types/interfaces';
import { createServer, IncomingMessage, ServerResponse } from 'node:http';
import { readFileSync } from 'node:fs';
import {
  compactToU8a,
  hexToU8a,
  stringToU8a,
  u8aConcat,
  u8aToHex,
  u8aToString,
} from '@polkadot/util';
import { blake2AsU8a } from 'polkadot/util-crypto';
import type { SubmittableExtrinsic } from '@polkadot/api/types';
import { createStateChainKeypair, waitForExt } from 'shared/utils';
import { snowWhite } from 'shared/cf_governance';
import { fundFlip } from 'shared/fund_flip';
import { getChainflipPolkadotApi } from 'shared/utils/substrate';
import { newChainflipIO } from 'shared/utils/chainflip_io';
import { globalLogger as logger } from 'shared/utils/logger';

const PORT = Number(process.argv[2] ?? 8765);
const RP_ID = 'localhost';
const NODE_HTTP = (process.env.CF_NODE_ENDPOINT ?? 'ws://127.0.0.1:9944').replace(/^ws/, 'http');

/** v5 extrinsic format, general transaction. */
const GENERAL_EXTRINSIC_V5 = 0b0100_0101;
/** Must match `REGISTRATION_DOMAIN` and `DISPATCH_DOMAIN` in `pallet-cf-webauthn`. */
const REGISTRATION_DOMAIN = 'chainflip/webauthn-register';
const DISPATCH_DOMAIN = 'chainflip/webauthn-dispatch';
/** Blocks for which a signed approval stays valid. */
const VALIDITY = 50;

const TRUST_ANCHORS = [
  'yubico-fido-attestation-a-1.der',
  'yubico-fido-attestation-b-1.der',
  'yubico-fido-attestation-b2-1.der',
  'yubico-fido-ca-2.der',
  'yubico-fido-ca-1.der',
].map((file) =>
  u8aToHex(
    readFileSync(new URL(`../../state-chain/webauthn/fixtures/yubico/${file}`, import.meta.url)),
  ),
);

const sponsor = createStateChainKeypair('//WEBAUTHN_SPONSOR');

await using api = await getChainflipPolkadotApi();

type Pending = {
  accountId: `0x${string}`;
  nonce: number;
  validUntil: number;
  call: Uint8Array;
  proposalId: number;
};
const pending = new Map<string, Pending>();

async function rpc(method: string, params: unknown[]): Promise<unknown> {
  const response = await fetch(NODE_HTTP, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }),
  });
  const { result, error } = (await response.json()) as { result?: unknown; error?: unknown };
  if (error) throw new Error(`${method}: ${JSON.stringify(error)}`);
  return result;
}

async function state() {
  const rpId = u8aToString((await api.query.webAuthn.relyingPartyId()).toU8a(true));
  const credentials = (await api.query.webAuthn.credentials.entries()).map(([key, value]) => ({
    accountId: u8aToHex(key.args[0].toU8a()),
    ...(value.toJSON() as { credentialId: string; aaguid: string }),
  }));
  const lastProposalId = (await api.query.governance.proposalIdCounter()).toJSON() as number;
  return {
    rpId,
    credentials,
    governance: (await api.query.governance.members()).toJSON(),
    snowWhite: u8aToHex(snowWhite.publicKey),
    sponsor: u8aToHex(sponsor.publicKey),
    lastProposalId,
  };
}

function registrationChallenge(): Uint8Array {
  const domain = stringToU8a(REGISTRATION_DOMAIN);
  return blake2AsU8a(
    u8aConcat(compactToU8a(domain.length), domain, api.genesisHash.toU8a(), sponsor.publicKey),
  );
}

async function signAndWait(signer: typeof snowWhite, tx: SubmittableExtrinsic<'promise'>) {
  const { promise, waiter } = waitForExt(api, logger, 'InBlock');
  const unsub = await tx.signAndSend(signer, { nonce: -1 }, waiter);
  const result = await promise;
  unsub();
  return result;
}

async function register(attestationObject: string, clientDataJson: string) {
  // `register_credential` isn't fee-waived, and the sponsor has no genesis balance.
  const { providers } = (await api.query.system.account(sponsor.address)).toJSON() as {
    providers: number;
  };
  if (providers === 0) {
    await fundFlip(await newChainflipIO(logger, []), sponsor.address, '10');
  }
  const result = await signAndWait(
    sponsor,
    api.tx.webAuthn.registerCredential(attestationObject, u8aToHex(stringToU8a(clientDataJson))),
  );
  const registered = result.events.find(({ event }) =>
    api.events.webAuthn.CredentialRegistered.is(event),
  );
  if (!registered) throw new Error('No CredentialRegistered event');
  return { accountId: u8aToHex(registered.event.data[0].toU8a()) };
}

/** Proposes as Snow White and reads the id from the proposal's own events. */
async function proposeAsSnowWhite(call: SubmittableExtrinsic<'promise'>) {
  const result = await signAndWait(
    snowWhite,
    api.tx.governance.proposeGovernanceExtrinsic(call, 0 /* ExecutionMode::Automatic */),
  );
  const proposed = result.events.find(({ event }) => api.events.governance.Proposed.is(event));
  if (!proposed) throw new Error('No Proposed event');
  return { proposalId: Number(proposed.event.data[0].toString()) };
}

/** A `SimpleGroup` council of individuals. */
const council = (threshold: number, members: string[]) =>
  api.tx.governance.setCouncil({
    SimpleGroup: { threshold, members: members.map((id) => ({ Individual: { id } })) },
  });

async function joinGovernance(accountId: string) {
  return proposeAsSnowWhite(council(2, [snowWhite.address, accountId]));
}

async function propose(kind: 'remark' | 'restore') {
  return proposeAsSnowWhite(
    kind === 'restore'
      ? council(1, [snowWhite.address])
      : api.tx.system.remark(u8aToHex(stringToU8a(`webauthn ${Date.now()}`))),
  );
}

const scaleBytes = (bytes: Uint8Array) => u8aConcat(compactToU8a(bytes.length), bytes);
const u32 = (value: number) => api.createType('u32', value).toU8a();

/** `pallet_cf_webauthn::Pallet::dispatch_challenge`. */
async function prepare(accountId: `0x${string}`, proposalId: number) {
  const { nonce } = (await api.query.system.account(accountId)).toJSON() as { nonce: number };
  const validUntil = (await api.rpc.chain.getHeader()).number.toNumber() + VALIDITY;
  const call = api.tx.governance.approve(proposalId).method.toU8a();
  const challenge = blake2AsU8a(
    u8aConcat(
      scaleBytes(stringToU8a(DISPATCH_DOMAIN)),
      api.genesisHash.toU8a(),
      u32(api.runtimeVersion.specVersion.toNumber()),
      hexToU8a(accountId),
      u32(nonce),
      u32(validUntil),
      call,
    ),
  );
  pending.set(u8aToHex(challenge), { accountId, nonce, validUntil, call, proposalId });
  return { challenge: u8aToHex(challenge) };
}

async function finalizedNumber(): Promise<number> {
  return (await api.rpc.chain.getHeader(await api.rpc.chain.getFinalizedHead())).number.toNumber();
}

async function eventsAt(blockNumber: number) {
  const hash = await api.rpc.chain.getBlockHash(blockNumber);
  return ((await api.query.system.events.at(hash)) as unknown as EventRecord[]).map(
    ({ event }) => event,
  );
}

/**
 * Scans every finalized block after `afterBlock` (finality can jump several blocks) for the
 * key's `Dispatched` event, and reports it with the block's governance events.
 */
async function waitForDispatch(accountId: string, afterBlock: number): Promise<string[]> {
  const deadline = Date.now() + 60_000;
  let next = afterBlock + 1;
  while (Date.now() < deadline) {
    const finalized = await finalizedNumber();
    for (; next <= finalized; next++) {
      const events = await eventsAt(next);
      const dispatched = events.find(
        (event) =>
          api.events.webAuthn.Dispatched.is(event) && u8aToHex(event.data[0].toU8a()) === accountId,
      );
      if (dispatched) {
        const block = next;
        return [dispatched, ...events.filter((event) => event.section === 'governance')].map(
          (event) => `#${block} ${event.section}.${event.method}(${event.data.toString()})`,
        );
      }
    }
    await new Promise((resolve) => {
      setTimeout(resolve, 1000);
    });
  }
  throw new Error(`No Dispatched event for ${accountId} within 60s`);
}

async function submit(
  challenge: string,
  assertion: { authenticatorData: string; clientDataJson: string; signature: string },
) {
  const tx = pending.get(challenge);
  if (!tx) throw new Error(`No pending transaction for challenge ${challenge}`);
  const dispatchAs = api.tx.webAuthn
    .dispatchAs(tx.accountId, tx.nonce, tx.validUntil, u8aToHex(tx.call), {
      authenticatorData: assertion.authenticatorData,
      clientDataJson: u8aToHex(stringToU8a(assertion.clientDataJson)),
      signature: assertion.signature,
    })
    .method.toU8a();
  const body = u8aConcat(
    new Uint8Array([GENERAL_EXTRINSIC_V5, 0]), // extension version 0
    new Uint8Array([0]), // CheckEra: immortal
    compactToU8a(0), // CheckNonce: ignored for authorized transactions
    compactToU8a(0), // ChargeTransactionPayment: no tip
    new Uint8Array([0]), // CheckMetadataHash: disabled
    dispatchAs,
  );
  const extrinsic = u8aToHex(scaleBytes(body));
  logger.info(`Submitting WebAuthn transaction: ${extrinsic}`);
  // The best block, not the finalized one, so that only blocks that can include it are scanned.
  const submittedAfter = (await api.rpc.chain.getHeader()).number.toNumber();
  await rpc('author_submitExtrinsic', [extrinsic]);
  pending.delete(challenge);
  return { proposalId: tx.proposalId, events: await waitForDispatch(tx.accountId, submittedAfter) };
}

const routes: Record<string, (body: Record<string, string>) => Promise<unknown>> = {
  '/api/state': async () => state(),
  '/api/configure': async () =>
    proposeAsSnowWhite(
      api.tx.webAuthn.setRelyingParty(u8aToHex(stringToU8a(RP_ID)), TRUST_ANCHORS),
    ),
  '/api/registration-challenge': async () => ({ challenge: u8aToHex(registrationChallenge()) }),
  '/api/register': async (b) => register(b.attestationObject, b.clientDataJson),
  '/api/join-governance': async (b) => joinGovernance(b.accountId),
  '/api/propose': async (b) => propose(b.kind === 'restore' ? 'restore' : 'remark'),
  '/api/prepare': async (b) => prepare(b.accountId as `0x${string}`, Number(b.proposalId)),
  '/api/submit': async (b) =>
    submit(b.challenge, {
      authenticatorData: b.authenticatorData,
      clientDataJson: b.clientDataJson,
      signature: b.signature,
    }),
};

const PAGE = /* html */ `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>WebAuthn governance (localnet)</title>
<style>
  body { font: 14px/1.5 system-ui, sans-serif; max-width: 760px; margin: 2rem auto; padding: 0 1rem; }
  section { border: 1px solid #ccc; border-radius: 6px; padding: .75rem 1rem; margin: .75rem 0; }
  button { margin: .25rem .5rem .25rem 0; } input { width: 6rem; }
  pre { background: #f4f4f4; padding: .5rem; overflow-x: auto; white-space: pre-wrap; word-break: break-all; }
</style></head><body>
<h1>WebAuthn governance (localnet)</h1>
<section><h2>State</h2><button id="refresh">Refresh</button><pre id="state"></pre></section>
<section><h2>1. Configure relying party</h2><button id="configure">Set RP id + Yubico CAs</button></section>
<section><h2>2. Register a security key</h2><button id="register">Register</button></section>
<section><h2>3. Join governance</h2><button id="join">Members = {Snow White, key}, threshold 2</button></section>
<section><h2>4. Approve a proposal with the key</h2>
  <button id="propose">Propose a remark</button><button id="restore">Propose restoring Snow White as sole member</button><br>
  Proposal id <input id="proposal"> <button id="approve">Approve with key</button></section>
<pre id="log"></pre>
<script>
const $ = (id) => document.getElementById(id);
const log = (msg) => { $('log').textContent = new Date().toLocaleTimeString() + ' ' + msg + '\\n' + $('log').textContent; };
const toHex = (b) => '0x' + [...new Uint8Array(b)].map((x) => x.toString(16).padStart(2, '0')).join('');
const fromHex = (h) => new Uint8Array(h.replace(/^0x/, '').match(/../g).map((x) => parseInt(x, 16)));
let current;

async function api(path, body) {
  const res = await fetch(path, { method: 'POST', body: JSON.stringify(body ?? {}) });
  const json = await res.json();
  if (!res.ok) throw new Error(json.error);
  return json;
}

// WebAuthn returns an ASN.1 DER ECDSA signature; the runtime takes fixed-width r || s.
function derToRaw(der) {
  const b = new Uint8Array(der);
  let i = 2;
  const int = () => {
    if (b[i++] !== 0x02) throw new Error('bad DER');
    const len = b[i++];
    let v = b.slice(i, i + len); i += len;
    while (v.length > 32 && v[0] === 0) v = v.slice(1);
    const out = new Uint8Array(32); out.set(v, 32 - v.length); return out;
  };
  const r = int(), s = int();
  const raw = new Uint8Array(64); raw.set(r); raw.set(s, 32); return raw;
}

async function refresh() {
  current = await api('/api/state');
  $('state').textContent = JSON.stringify(current, null, 2);
  if (!$('proposal').value) $('proposal').value = current.lastProposalId;
}

function credential() {
  const c = current.credentials[current.credentials.length - 1];
  if (!c) throw new Error('No registered credential');
  return c;
}

// One step at a time: a second click would resubmit with the same nonce while the first waits.
const action = (id, fn) => { $(id).onclick = async () => {
  const buttons = [...document.querySelectorAll('button')];
  buttons.forEach((b) => { b.disabled = true; });
  log(id + ': running…');
  try { log(id + ': ' + JSON.stringify(await fn())); } catch (e) { log(id + ' failed: ' + e.message); }
  buttons.forEach((b) => { b.disabled = false; });
  await refresh().catch(() => {});
}; };

action('refresh', async () => 'ok');
action('configure', () => api('/api/configure'));
action('register', async () => {
  const { challenge } = await api('/api/registration-challenge');
  const cred = await navigator.credentials.create({ publicKey: {
    rp: { id: location.hostname, name: 'Chainflip governance (localnet)' },
    user: { id: crypto.getRandomValues(new Uint8Array(16)), name: 'governance', displayName: 'Governance member' },
    challenge: fromHex(challenge),
    pubKeyCredParams: [{ type: 'public-key', alg: -7 }],
    attestation: 'direct',
    authenticatorSelection: { authenticatorAttachment: 'cross-platform', residentKey: 'discouraged', userVerification: 'discouraged' },
  } });
  return api('/api/register', {
    attestationObject: toHex(cred.response.attestationObject),
    clientDataJson: new TextDecoder().decode(cred.response.clientDataJSON),
  });
});
action('join', () => api('/api/join-governance', { accountId: credential().accountId }));
action('propose', async () => { const r = await api('/api/propose', { kind: 'remark' }); $('proposal').value = r.proposalId; return r; });
action('restore', async () => { const r = await api('/api/propose', { kind: 'restore' }); $('proposal').value = r.proposalId; return r; });
action('approve', async () => {
  const c = credential();
  const { challenge } = await api('/api/prepare', { accountId: c.accountId, proposalId: $('proposal').value });
  const assertion = await navigator.credentials.get({ publicKey: {
    challenge: fromHex(challenge),
    rpId: location.hostname,
    allowCredentials: [{ type: 'public-key', id: fromHex(c.credentialId) }],
    userVerification: 'discouraged',
  } });
  return api('/api/submit', {
    challenge,
    authenticatorData: toHex(assertion.response.authenticatorData),
    clientDataJson: new TextDecoder().decode(assertion.response.clientDataJSON),
    signature: toHex(derToRaw(assertion.response.signature)),
  });
});
refresh().catch((e) => log('state failed: ' + e.message));
</script></body></html>`;

async function handle(req: IncomingMessage, res: ServerResponse) {
  if (req.url === '/' || req.url === '/index.html') {
    res.writeHead(200, { 'content-type': 'text/html' }).end(PAGE);
    return;
  }
  const route = req.url ? routes[req.url] : undefined;
  if (!route) {
    res.writeHead(404).end();
    return;
  }
  let raw = '';
  for await (const chunk of req) raw += chunk;
  try {
    const result = await route(raw ? (JSON.parse(raw) as Record<string, string>) : {});
    res.writeHead(200, { 'content-type': 'application/json' }).end(JSON.stringify(result));
  } catch (error) {
    logger.error(error);
    res
      .writeHead(500, { 'content-type': 'application/json' })
      .end(JSON.stringify({ error: String(error) }));
  }
}

createServer((req, res) => {
  handle(req, res).catch((error) => logger.error(error));
}).listen(PORT, 'localhost', () => {
  logger.info(`Open http://localhost:${PORT}`);
});
await new Promise<never>(() => {
  // Serve until interrupted; returning would dispose of the API connection.
});
