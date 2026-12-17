# The claim store's interface, vendored

A claim store is a canister that keeps a connector's latest claim on each payment
channel, so a connector that keeps nothing on disk can be replaced without losing what it
was paid (ADR 0091). The canister's source is not in this repository and this repository
does not depend on it. This folder holds only what the connector's client needs:

- `claim-store.did`: the two methods the connector calls, `save_claim` and `claims`, and
  the types they use. A Candid client may call a subset of a service; the store's other
  methods are not the connector's business. Type and method definitions are the store's,
  unchanged; the comments are reworded.

`crates/connector-claim-store-ic` holds its Rust types to this file: its tests parse it and
check that every type the client encodes or decodes is equal to the file's, and that
values round-trip between the two (`tests/vendored_interface.rs`).

|            |                                                                                                                                               |
| ---------- | --------------------------------------------------------------------------------------------------------------------------------------------- |
| Taken from | the store's interface at upstream commit `be931f3cf52ab4b545d1e5c6d89b15be52ac73be`                                                           |
| Wasm       | none: the store's build is not vendored. The client is tested against an in-process fake of the claim store port and these Candid round-trips |

To take a newer interface, replace the definitions with the store's, update this table and
re-run the crate's tests, in one change.
