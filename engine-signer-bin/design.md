# Design

## State

What the signer needs to know:

- AccoundId of the validator for which it signs
- It's own signing and encryption private keys
- A database with past and current vault shares
- Statechain node ws_endpoint (possibly multiple)
- engine IP address (connection goes through wireguard)

Additional stuff:

- Prometheus settings (target IP and port)
- Healthcheck settings (target IP and port)

## Interface between engine and signer

Capabilities:

- Send and receive ceremony messages
- Proving ownership of my signer p2p key(s), also possibly signing a challenge with it
- Submitting my currently running version
- Submit the following extrinsics:
  - report_keygen_outcome
  - report_key_handover_outcome
  - signature_success
  - report_signature_failed
  - heartbeat

## Future questions

- How do validators migrate to this system?
- How do new validators join or old exit the set?

## Small details

- The signer should know its own version and git hash it was built from.
- We might want to make the signer ensure that it's set up in a safe way:
  - either separate users on same machine
  - or separate machines connected via wireguard with appropriate configuration
