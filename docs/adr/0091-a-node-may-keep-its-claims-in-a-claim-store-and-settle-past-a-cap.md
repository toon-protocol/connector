# A node may keep its claims in a claim store, and settles a channel past a cap

**Status:** Accepted (2026-12-17, #1757). **Built** (#1757). Extends
[0005](0005-claims-are-truth-balances-are-a-projection.md) (claims are truth: the journal is
still where a claim is first made durable) and [0074](0074-a-client-may-pay-over-an-x402-batch-settlement-channel.md)
decision 5 (a voucher accepted but not landed protects nothing). Keeps
[0009](0009-one-typed-config-file-no-environment-layer.md) unchanged: the store's key is a file
the config names.

**Scope:** connector architecture and configuration — one opt-in table, `[claim_store]`. Nothing
changes on the wire, in the vectors or in any journal's encoding. See the [ADR index](README.md).

**Falsifier:** none — the record claims behaviour that is built, not an absence; its tests are the check.

**A node may keep its latest claim on each channel in a claim store: a canister that keeps, for
each channel, the highest claim it was sent, and shows them to anyone. Such a node reads every
claim back before it serves, saves each channel's latest claim as it accepts it, and lands a
channel whenever what it holds above what is landed passes a configured cap.**

## Context

A node that dies before it lands loses every voucher it accepted since: it holds them in its
client-edge journal and nowhere else. A node rented as a disposable machine (a VM that may be
replaced at any time, with an empty disk) cannot rely on that journal surviving. A claim holds no
secret -- its payer signed it and only its payee can redeem it -- so it can be kept somewhere
public, and read back by the machine that replaces this one.

## Decision

1. **`[claim_store]` is opt-in.** It names the IC network (`ic_url`), the store's canister
   (`canister_id`), the file holding the key the node calls the store as (`key_file`), and the
   settle cap (`settle_cap`, in the channel's token's base units). Absent, nothing changes.
2. **The store's interface is vendored, as the subset the node calls.**
   `vendor/claim-store/claim-store.did` holds `save_claim` and `claims` and the types they use,
   nothing else. The store's source and build are not in this repository, and nothing here
   depends on them: the client is tested against the vendored file and an in-process fake of the
   port (`InMemoryClaimStore`, held to `assert_upholds_the_claim_store_contract`).
3. **What is saved is the journal, not a new format.** For each batch-settlement channel the node
   saves its latest `inbound_claim_accepted` line together with the channel's
   `batch_channel_admitted` line -- the presentation that restores the channel to its backend --
   as the claim's bytes. A node on an empty disk replays them exactly as it replays its own
   journal. A key with no presentation (a zk allowance's) is no claim a chain lands, and is not
   saved.
4. **The store keeps only higher claims, and the node never sends a lower one.** The node knows
   what the store holds -- from reading it back at boot, and from every answer since -- and does
   not send a claim at or below it. A rolled-back watermark is never written back over a higher
   stored claim.
5. **Read back before serving; save beside the packet path.** `connect` reads every stored claim
   and fails to start if the store cannot be read or holds a claim this build cannot read back.
   An accepted claim is durable when the journal says so, as before
   ([0005](0005-claims-are-truth-balances-are-a-projection.md)); its save to the store follows
   from a writer task, never on a packet's path, since an update call takes seconds. Only each
   channel's highest unsaved claim is sent; a failed save is retried.
6. **The cap bounds what a lost save costs.** One `CapSettler` per network lands a channel's
   latest voucher once it holds more than `settle_cap` above what is landed. It reads only its own
   record of what is landed, and the chain only for a channel it has no record of or whose record
   says it is over the cap. A machine that dies loses at most what it accepted and had not yet
   saved, which is never more than the channel holds above what is landed: at most the cap, plus
   the one packet that crossed it.
7. **The caller is a machine key, by file.** `key_file` holds a secp256k1 secret (32 raw bytes or
   64 hex). The node calls as the self-authenticating principal of the key's point with y even,
   as a DER `SubjectPublicKeyInfo` with the point uncompressed, negating the secret first if its
   y is odd: the principal a store derives from the key's x alone. The file is put there by
   whatever runs the node, never made by the node; it is a location, as
   [0009](0009-one-typed-config-file-no-environment-layer.md) requires, not an environment
   variable. `connector-signer` holds it (`IcCallerKey`), as it holds every key.

## Consequences

- A replacement machine with an empty disk and the same store settles what its predecessor was
  paid, and refuses a voucher its predecessor was already paid with.
- What a node keeps on disk beside the client-edge journal -- the outbound-channel journal, the
  runtime peer and route table -- is not saved to the store. A node that must be replaceable with
  an empty disk takes its peerings and pay channels from its config file only.
- Saving every channel's latest claim costs one update call per channel per change, coalesced; at
  most 1,024 channels are kept by the store this was built against.

## Not decided here

- A store reached any other way than as an IC canister.
- Whether a node with `[claim_store]` should refuse `state_dir`, or keep its outbound channels in
  the store too.
