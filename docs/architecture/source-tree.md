# Source tree

The map of this repository: what each directory is, what it is for, and — for the
directories that are not the connector — why it is here at all.

The connector is the Cargo workspace under `crates/`, built as the `connector` binary.
Nothing else in this repository is the connector. The npm-workspace layout this page once
described (`packages/connector`, `packages/shared`, `tools/send-packet`) went with the
TypeScript prototype — [ADR 0017](../adr/0017-the-typescript-connector-is-a-prototype.md).

## Top level

```
connector/
  crates/          the connector — twenty-five crates producing the `connector` binary
  packages/        not the connector: devnet tooling (the faucet)
  tools/           scripts: CI guards, chain helpers, the RFC vendoring script
  local/           the shipped image run against real containerised chains
  infra/           the devnet boxes and local chain provisioning
  deploy/          the image and the deployment recipe
  docs/            ADRs, protocol specs, operator runbooks, vendored RFCs, deployment records
  vectors/         wire-vectors.json, the normative cross-repo contract (ADR 0021)
  vendor/          interfaces of services the connector calls but does not build: the
                   claim store's Candid subset (ADR 0091)
  Cargo.toml       the workspace manifest — crates/* alone (issue #1386 removed the one
                   packages/ member, packages/solana-program)
```

## `crates/` — the connector

Layered, and the layering is enforced by which crate may depend on which
([ADR 0001](../adr/0001-rust-workspace-library-first.md)). Nothing below depends on anything
above it. Two of those constraints are load-bearing and are asserted by the crates' own
dependency lists rather than by convention:

- **`connector-domain` is pure.** No async, no I/O, no clock, no keys. Everything in it is
  property-testable without a filesystem or a runtime, and that is why the packet rules,
  the claim rules and the balance projection live there rather than beside the code that
  performs the I/O.
- **`connector-signer` is the only crate that touches key material.** No other crate in the
  workspace holds a key or performs a signing operation; anything that needs to sign takes
  a `&dyn Signer`. Key material is referenced by location, never by value
  ([ADR 0009](../adr/0009-one-typed-config-file-no-environment-layer.md),
  [ADR 0012](../adr/0012-a-signer-and-a-treasury-not-a-wallet.md)) — `connector-config`
  validates that a `SecretLocation` exists and never reads its contents.

```
connector-domain                 pure logic: no async, no I/O, no clock, no keys
  ├─ packet.rs, oer.rs           ILPv4 packets (RFC-0027) and their canonical OER
  │                               encoding (RFC-0030, ADR 0023)
  ├─ address.rs, route.rs        ILP address validation (RFC-0015); longest-prefix selection
  ├─ fee.rs                      flat per-packet fee arithmetic (ADR 0010), and the
  │                               converting forward and its inverse (ADR 0071)
  ├─ rate.rs, rate_table.rs      a rate as a rational over base units, and the table a
  │                               forward reads it from under three guards (ADR 0071)
  ├─ price.rs                    what a terminated route charges for one packet: a
  │                               schedule over payload length, flat when its slope
  │                               is zero (ADR 0065)
  ├─ condition.rs                condition / fulfilment / expiry rules
  ├─ claim.rs, client_claim.rs   nonce, watermark and value rules (ADR 0004, ADR 0005),
  │                               and a voucher's amount-only watermark (ADR 0074)
  ├─ projection.rs               balances folded from journal entries (ADR 0005)
  ├─ envelope.rs                 the request/response envelope a terminated packet
  │                               carries to and from the app (ADR 0018)
  ├─ x402.rs                     the `payment-required` greeting's wire shape and its reader
  ├─ node.rs                     the node self-description (ADR 0050)
  └─ identity.rs                 client-edge sender identity resolution

connector-signer                 the only crate that touches key material
  ├─ signer.rs, local.rs, kms.rs the `Signer` port and its backends
  ├─ ed25519_signer.rs           the Solana counterpart port, deliberately not folded in
  ├─ ic_caller.rs                a machine key as a claim store's IC caller: the even-y
  │                               point's principal, ECDSA over SHA-256 (ADR 0091)
  ├─ key_file.rs                 reads every key file a config names: 32 raw bytes or 64 hex
  ├─ giftwrap.rs                 seal/open, and the derived fulfilment (ADR 0018, ADR 0019)
  ├─ claim_signature.rs          EIP-712 and Ed25519 balance-proof verification
  │                               (ADR 0024, ADR 0053)
  ├─ voucher_scheme.rs           one chain's voucher in one module: wire spelling,
  │                               signature, channel id, verification and the
  │                               claim-state challenge (spec #1685); EVM's is evm.rs,
  │                               Solana's solana.rs
  ├─ voucher_signature.rs        x402 batch-settlement voucher digests and signature rules
  │                               (ADR 0074), reached through the voucher schemes
  ├─ claim_state_challenge.rs    "prove you hold this channel", moving no value
  ├─ nip59.rs                    the wrapped-claim transport-privacy envelope
  ├─ zk_state.rs                 a zk edge's Mina state key: read, held, and used only
  │                               to sign successor states (ADR 0080)
  └─ contract.rs                 the `Signer` contract suite

connector-config                 one typed TOML file and every refuse-to-start error
                                  (ADR 0009); a removed key is parsed in order to be
                                  refused by name, never silently ignored

connector-claim-store-ic         the claim store as an IC canister (ADR 0091): the
                                  `ClaimStore` port over the subset of the store's Candid
                                  interface vendored at vendor/claim-store/, called as the
                                  `IcCallerKey`. The only crate that speaks to a canister

connector-chain-rpc              the HTTP transport every settlement table's RPC clients
                                  share (ADR 0073): the timeouts, the 403/429 retries, and
                                  the optional pinned circuit through `socks_proxy`. Holds
                                  no key and knows no channel

connector-proxied-client         the one cached `reqwest` client through `socks_proxy`
                                  (ADR 0070): rebuilt, re-resolving the proxy's host, when
                                  the proxy cannot be reached. The only place a SOCKS
                                  `reqwest::Proxy` is built for a long-lived client

connector-settlement             the chain-agnostic settlement port + its contract suite
  ├─ port.rs, contract.rs        the port, and the one suite every backend is run against
  ├─ in_memory.rs                the fake — the first implementation to pass that suite
  ├─ watch_interval.rs           how often both chains' batch watchers pass: the node's
                                  published minimum delay over 90, clamped to
                                  10 s..=15 min (#1531)
  └─ batch/                      a second port for x402 batch-settlement channels, in
                                  two halves (ADR 0074 decision 9, ADR 0075 decision 2).
                                  Receiving: admit, read collateral and lifecycle, land a
                                  voucher. Paying: open toward a receiver's published
                                  terms, top up, sign a voucher, withdraw, read outbound
                                  state. Its own port.rs, a contract.rs suite per half,
                                  and in_memory.rs, a fake chain several nodes share,
                                  each implementing both halves; held.rs: where the
                                  watchers read the latest voucher; and cap.rs, the
                                  `CapSettler` that lands a channel past the settle cap
                                  (ADR 0091). The EVM backend implements both halves;
                                  Solana's paying half is #1375
connector-settlement-evm         real EVM backend: the batch-settlement port over x402's
                                  x402BatchSettlement, the one contract every EVM channel
                                  lives in (ADR 0075); holds no local channel state, every
                                  method reads the chain fresh. TOON's own
                                  `EvmSettlementBackend` over `TokenNetwork`, its
                                  channel-id derivation and its ABI are deleted (ADR 0075
                                  decision 12, #1385)
  ├─ batch_settlement.rs         the batch-settlement port's receiving half over x402's
  │                               x402BatchSettlement (ADR 0074): admits a presented
  │                               ChannelConfig, `claim`s from the settlement key.
  │                               contracts/x402/ holds its ABI and the pinned bytecode
  │                               the tests place on anvil, with PROVENANCE.md
  ├─ batch_payer.rs              its paying half (ADR 0075 decision 3): opens with
  │                               payerAuthorizer == payer, deposits through the ERC-3009
  │                               or Permit2 collector, signs vouchers with the settlement
  │                               key, withdraws
  └─ batch_watch.rs              its watcher and sweep (ADR 0074 decision 5): claims at
                                  once on a WithdrawInitiated, and periodically claims
                                  every channel in one `claim`, then `settle`s
connector-settlement-xrpl        XRPL settlement (spec #1596, ADR 0087)
  ├─ batch.rs                    the receiving half of the batch-settlement port on the
  │                               ledger's own `PayChannel`: admission, the channel's state,
  │                               and landing a voucher with a destination
  │                               `PaymentChannelClaim`, judged from its metadata. A node
  │                               binds one per `[settlement.xrpl.<id>]` table at boot
  │                               (`connector-cli`'s `build_xrpl_batch_settlement`, #1614)
  ├─ pay.rs                      the paying half: opens at most once (a signed
  │                               `PaymentChannelCreate` journaled and resubmitted), funds,
  │                               exits with `tfClose`, one sequence allocator per account,
  │                               a named shortfall before any spend
  ├─ watch.rs                    `XrplBatchWatcher` (ADR 0087 decision 8): answers a payer's
  │                               exit by landing the latest held voucher with `tfClose`, or
  │                               closing with `tfClose` alone; the runtime spawns one per table
  ├─ tx.rs                       the transactions this node signs, in canonical binary,
  │                               with the settlement key: a destination's claim, a
  │                               source's create, fund and close
  └─ test_support.rs             `Xrpld`, a stand-alone `xrpld` in a container, pinned by
                                  digest, one per test (ADR 0084)
connector-settlement-solana      real Solana backend, speaking solana-foundation's
                                  payment-channels wire directly (ADR 0075). TOON's own
                                  program, which this crate's wire bound to before that
                                  record, left the repository outright in #1386
  ├─ batch/                      the batch-settlement port on solana-foundation's
  │                               payment-channels (ADR 0074): admission, settle and
  │                               settle_and_seal, that program's own wire, and the
  │                               sponsor that co-signs a client's `open` (sponsor.rs);
  │                               sweep.rs is its watcher, which rediscovers every
  │                               sponsored channel and seals, distributes and reclaims it;
  │                               pay.rs is the paying half (ADR 0075): an `open` posted
  │                               to the counterparty's sponsor endpoint, `top_up`,
  │                               vouchers signed by the settlement key, `request_close`
  │                               then `distribute`
  └─ fixtures/payment_channels.so  that program's mainnet-beta binary, which tier-3
     fixtures/p_token.so          tests load into genesis at its canonical id; and
                                  mainnet-beta's Token program (p-token), loaded at
                                  the SPL Token id so `distribute`'s `Batch` runs

connector-rate-source            the chain-agnostic rate-source port + its contract suite
                                  (ADR 0071): what reading a token's price off a market
                                  means, with no chain, venue or RPC in it
  ├─ port.rs, contract.rs        the port, and the one suite every reader is run against
  └─ in_memory.rs                the fake — the first implementation to pass that suite
connector-rate-source-evm        the first real reader: Uniswap-v3-compatible `observe()`
                                  TWAPs over an EVM RPC endpoint, TWAP-only and over a
                                  pool the operator named. Holds no key, sends no
                                  transaction, and is no part of any settlement path

connector-runtime                the packet plane and its ports
  ├─ connector.rs                Connector — routing, delivery, fees, rejects
  ├─ peer_transport.rs           the peer transport port (ADR 0027's seam)
  ├─ app_client.rs               the port to the payment-oblivious app behind a
  │                               terminated route
  ├─ claim.rs, journal.rs        ClaimBook, exposure and the durable journal (ADR 0005)
  ├─ claim_store.rs              the claim store port, its fake and contract suite, and
  │                               `ClaimStoreJournal`: the client edge's journal saving each
  │                               channel's latest claim to a claim store (ADR 0091)
  ├─ route.rs, peer_route_store.rs  leased routes (memory-only, TTL) and the durable
  │                               runtime-mutable peer/route table
  ├─ peering.rs, self_description.rs  establishing a peering from a URL (ADR 0058) by
  │                               reading the other node's self-description (ADR 0050)
  ├─ peerings.rs                 `Peerings`: how a peering comes to exist. One admit
  │                               (rules, then hop, signer binding, carriage, table row,
  │                               store; undone on failure) and one remove; owns the hops,
  │                               bindings, runtime table, registrar, caps and fees
  ├─ batch_channels.rs           the x402 channels this node pays on, journaled (ADR 0075)
  ├─ settlement_network.rs       every network this node settles on, one collection
  │                               keyed by CAIP-2 network, and the handle a chain's
  │                               binding implements (spec #1684)
  ├─ outbound_voucher.rs         a voucher or peer-role challenge on this node's own
  │                               x402 channel, and the next hop's claim-state asked
  │                               where it stands (ADR 0075 decisions 5 and 6)
  ├─ attribution.rs              what a terminating connector tells the app about the
  │                               payment (ADR 0040)
  ├─ rate_table.rs, rate_poller.rs  the handle a converting forward reads its rate off,
  │                               and the background poller that refreshes it — the
  │                               packet path does no I/O for a rate (ADR 0071)
  ├─ clock.rs                    the clock as an injected port, so expiry is tested by
  │                               advancing rather than sleeping
  └─ metrics.rs, operator_view.rs   ADR 0014's metrics; ADR 0008's read models

connector-btp                    the BTP frame codec and session framing (RFC-0023),
                                  transport- and role-neutral; depends on no other
                                  connector crate and knows nothing of claims, routes,
                                  prices or refusals
connector-peer-auth              role-by-authentication: peer or client, decided from a
                                  verified voucher (or zero-value claim-state challenge)
                                  whose signer is bound to a peering, and nothing else;
                                  a `toon-channel` claim never decides it (ADR 0075,
                                  #1380). Two states, no `Unknown` (ADR 0027's stop-ship
                                  invariant; ADR 0060 deleted the shared secret that used
                                  to decide it)
connector-peer-btp               the BTP peer carriage: dial/accept a peering over wss://
connector-peer-http              the ILP-over-HTTP peer carriage: dial/accept over https://

connector-client-edge            axum Router, mountable rather than a server:
                                  POST /ilp, GET /ilp (the self-description, ADR 0050),
                                  GET /ilp/btp, POST /ilp/probe, GET /ilp/identity,
                                  GET /ilp/routes/price, POST /ilp/claim-state.
                                  claim_gate/verification.rs is the one "find the
                                  channel, then verify" the claim gate, the peer
                                  voucher check and POST /ilp/claim-state share
                                  (spec #1685)
connector-operator               axum Router: bearer-gated reads, RFC 9421-signed writes
                                  (ADR 0008), each accepted signature retained as its
                                  write's audit record; GET /dashboard, the operator
                                  dashboard embedded from dashboard.html (ADR 0066)
connector-cli                    config → connect (dials chains, reads keys, opens
                                  journals) → assemble (one journal replay, the
                                  connector built complete, watchers, merged routers)
                                  → bound listeners, plus the `send` verb (spec #1689);
                                  the binary itself branches on nothing. Mounts POST /ilp/batch-settlement/solana/open,
                                  the public Solana sponsor endpoint (ADR 0074). Its
                                  settlement_networks.rs binds each chain's backend as a
                                  settlement network, one per table (spec #1684)
connector-bin                    bin/connector, bin/stub-app — and the workspace's
                                  cross-cutting integration tests (see below)
connector-vectors                bin/generate-vectors → vectors/wire-vectors.json
connector-zk-note                the connector's zk-note boundary (ADR 0080 decision 12):
                                  re-exports toon-protocol/zk_toon's `zk-note` and
                                  `zk-evidence`, pinned by one commit, which define every
                                  derivation, the request proof's public inputs and the
                                  evidence file's bytes; keeps the allowance claim's and
                                  close's session-key signatures, the unsigned successor
                                  composed from zk_toon's charge, anchor and state message
                                  (the state key that signs it is connector-signer's), tier
                                  validation, and the strict reading of a request proof.
                                  tests/zk_toon_parity.rs replays zk_toon's vectors. Pure: no
                                  I/O, no clock, no connector crate
connector-zk-note-mina           the zk edge's Mina vault adapter (ADR 0080 decision 15):
                                  the `ZkNoteVault` that reads a vault's account from a daemon
                                  and its actions from an archive node (checked against the
                                  account's action state, recomputed in Rust), and verifies
                                  request proofs under the key the binary carries. Every
                                  operation is a read; tests run the port's contract suite
                                  over zk_toon's recorded vault, served by real HTTP
connector-zk-verifier            verifies o1js ZkProgram (Pickles, side-loaded) proofs under a
                                  verification key (ADR 0080 decision 15): the verifier subset
                                  of toon-protocol/mina-rust vendored as source, Apache-2.0
                                  (see its NOTICE), maintained by the connector. `Verifier::new`
                                  builds the index once, `Verifier::verify` is sync and
                                  CPU-bound. No I/O, no network, no HTTP, TLS or async runtime
```

### Test layout

There is no separate test tree for unit tests. Following Rust convention:

- **Unit tests** live in a `#[cfg(test)] mod tests` at the bottom of the module they test.
  `proptest` properties live beside them.
- **Contract suites** — the one place a port's behaviour is defined — live with the port and
  are run against every implementation, fake and real
  ([ADR 0007](../adr/0007-testing-doctrine-fakes-yes-mocks-no.md)).
  `connector-settlement`'s `assert_upholds_the_contract` is the model.
- **Integration tests** are their own binaries under `crates/<crate>/tests/`. Several drive a
  real chain, spawning a disposable `anvil` or `solana-test-validator` per test rather than
  dialling a container. They skip when the binary is absent locally but **panic** when `CI`
  is set, so the gate cannot go green without one.
- **Repository-wide assertions** live in `crates/connector-bin/tests/`, because they are
  properties of committed files rather than of a library: the devnet and `local/` configs
  load through the real `Config::load`; the production skeleton stays inert
  (`production_skeleton_is_inert.rs`); a vendored RFC body is unmodified
  (`vendored_rfcs_are_unmodified.rs`); the release pipeline holds its shape
  (`fleet_release_gate.rs`).
- **Vectors** are generated, not written: `crates/connector-vectors` emits
  `vectors/wire-vectors.json`, and `crates/connector-vectors/tests/vectors_up_to_date.rs`
  fails the gate if the committed file is stale.

## What is not the connector

### `packages/`

| Directory | What it is                                      |
| --------- | ----------------------------------------------- |
| `faucet`  | Devnet token faucet service (plain JavaScript). |

**TOON's contracts and Solana program are not in this repository either, any more.**
`contracts` held the Solidity `TokenNetwork`, `TokenNetworkRegistry` and `RollingSwapChannel`
TOON's `EvmSettlementBackend` used to bind to, with the repository's only git submodules
(OpenZeppelin, forge-std) and a separate `forge test` job. `solana-program` held the
`payment-channel` crate, a Cargo workspace member excluded from the workspace test gate, with its
own `cargo test-sbf` job and a build-reproducibility job. Neither has been part of the connector's
settlement path since [ADR 0075](../adr/0075-every-channel-is-an-x402-channel-a-peering-is-two-of-them.md)
(#1385), and both — with the CI jobs and `make` targets that built them — left the repository
outright in #1386. The contracts and program stay on chain; their deployment records moved to
[`docs/deployments/`](../deployments/).

**Mina is not a settlement chain here, and nothing here proves.**
[ADR 0002](../adr/0002-drop-mina-from-the-rust-connector.md) dropped it as a settlement chain —
the zkApp's methods need proof generation through o1js, which exists only in JavaScript, and a
Node sidecar beside the binary was refused — and
[ADR 0065](../adr/0065-mina-leaves-the-repository.md) then deleted the zkApp, the browser faucet
dApp and the Mina tooling that record had left standing. The npm workspaces have no Mina
package. What remains of the old Mina support is the connector refusing a `mina` claim by name,
which is wire behaviour. The Mina-derived crates, `connector-zk-note`, `connector-zk-note-mina` and
`connector-zk-verifier`, are [ADR 0080](../adr/0080-a-client-may-pay-from-a-zk-note.md)'s boundary
over zk_toon's `zk-note`, the adapter that reads a vault, and a vendored verifier from mina-rust —
no o1js, no proving, no sending a transaction, no settlement — and leave both records standing.

### `tools/`

Scripts, none of them part of the binary.

- `ci/check-tracked-secrets.sh` — the tracked-key guard, by filename **and** by content
  (a Solana keypair is a bare 64-byte JSON array and can be called anything).
- `ci/check-noop-merge.sh` — the no-op merge guard: fails a PR whose merge result changes
  zero files (connector#1008). Run by `ci.yml`, feeding `CI Status Summary`; `--self-test`
  checks each verdict.
- `fund-peers/` — devnet peer funding tooling (TypeScript).
- `bench/peer-claim-journal-fsyncs.sh` — a one-off measurement script.
- `vendor-rfc.sh` — re-vendors an Interledger RFC into `docs/rfcs/`
  ([ADR 0062](../adr/0062-an-rfc-is-vendored-verbatim-and-profiled-never-forked.md)).

### Why npm still exists

`packages/faucet` and `tools/fund-peers` are the npm workspaces named in
`package.json`, and they are the only reason npm and `package.json` are still in this
repository. **`npm test` does not test the connector** — it runs those packages' tests, and only the
faucet has any (`node --test`; the one Jest project
went with `packages/mina-zkapp`, [ADR 0065](../adr/0065-mina-leaves-the-repository.md)). The
connector's gate is `cargo test --workspace`.

## `local/` — the shipped image against real chains

One connector image, real containerised chains, a real packet. It is a **separate gate from
`cargo test`**, not a duplicate of it: nothing under `crates/` dials `localhost:8545` or
`localhost:8899`, and starting a chain container before `cargo test` changes nothing. What
`cargo test` structurally cannot check is that **the image** — as uid 10001, with a mounted
`connector.toml`, mounted key files and a real volume at `/app/state` — boots and moves a
packet. That is this, and only this.

| Topology       | Nodes | What it proves                                                                                                                                                                                                                                    |
| -------------- | ----- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `solo/`        | 1     | The image boots on a mounted config with **both** settlement backends live at once, and a real packet reaches the app behind its route.                                                                                                           |
| `two-hop/`     | 2     | Two images peered over ILP-over-HTTP on two x402 channels on anvil. B prices the route it terminates; A covers each crossing with a voucher on its own funded channel.                                                                            |
| `mixed-chain/` | 3     | A↔B on EVM over BTP, B↔C on Solana over ILP-over-HTTP, B holding both backends. One packet crosses two chains and two carriages.                                                                                                                  |
| `dealing/`     | 3     | `mixed-chain`'s shape with the middle node **dealing**: 6-decimal mock USDC in, a 9-decimal mock SPL token out, converted at a declared rate (ADR 0071). The only place a shipped image converts, and the only fixture here that declares a rate. |
| `onion/`       | 2     | Each node reachable only at a hidden-service address a real `anon` sidecar generates, the two on separate docker networks with no route between them. Not on the CI gate.                                                                         |
| `anyone/`      | 1     | The **client edge** over the same overlay: `toon-client` — a different repository's payer — discovering, pricing and paying this node over a circuit. Needs that repository built; not on the CI gate.                                            |

`LOCAL_TOPOLOGY` picks one (`solo` is the default); `make local-verify` runs the cycle and
`.github/workflows/local-topologies.yml` runs the first four — `onion` needs a third-party
anonymity network and is deliberately off that gate (ADR 0070), and `anyone` is run by its own
`run.sh` rather than by `LOCAL_TOPOLOGY` at all. `anon-image/` builds the daemon both of those
run: ghcr publishes none for the release whose hidden-service TLD is `.anyone` (issue #1284). Every
channel here is an x402 channel (ADR 0075). The peered topologies read each payer's channel off
the chain, cross more than once, and then read the payee's own voucher journal, because a
voucher's verdict rides back out of band and never gates the packet — `--expect-fulfill` alone
would go green over a peering carrying traffic for free. `local/README.md` is the long version
and is worth reading before editing anything here. `keys.sh` generates and funds a topology's
keys into the gitignored `local/.keys/`, and has a second stage that establishes every peering
through the running nodes' own signed writes — `POST /peers` on both ends, then
`POST /channels/:id/fund` and `POST /routes/peers` — because only a running node can open its
own channel.

## `infra/` and `deploy/`

`infra/` provisions machines. `linode-relay/` and `linode-store/` describe two of the devnet's
four connector nodes — bootstrap script, nginx and Let's Encrypt, compose overlays and
`connector-rust.toml` — but are fixtures now (ADR 0068): relay and store actually deploy from
their own repositories' `deploy/` bundles (`toon-protocol/relay`, `toon-protocol/store`), and
these directories exist so `devnet_configs_load.rs` keeps booting realistic fleet-shaped configs.
Gas-station and the workload gateway have no such fixture here; they were node-owned from the
start. `linode-faucet/` is where the faucet deploys from, and is not a fixture — it still
deploys from here. `linode/` is a retired chain box that now holds one live artefact,
`endpoints.json`.
`solana/` provisions chain-side state: the deterministic mock USDC mint, treasury funding, the
local validator entrypoint (which loads `payment-channels` and p-token from the pinned fixtures).
`anvil/` seeds the local anvil: x402's contracts at their canonical addresses and Circle's
FiatToken v2.2 as USDC.

`deploy/` is the recipe: `connector-rust/` holds the `Dockerfile`, a commented
`connector.toml` to fill in, and a README walking the key material and the first `up -d`.

Beside it, `deploy/connector-rust/connector.production.toml` looks like the same thing and is
not. Production is a **named and empty tier** —
[ADR 0056](../adr/0056-production-is-a-named-empty-tier.md): no machine, no mainnet contract,
no key, no deploy. Every value in the skeleton is invalid on purpose, and
`crates/connector-bin/tests/production_skeleton_is_inert.rs` fails the build if one is
replaced with something plausible or with a devnet value copied in "to have something valid
there".

## `docs/`

| Directory       | What it is                                                                                                                                                                                                                                                                                                 |
| --------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `guide/`        | The operator's guide, moved out of the README: run a node, put an app behind it, get paid, peer, the local peering lab, the operator surface, operating it.                                                                                                                                                |
| `adr/`          | The numbered decisions, and the tiebreaker for everything else in this repository. `README.md` is the index — grouped by scope, with each record's own `**Status:**` line as the authority for whether it is live. Numbers are permanent and never reused.                                                 |
| `protocol/`     | The wire specs the ADRs are implemented against: `client-edge-spec.md`, `peer-carriage-spec.md`, `operator-spec.md`, `configuration-spec.md`, `packet-flow-spec.md`, `payment-spec.md`, `self-description-spec.md`, `wire-vectors.md`.                                                                     |
| `rfcs/`         | The Interledger RFCs this connector implements — see below.                                                                                                                                                                                                                                                |
| `deployments/`  | Where TOON's contracts and Solana program are deployed — Base Sepolia/mainnet and Solana devnet/mainnet-beta. Moved here from `packages/contracts/deployments/` and `packages/solana-program/deployments/` when those packages left the repository (issue #1386); the contracts and program stay on chain. |
| `operators/`    | Runbooks: box bringup, key rotation, fleet release and health, peer-channel migration, BTP peer bringup, onion-endpoint bringup, the claim-policy rollout, box reconciliation.                                                                                                                             |
| `agents/`       | Conventions for agents working here: the issue tracker, triage labels, how to consume the domain docs.                                                                                                                                                                                                     |
| `architecture/` | This page, plus [`tech-stack.md`](tech-stack.md) (languages, runtimes, pinned versions) and [`coding-standards.md`](coding-standards.md) (what the gate enforces, in the order it enforces it).                                                                                                            |

Loose files under `docs/` are chain-deployment notes and one-off design records
(`evm-deployment.md`, `solana-deployment.md`, `devnet-pricing.md` and similar). They are point-in-time; the ADRs are not.

Nothing under `docs/` describes the retired TypeScript connector any more
([ADR 0017](../adr/0017-the-typescript-connector-is-a-prototype.md)): its admin-API reference,
load-testing guide, cutover runbooks, stories and changelog were deleted, and are in git history.
The two `protocol/*-pre-868.md` files are frozen records of an earlier _Rust_ money model, kept
because the ADRs that replaced it argue against them by name.

### `docs/rfcs/`

Ten Interledger RFCs — 0001, 0015, 0018, 0019, 0023, 0027, 0030, 0032, 0034, 0035 — vendored
verbatim and pinned to a single upstream commit, so the protocol being run is readable without
leaving the repository. Each file is in two halves: a **TOON profile** written by this project,
recording where this connector departs and which ADR governs the departure; then the
Interledger Foundation's text, untouched, below a `<!-- BEGIN VERBATIM UPSTREAM BODY -->`
marker.

**The body is never edited.** An alignment goes in the profile above the marker.
[ADR 0062](../adr/0062-an-rfc-is-vendored-verbatim-and-profiled-never-forked.md) argues why,
each preface records the SHA-256 of its own body, and
`crates/connector-bin/tests/vendored_rfcs_are_unmodified.rs` recomputes it in the workspace
gate. Re-vendoring from a newer upstream is `tools/vendor-rfc.sh`.

The order of authority is `vectors > ADRs > docs/protocol/ specs > a TOON profile > an RFC
body`.

**This directory is CC BY-SA 4.0, not MIT.** The bodies are © the Interledger Foundation and
contributors; the rest of the repository is MIT ([`LICENSE`](../../LICENSE)). The share-alike
term applies to `docs/rfcs/` and adaptations of it, and to nothing in `crates/` — an
implementation of a specification is not a derivative work of the specification.
[`docs/rfcs/README.md`](../rfcs/README.md) carries the pin, the statement of changes and the
list of RFCs deliberately **not** vendored.

## `vectors/`

`wire-vectors.json` is the normative cross-repo contract for the client-edge termination wire
([ADR 0021](../adr/0021-vectors-are-normative-prose-is-not.md)): reproducing these bytes is
what conformance means for `toon-client`, `rig` and `swap`. **Prose is not normative; this
file is.** It is plain JSON so a client SDK can replay it without importing anything from this
repository.

It is generated, never hand-written — each vector is produced by the real implementation and
re-checked against the real validator before being emitted. Regenerate after any change to the
envelope, the gift wrap, the fulfilment derivation or the claim signing scheme:

```bash
cargo run -p connector-vectors --bin generate-vectors
```

`cargo test -p connector-vectors`, part of the workspace gate, fails if the committed file is
stale.
