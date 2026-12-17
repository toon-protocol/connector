# A node may keep its claims in a claim store, and settles a channel past a cap

**Status:** Accepted (2026-12-17, #1757). **Built** (#1757). Extends
[0005](0005-claims-are-truth-balances-are-a-projection.md) (claims are truth: the journal is
still where a claim is first made durable) and [0074](0074-a-client-may-pay-over-an-x402-batch-settlement-channel.md)
decision 5 (a voucher accepted but not landed protects nothing). Keeps
[0009](0009-one-typed-config-file-no-environment-layer.md) unchanged: the store's key is a file
the config names.

**Scope:** connector architecture and configuration — one opt-in table, `[claim_store]`. Nothing
changes on the wire, in the vectors or in any journal's encoding; the store holds an encoding of its
own (decision 3), which [0090](0090-a-release-that-changes-a-journal-encoding-is-one-way.md)'s rule
covers as it covers a journal's. A client-edge refusal is added (decision 6). See the
[ADR index](README.md).

**Falsifier:** none — the record claims behaviour that is built, not an absence; its tests are the check.

**A node may keep its latest claim on each channel in a claim store: a canister that keeps, for
each channel, the highest claim it was sent, and shows them to anyone. Such a node reads every
claim back before it serves, saves each channel's latest claim as it accepts it, and lands a
channel whenever what it holds above what is landed passes a configured cap, refusing a voucher
that would leave more than the cap and a margin unlanded. A node with a claim store keeps nothing a
replacement needs on its disk, so it refuses at load whatever would.**

## Context

A node that dies before it lands loses every voucher it accepted since: it holds them in its
client-edge journal and nowhere else. A node rented as a disposable machine (a VM that may be
replaced at any time, with an empty disk) cannot rely on that journal surviving. A claim holds no
secret -- its payer signed it and only its payee can redeem it -- so it can be kept somewhere
public, and read back by the machine that replaces this one.

## Decision

1. **`[claim_store]` is opt-in.** It names the IC network (`ic_url`), the store's canister
   (`canister_id`, parsed with its checksum at load), the file holding the key the node calls the
   store as (`key_file`), how long one save may take (`save_deadline_secs`, 1 to 60, default 15),
   and one `[[claim_store.caps]]` row per settlement table: `settlement` (the table's name,
   `eip155.84532`, `solana`, ...), `settle_cap` and `refuse_margin`, both in **that table's**
   token's base units, as an integer or a string of digits. One cap for every network would compare
   6-decimal USDC with 9- or 18-decimal tokens; a table with no row, a row for no table, or two rows
   for one table are refused at load. Absent, nothing changes.
2. **The store's interface is vendored, as the subset the node calls.**
   `vendor/claim-store/claim-store.did` holds `save_claim` and `claims` and the types they use,
   nothing else. The store's source and build are not in this repository, and nothing here
   depends on them: the client is tested against the vendored file and an in-process fake of the
   port (`InMemoryClaimStore`, held to `assert_upholds_the_claim_store_contract`).
3. **What is saved is an encoding of the store's own, versioned.** For each batch-settlement
   channel the node saves its latest accepted claim (nonce, cumulative amount, signature) together
   with the channel's admission presentation -- what restores the channel to its backend -- as a
   JSON object carrying `"version": 1`, bytes in base64 and the amount as a decimal string. It is
   not a journal line: a store outlives any one build, so a journal's encoding
   ([0090](0090-a-release-that-changes-a-journal-encoding-is-one-way.md)) may change without the
   stored claims changing with it. Version 1 is pinned byte for byte by a test; a change to it is
   a new version, and a build that reads a version it does not know refuses to start, naming the
   version it found and the one it reads. As 0090 says of a journal, stored claims are only rolled
   forward. A key with no presentation (a zk allowance's) is no claim a chain lands, and is not
   saved.
4. **The store keeps only higher claims, and the node never sends a lower one.** The node knows
   what the store holds -- from reading it back at boot, and from every answer since -- and does
   not send a claim at or below it. A rolled-back watermark is never written back over a higher
   stored claim.
5. **Read back before serving; save beside the packet path.** `connect` reads every stored claim
   and fails to start if the store cannot be read or holds a claim this build cannot read back.
   It then checks the key: the store's interface has only `save_claim` and `claims`, so when the
   store holds a claim the node sends the first one back unchanged. A store that trusts the key
   answers `NotHigher` and keeps nothing; one that does not answers `NotTrusted`, and the node
   refuses to start, naming its caller principal. An empty store gives nothing to check with, so
   there the first save finds out, and the writer logs it as an error of its own, apart from a
   save that went unanswered. An accepted claim is durable when the journal says so, as before
   ([0005](0005-claims-are-truth-balances-are-a-projection.md)); its save to the store follows
   from a writer task, never on a packet's path, since an update call takes seconds. Only each
   channel's highest unsaved claim is sent, eight at a time; a claim stays queued until the store
   is known to hold it, so a failed save, or a writer that panics mid-pass, loses nothing. The
   writer is supervised: a panic is logged and the writer started again.
6. **The cap and its margin bound what a lost save costs.** One `CapSettler` per network lands a
   channel's latest voucher once it holds more than its `settle_cap` above what is landed. It reads
   only its own record of what is landed, and the chain only for a channel it has no record of or
   whose record says it is over the cap; a channel whose read or landing fails is tried again after
   1, 3, 7, ... passes, up to 60 (a pass is a second). Landing alone bounds nothing while a landing
   lags or keeps failing, so the client edge also asks the settler before it accepts a voucher: one
   that would leave more than `settle_cap + refuse_margin` above what the settler knows is landed
   is refused (`UnlandedOverCeiling`, a temporary `T00`; a peer's voucher is not acknowledged, so
   the payer resends it). A channel the settler has no record of yet counts as nothing landed until
   its first pass reads it, a second later. So a machine that dies loses at most what it accepted
   and had not yet saved, which is never more than the channel holds above what is landed: at most
   `settle_cap + refuse_margin` per channel, whether or not its landings succeed. A settler's
   record can only be low (someone else landed more), which refuses early, never late.
7. **The caller is a machine key, by file.** `key_file` holds a secp256k1 secret (32 raw bytes or
   64 hex). The node calls as the self-authenticating principal of the key's point with y even,
   as a DER `SubjectPublicKeyInfo` with the point uncompressed, negating the secret first if its
   y is odd: the principal a store derives from the key's x alone. The file is put there by
   whatever runs the node, never made by the node; it is a location, as
   [0009](0009-one-typed-config-file-no-environment-layer.md) requires, not an environment
   variable. `connector-signer` reads and holds it (`IcCallerKey::from_key_file`), as it reads
   every key file the config names (`read_secret_key_file`).
8. **A node with a claim store keeps nothing a replacement needs on its disk.** What a node keeps
   beside the client-edge journal -- the outbound-channel journal, the runtime peer and route
   table, a controller's day totals, a zk edge's allowances -- is not saved to the store. Rather
   than save each, `[claim_store]` is refused at load beside what would write them:
   `[operator]` (its writes add peers and routes at runtime, open outbound channels and pay
   clients back on them, and count a controller's spending on disk), `[[pay_channels]]` (an
   outbound channel's signed watermark lives only in its journal) and `[zk_note]`. Its peerings
   and routes therefore come from the config file alone. `state_dir` is still required beside a
   settlement table, as before, and may be the machine's own throwaway disk: with those refused it
   holds only the client-edge journal (and empty outbound and runtime tables), which the store
   mirrors, so a restart on the same disk saves what it holds above the store, and a replacement
   on an empty disk needs none of it.

## Consequences

- A replacement machine with an empty disk and the same store settles what its predecessor was
  paid, and refuses a voucher its predecessor was already paid with.
- A node with a claim store has no operator surface, pays no peer and is no zk edge (decision 8).
  Keeping that state in the store too, so such a node may have them, is a later decision.
- A wrong `[claim_store]` key stops the node at boot when the store holds a claim, and is an error
  in the log at the first save when it holds none.
- Saving every channel's latest claim costs one update call per channel per change, coalesced; at
  most 1,024 channels are kept by the store this was built against.

## Not decided here

- A store reached any other way than as an IC canister.
- Keeping outbound channels, the runtime peer and route table, controller day totals or zk
  allowances in the store, so a `[claim_store]` node may have them.
