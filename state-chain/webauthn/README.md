# WebAuthn signing (PRO-3134)

Governance members sign with a FIDO security key (e.g. a YubiKey) through WebAuthn. Hardware is
enforced by verifying the key's `packed` attestation on chain when the credential is registered.
The design and its trade-offs are in the Linear document *Research: widening hardware signing
support*.

| Component | Path | Purpose |
|---|---|---|
| `cf-webauthn` | `state-chain/webauthn` | `no_std` ES256 assertion and `packed` attestation verification |
| `pallet-cf-webauthn` | `state-chain/pallets/cf-webauthn` | Registry of attested credentials, `register_credential`, `dispatch_as` |
| Runtime tests | `state-chain/cf-integration-tests/src/webauthn.rs` | A key-only member approves a governance proposal |
| Localnet harness | `bouncer/commands/webauthn_governance.ts` | Register a real key and approve proposals with it |
| Recording page | `state-chain/webauthn/poc-page` | Re-records the fixtures below |
| Fixtures | `state-chain/webauthn/fixtures` | Real YubiKey recordings, Yubico FIDO issuing CAs (DER) |

## How it fits together

- **Accounts.** A credential's account is `blake2_256("chainflip/webauthn-p256" ‖ compressed P-256
  key)`. Nobody holds a native key for it, so the credential is the only way to act as it.
- **Registration.** `register_credential` is submitted by a sponsor, because the new account has no
  native key and doesn't exist yet. The attestation's challenge commits to the genesis hash and
  the sponsor. The sponsor bumps the account's `sufficients` so the account's nonce persists and
  its fees can be charged.
- **Signing.** `dispatch_as(account_id, nonce, valid_until, call, assertion)` is submitted as a
  general (v5) transaction at extension version 0 that nobody signs. Its `#[pallet::authorize]`
  function checks it before it enters the pool and again in the block: registry and policy
  first, then expiry, nonce and fee payability, and only then the P-256 signature. The challenge
  is `Pallet::dispatch_challenge`: `blake2_256(domain ‖ genesis hash ‖ spec version ‖ account ‖
  nonce ‖ valid_until ‖ call)`. It binds everything itself, because the transaction's extensions
  aren't signed. `dispatch_as` charges the account's fee itself (governance calls by members
  are waived), bumps the nonce, and succeeds even when the inner call fails, so that neither can
  be rolled back and the assertion replayed.
- **Why not a second extension pipeline.** A version-1 pipeline holding a `CheckWebAuthn`
  extension (the PoC's path 2) breaks existing clients and decoders. Once V16 metadata lists a
  second version, subxt 0.42 signs every transaction with the highest version, and dedot and
  polkadot.js use every version's extensions combined, so they all fail to build ordinary
  transactions. Decoders fail on the WebAuthn transactions themselves: the squid indexer halts
  on them, and polkadot.js can't decode their blocks. `dispatch_as` needs only extension version
  0, which V14 to V16 all describe.
- **Decoding.** dedot and polkadot.js decode general transactions at version 0 (polkadot.js
  re-encodes them wrongly, so it computes the wrong hash for them). The squid indexer needs
  general-transaction support, which `chainflip-io/squid-sdk` has to add.
- **Policy.** The relying-party id and the trust anchors (FIDO issuing CAs) are set by governance
  with `set_relying_party`. Until an id is set, registration and signing are refused. Credentials
  that may be synced (backup eligible) are rejected.

## Localnet

1. Start a localnet with Snow White as the only governance member.
2. `cd bouncer && ./commands/webauthn_governance.ts`, then open http://localhost:8765 in Chrome.
   Use `localhost`, not `127.0.0.1`: the relying-party id is `localhost`.
3. Follow the numbered steps on the page. Registration is sponsored by `//WEBAUTHN_SPONSOR`,
   which the harness funds with FLIP on first use.

The localnet indexer must decode general transactions, or it halts at the first block that
contains one.

## Re-recording fixtures

The YubiKey assertion commits to the genesis hash, spec version, nonce and expiry, so it goes
stale when any of them changes. The registration commits only to the genesis hash and sponsor.

1. Print the challenges:
   - `cargo test -p pallet-cf-webauthn print_registration_challenge -- --ignored --nocapture`
   - `cargo test -p cf-integration-tests webauthn::yubikey::print_challenge -- --ignored --nocapture`
2. Update `fixtures/challenges.json` with them.
3. `bun run poc-page/server.ts`, then open http://localhost:8765 in Chrome.
4. Register once (choose *security key*, allow make/model), then sign the assertion challenge.
   Don't re-register: it creates a new key and invalidates the signature.
5. Run `cargo test -p cf-integration-tests webauthn::yubikey -- --ignored`.
