# Connector

The bounded context of a node that forwards packets for payment. Terms only — decisions
live in `docs/adr/`.

**The connector terminates payments the way nginx terminates SSL.** Value arrives wrapped in a
protocol the app never speaks; at the last hop the connector unwraps it, verifies it, and hands the
app ordinary HTTP that was already paid for. Read the rest of this glossary through that sentence.
A **route termination** is where the unwrapping happens, the **app** is the origin server behind
it, and the connector in front is a paid reverse proxy — not a library the app imports, and not a
role of its own beside the two.

## Language

### Forwarding

**Connector**:
A node that accepts a packet, decides where it goes, exchanges value for carrying it, and
hands it on. Never interprets the payload of a packet it forwards — opacity is a property of
carriage, not of the node. At a route termination the same node does interpret it, because
that is what terminating means.
_Avoid_: terminator, connector-as-terminator, gateway

**App**:
The payment-oblivious service a connector delivers to at the end of a route. It settles nothing,
holds no channel and is never told which destination was addressed. It IS told who paid, how much
and on what chain and network — `X-TOON-Payer`/`X-TOON-Amount`/`X-TOON-Chain`/`X-TOON-Network`,
from the client claim the delivering connector verified itself (ADR 0040, ADR 0086) — and told none
of them when that connector
was not the one paid. Either way, whatever arrives at one of its handlers was paid for, under that
handler's one price (ADR 0020) — `X-TOON-Amount` states what this packet was actually charged,
which for a route priced by size is not a figure the app's own route table could have known
(ADR 0065).
_Avoid_: BLS, Business Logic Server, agent runtime, backend

**Handler**:
The app's receiving endpoint, and the unit a price attaches to: one handler, one price. An app
charges differently for different work by exposing a handler for each. One handler needs no second
handler to charge differently by _size_ — that is the price's own slope (ADR 0065).

**Description**:
Operator-written text saying what the work behind a route is. Attaches exactly where a price
attaches — one handler, one description — comes from the connector's own configuration and from
nowhere else, and rides both the greeting and a probe's reject. A menu, not a warranty: whoever
reads one is reading text from a stranger. _(Decided and not yet built — ADR 0044.)_

**Request**:
The operator-declared table naming what a client must send to use a route — protocol, parameters,
whatever the app behind it expects. Written as `[[routes]] request = { ... }`, converted to JSON at
load — or, for a runtime peer route, as a JSON object on `POST /routes/peers` — and published verbatim on that route's self-description entry and on the greeting for that
destination; the connector confirms only that it **is** a table and reads none of its keys. Sourced
by the operator writing it down, never by asking the app — matching the declaration against what the
app actually registered is the app's own repository's problem, not this one's (ADR 0067). Absent,
not empty, on a route that configured none.
_Distinct from_: a route's **description** above — free text about what the work **is**; `request`
is structured and says what to **send**, and building it does not build ADR 0044.

**Packet**:
The unit of forwarding: a destination, an amount, an expiry, and a payload that is opaque to
every hop that carries it. Every packet terminates in either fulfilment or rejection. Its
**semantics are ILPv4's and its encoding is this project's own**, and the two are not
byte-compatible — deliberately, and ratified rather than tolerated
([ADR 0063](docs/adr/0063-the-ilp-packet-is-toons-dialect-not-rfc-0027s.md)). Where the
distinction matters, say which of the two you mean.
_Avoid_: speaks ILPv4 (retired — it names the semantics and implies the bytes; the accurate form
is "ILPv4 semantics, TOON encoding")

**Condition**:
Retired from the wire (issue #1269, ADR 0069). A packet no longer carries one: it was a commitment
minted by the sender, invariant across every hop and distinctive per packet — exactly the shape of
a cross-hop join key, and it paid for nothing a hop was actually charged to check. What survives is
the sender's own end-to-end check, over the fulfilment directly.
_Avoid_: execution condition (as a thing a current packet carries), hashlock

**Fulfilment**:
The proof that a packet was delivered to its intended receiver. It proves delivery; it does not
move value — a packet carries its own claim. At a route termination the terminating connector
derives it from the request's own sealed secret (ADR 0019); no hop upstream checks it any more
(ADR 0069) — only the sender does, against that same derivation.
_Avoid_: receipt, proof of payment, preimage (when the layer is already clear)

**ILP address**:
The name a connector answers to, and the thing a route's prefix matches against. **Self-asserted: a
claim, not a grant.** Nothing allocates one, no registry records one, and no connector is given one
by another — an operator writes down the address their node claims. An address means nothing until
somebody else routes to it, so **reachability is the only registry**, and two nodes claiming the same
address is resolved by whoever declines to carry for one of them. Choosing a name beneath a peer's
address is a courtesy that keeps their table small, never a delegation that binds anyone.
_Avoid_: allocated address, assigned address, address space (as though it were owned)

**Route**:
A mapping from a destination prefix to the next hop that should carry it.

**Path**:
The sequence of hops a packet actually takes from the sender to the route that terminates it —
each hop a **peering** somebody chose, taking its fee and carrying the packet on. A destination is a
prefix; a path is what a sender commits value to, because every hop holds the claim it was handed
and any hop may decline to carry. The exposure on a path is therefore the one packet in flight, and
it is bounded by sizing packets to the path's record — small on a new path, larger on one that has
fulfilled — never by escrow. Two paths to the same prefix are two different things to trust.
_Avoid_: destination (when the path is meant), route (a route is one hop's mapping, not the whole
path)

**Static route**:
A route given to the connector by its configuration. Durable across restarts, and always
beats a leased route for the same prefix.

**Leased route**:
A route pushed in by a controller with a time limit, which lapses unless renewed. Expiry is
the mechanism by which a route to an unreachable peer stops being used.
_Avoid_: learned route, dynamic route

**Runtime route**:
A route or peer written through the operator surface that survives a restart — the third shape
beside static and leased. Durable like a static route, mutable like a leased one, and never able to
take a key the config file owns: a colliding write is refused outright rather than shadowing or
being shadowed.

**Controller**:
Whatever decides the connector's leased routes and peering. Outside the connector by
definition — the connector never learns, announces, or discovers. The line is about **deciding**,
not about fetching: a connector told to reach a counterparty will read that counterparty's
self-description to learn how, exactly as it dials a handler's URL. What it never does is choose
whom to peer with, or find one it was not pointed at.

**Operator**:
The human or organisation that runs a connector. Owns the config file, the identity key and the
operator surface, and is the only party that creates a peering or publishes a route. Distinct from
a **controller**, which is automation an operator points at a connector; and distinct from the
connector itself, which decides nothing the operator did not write down. Some verbs belong to the
operator and not to the process: announcing is one.

**Announcing**:
Pushing facts about yourself into a network unprompted. A connector never does this: deciding to
participate in a discovery network is the controller's business.
_Distinct from_: answering, which a connector does do.

**Answering**:
Telling whoever asks what your own configuration already says — your identity, and what a route of
yours costs. Mechanism, not policy: it decides nothing, and reaches nobody who did not ask. A
sender asks directly and pays through the network, so what it learns by asking is not something an
intermediary can substitute.
_Avoid_: discovery (for this — a connector answers, it does not discover)

**Self-description**:
The one document a connector answers a `GET` on its own URL with: everything a stranger needs to
transact with it, and everything in it true **of that connector** — a fact it either proved against a
chain at startup or was configured with. Its addresses and public endpoints, the key a packet is
sealed to, per chain what opening a channel takes, what its routes cost. Free, unauthenticated,
generated from live configuration when asked, and never a place a write is accepted. It carries
nothing about the software behind the connector, and nothing about who it peers with. Because it
holds every public fact about a counterparty, it is the whole of what one operator must give another
to be peered with.
_Distinct from_: a **greeting**, which is terms for one priced route, in band, to a client that just
tried to use it — and which is a projection of this, so the two cannot disagree.
_Avoid_: manifest, announce, discovery document, node info

**Greeting**:
What a connector answers an unpaid request to a priced route with: that route's terms — what it
costs and what is needed to pay it — instead of the work. This is what makes a connector that sells
safe to be reachable at all, because the unpaid case gets a defined, useful, unpaid answer rather
than free service. Its node facts are a projection of the **self-description**: one source, so a
route's enforced behaviour can never run ahead of what is published about it.
_Avoid_: 402, x402 (those name the carrier, not the thing)

**Route termination**:
The property of a route that ends at this connector, where a packet becomes a delivery to
an app. The point at which a payload stops being opaque: the terminating connector reads the
packet's envelope to know what request to make.

**Payment route**:
A terminated route whose job is to be paid, not to sell work: the payer chooses the amount, at or
above the route's **price**, and everything that arrives is the operator's. It still ends at an
app, the operator's own, which is what learns that the payment arrived. A peer arrival below the
price is refused, and one above it is not.
_Avoid_: tip route (relay's word for the event that names one), raw route, transfer

**Client destination**:
An address that resolves to a live client session rather than to a handler. The connector delivers
to that client and never terminates: it does not open the payload, does not derive a fulfilment,
and takes back the one the client produced or rejects the packet. A destination is never both this
and a route termination — an overlap is a reported configuration error, not a precedence question.

**Envelope**:
What a packet carries: going in, the request a terminating connector is to make of an app — a
method, a target, headers and a body; coming back, that app's response — a status, headers and a
body. One shape, two directions. It is a description of an HTTP message, not an HTTP message:
the app is handed ordinary HTTP, but nothing on the wire is text to be parsed.
_Avoid_: inner request, proxied request, HTTP envelope (when the layer is already clear),
response envelope (as a separate term — the response is an envelope)

**Target**:
The path inside an envelope, naming which of an app's endpoints the request is for. Always resolved
_beneath_ the route's own configured handler path, never in place of it — so a packet can address
more of an app than one entry point, and can never reach a neighbouring route to buy its work at
this route's price.

**Gift wrap**:
The sealing of a packet's payload so that only its intended reader can open it. A sender seals to
the terminating connector's identity, and carries in the wrap the secret that packet's fulfilment
derives from; that connector seals its answer back with the same secret. Because no hop between
them can open either, opacity in carriage is a property of the packet rather than a rule every hop
is trusted to keep. A reject raised short of the termination cannot be sealed — no secret is shared
with the sender — which is what makes a sealed reject proof that the destination itself said no.
The converse does not hold: an **unsealed** reject proves nothing about who refused, because a
termination that never recovered the secret — no identity key, or a wrap it could not open — also
answers in plaintext. Sealed identifies the destination; unsealed identifies nobody.
_Avoid_: encryption (when the layer is already clear), wrapper, seal

**Identity key**:
The key that names a connector to everyone outside it. A sender seals to it, so it is what makes a
packet deliverable at all; and because a fulfilment derives from what it opens, it is load-bearing
for payment and not only for confidentiality. Rotating it invalidates the fulfilment a sender's own
end-to-end check expects for anything already sealed to the old one.

**Packet plane**:
The part of a connector on the path of every packet — routing, claim handling, forwarding.
_Avoid_: data plane, hot path

**Operator surface**:
The part of a connector that runs at human frequency — configuration, inspection,
lifecycle. Never on the path of a packet it did not originate. The exception is the whole of
it: `POST /packets` puts a packet on the path, because originating one is an operator act and
not carriage. What makes that safe is authentication rather than payment — an operator does not
pay their own connector, so the credential is a **write key** and never a **covering claim**.
_Avoid_: control plane, admin

**Dashboard**:
The page the operator surface serves at `/dashboard`: the surface's reads on one screen, and a
form for each write that can be made at runtime, signed in the operator's browser. A client of
the surface that the node happens to ship, with no authority of its own — the bearer token and
the operator key it is fed are the operator's, and the key never leaves the browser.
_Avoid_: admin panel, control panel, console

**Write key**:
A key allowed to make a write on the operator surface. An **operator's** write key may make every
write. A **controller's** write key is restricted: it carries a **scope**, and may carry a
**spending limit** and a **deposit limit**. It is revoked by removing its entry, with no restart.
Any write key may also sign a read, in place of the bearer token.
_Avoid_: admin key, API key, operator token

**Scope**:
The named writes a controller's write key may make. A write outside it is refused before anything
is signed or sent.
_Avoid_: role, permission, capability

**Spending limit**:
The most a controller's write key may send in packets, per packet and per UTC day. It counts every
packet the key originates at its full amount, rejected or not, because originating a packet sends
a claim: it bounds what the key exposed, not what the node lost. One bare figure, counted in the
base units of whatever channel each packet is paid over.
_Avoid_: cap (that is the largest packet a peering carries), budget, allowance, quota

**Deposit limit**:
The most a controller's write key may put into channels, per write and per UTC day, by peering,
opening or funding. Separate from the **spending limit**, because a deposit stays the node's own
money and a packet does not.
_Avoid_: cap, funding limit

### Protocol surfaces

**Peering**:
The configured bilateral relationship between two connectors: a counterparty key, a carriage to
reach it on, a fee, and a cap. Created by an **operator** — in the config file or through the
operator surface — and by nothing else. It cannot be bought, learned, earned or announced into
existence. An operator establishes one by naming the other node's URL, so its **identity is
trust-on-first-use**: whoever that URL answers as is who the peering is with, vouched for by nothing
beyond the operator's own vetting of the URL. Never describe one as pinned, verified or attested.
The fee and the cap are the operator's policy about that counterparty, and are held once by the
peering rather than repeated on each route through it.

**Peer semantics**:
What a peer interaction _means_ — claim exchange, fees, reject codes,
accumulated cost. Both ends are operator-controlled. Says nothing about where the bytes ride:
that is carriage, below.
_Avoid_: peer wire (it named a deleted transport and this layer at once; see ADR 0027)

**Peer carriage**:
Where a peer interaction's bytes ride. There are two, and a connector may expose both: **BTP** and
**ILP-over-HTTP** — the same two the client edge already serves. Selected by the endpoint's
**scheme**, `wss://` and `https://`, which is also why there is no third: a carriage is a protocol,
and an address is not one (ADR 0070). Which carriage a connector exposes, and which it dials for a
given peer, is operator policy, never a protocol constant. Below the transport port there is one pipeline: a PREPARE that arrived
over HTTP is indistinguishable from one that arrived over BTP, and peer behaviour that exists on
one carriage and not the other is a defect rather than a property of the carriage.
_Avoid_: peer wire, peer transport (when the layer is already clear)

**Onion endpoint**:
A published endpoint whose host is a hidden-service address — `.onion` or `.anyone`, the two TLDs
the `anon` daemon has published — the node reachable over an onion-routing network rather than at a
DNS name and an IP. Not a third **peer carriage** and not a transport: the
carriage is still BTP or ILP-over-HTTP, and an onion endpoint is where that carriage's bytes are
_addressed_. Because a v3 onion address **is** the public key the circuit is authenticated to, such
an endpoint carries its own authentication and needs no TLS — the one place the plaintext schemes
select a carriage, and a narrowing of ADR 0004's requirement by satisfying it rather than waiving it.
Hides where a node is reachable, never who it pays: a claim names an on-chain channel and every
operator write is signed under a keyid. Dialed through the one `socks_proxy` a node configures,
selected by the endpoint's host and by nothing else — no per-peer key, no all-outbound mode
([ADR 0070](docs/adr/0070-an-onion-address-is-a-host-not-a-carriage.md), built, amended by #1284).
The one exception is a program calling the exported `send`, which may ask for both of that send's
dials to go through a proxy whatever their host (amended by #1704); the node itself never does.
The word names the **mechanism**, never one TLD: `anon` renamed the suffix it publishes between
releases, both spellings are accepted, and `is_onion_endpoint` is the one place that is decided.
_Avoid_: hidden service, onion transport, third transport, Anyone transport, `.anyone` endpoint —
and note that **transport** is already taken: a route's `transport` is the _client_ transport it
accepts.

**Settlement circuit**:
The circuit a settlement table's RPC rides when that table sets `rpc_via_socks_proxy = true`: the
node's one `socks_proxy`, authenticated with a SOCKS username fixed per network
(`toon-settlement-eip155-<chainId>` for each EVM table, `toon-settlement-solana`), so each network
stays on its own circuit and off the ILP wire's
([ADR 0086](docs/adr/0086-a-node-settles-on-more-than-one-evm-network.md) decision 7). Every client of the table's `rpc_url` rides it (the backend, and on EVM the rate
source), and none ever falls back to a direct dial. It hides the
node's address from the RPC provider; it does not hide the node's keys, its transactions or its
payments, which are on chain either way
([ADR 0073](docs/adr/0073-settlement-rpc-may-ride-the-circuit-once-every-wait-on-it-is-bounded.md)).
_Avoid_: settlement transport, proxied settlement, hidden settlement.

**Interaction**:
The unit a role attaches to: one BTP session, from its websocket upgrade to its close, or one
HTTP request.

**Peer role**:
The authority of one interaction — `peer` or `client`. Decided by a signature, never by which
listener the bytes arrived on and never by a shared secret: an interaction is a `peer` only if it
carries a voucher on a channel bound to that peering, or — for a packet that moves no value — a
claim-state challenge signed by such a channel's voucher signer (ADR 0075). A channel is bound to a
peering when its voucher signer is the key the peer publishes or a `[[peer_channels]]` row names;
a `toon-channel` claim never decides the role (#1380). **The evidence
names its own peering** — a channel belongs to at most one — so nothing has to be asserted alongside
it and nothing weaker is consulted first.
There is no third role, no unroled state, and no fallthrough — anything that is not a proven peer is
a client.
_Avoid_: peer wire, peer session (for the role rather than the connection)

**Client edge**:
The protocol a client speaks to the connector it attaches to. The far end is installed on
machines the operator does not control.
_Avoid_: client API, ingress

**Vector**:
A committed input/output pair — an encoded packet, a wrapped packet, an envelope, a shared secret,
the fulfilment it derives — that every implementation replays as its own suite. Vectors are generated
from the properties, never captured from whatever an implementation happened to emit, and reproducing
them is what conformance means. Prose describing the wire is not normative; these are.
_Avoid_: fixture, golden file, test case (when the cross-repo contract is what is meant)

**Peer wire** _(retired term, [ADR 0027](docs/adr/0027-connectors-peer-over-btp-or-http-and-the-raw-tcp-peer-wire-is-deleted.md), issue #679)_:
One word for three things: a raw-TCP transport, the semantics layer riding on it, and the
direction an arrival came from. The transport was deleted and never carried a production packet;
the other two are **peer carriage** and **peer role** above. Retired rather than renamed, because
each sense needed a different word. Still appears, deliberately, in three places: ADR bodies and
five ADR filenames, which are historical records and do not move; `peer_wire_addr`, which
`connector-config` parses **solely to reject** an old config that still sets it; and
`STORE_PEER_WIRE_BIND` in `infra/`, the same tombstone convention. Deleting either identifier
would let a stale config load with the key silently ignored.

### Value

**Payment channel**:
A one-way agreement, anchored on a chain, by which a payer escrows value for one receiver and
hands it over many times while touching the chain only to open, top up, land and withdraw. Always an
x402 `batch-settlement` channel. **Named by the voucher that pays on it and verified on chain**, not
derived: a pair may hold several. A peering is two, one each way (ADR 0075).
_Avoid_: channel (when ambiguous with a route or a stream)

**Claim**:
A signed statement of a cumulative amount, handed from payer to payee, against something that
holds value for the payee: a payment channel or an **allowance**. Each claim supersedes the last,
so a lost claim costs nothing and a replayed claim gains nothing. A claim on a channel is a
**voucher** ([ADR 0075](docs/adr/0075-every-channel-is-an-x402-channel-a-peering-is-two-of-them.md));
a claim on an allowance is an **allowance claim** (#1511).
Since #1384 a `toon-channel` claim — one with no `scheme`, or `scheme: "toon-channel"`, the scheme
ADR 0075 retires — is refused by name at the client edge and on both peer carriages.
_Avoid_: receipt, payment, balance proof; `toon-channel` (retired, ADR 0075)

**Claim store**:
Where a node keeps its latest **claim** on each channel beside its own journal ([ADR 0091](docs/adr/0091-a-node-may-keep-its-claims-in-a-claim-store-and-settle-past-a-cap.md)):
a canister that keeps, for each channel, the highest claim it was sent, and shows them to anyone. A
node on an empty disk reads them back before it serves. A claim holds no secret, so the store holds none.
_Avoid_: backup, claim database

**Settle cap**:
The most a channel may hold above what is landed on chain before a node with a **claim store** lands
it, set per settlement table in that table's token. With its refuse margin, past which the node takes
no more vouchers on the channel, it bounds what a node that dies before saving a claim can lose.
_Avoid_: cap (alone — the per-packet cap is ADR 0049's)

**Voucher**:
A claim under x402's `batch-settlement` scheme (ADR 0074, ADR 0075) — the only kind of claim on a
payment channel, and the only kind a peer ever sends.
_Avoid_: voucher for an **allowance claim**

**Zk note**:
A deposit in a vault that its owner spends by proving that some unspent note in the vault covers an
amount, without saying which. Bound to one **zk edge**. What proves the spend is the vault's
**proof program**, checked against its verification key.
_Avoid_: shielded balance, private channel; circuit (for the proof program — a circuit is the overlay's)

**Zk edge**:
A connector whose client edge accepts payment from a **zk note**. It learns that a payment was made
and how much, never by whom; it pays every hop beyond it with its own vouchers, as any connector does.

**Allowance**:
A budget a **zk edge** grants against one proof that a zk note covers it: an amount from a published
set of tiers, a session key and an expiry. Opened by one proof, paid down by allowance claims, closed
once, and charged once. Packets within one allowance can be linked to each other; packets across
allowances cannot.
_Avoid_: session (overloaded with the BTP session), credit, tab

**Allowance claim**:
A claim on an **allowance**, signed by its session key. It obeys a voucher's rules — a cumulative
amount strictly above the watermark, an increase that covers the packet's charge — and never exceeds
the allowance's budget.
_Avoid_: session voucher, zk voucher

**Open budget**:
The sum of the budgets of a **zk edge**'s open allowances: what it may have paid downstream on the
strength of proofs before any state advance is charged. Bounded by a cap the operator sets; an
allowance that would exceed it is refused. The one place the risk **exposure** named returns, and
only at a zk edge.
_Avoid_: exposure (retired, ADR 0033), credit line, float

**State advance**:
The zk edge's signature over a zk note's next state once an allowance closes: the note's old balance
less exactly the allowance's charge. It is what lets the payer spend the remainder.
_Avoid_: receipt, refund

**Mutual close**:
A zk note leaving its vault at once, paid to one destination, because the **zk edge** gave a
**clearance**. Without one, the payer can still leave by escape, after the challenge window,
conceding at most one allowance.
_Avoid_: withdrawal (it covers escape too), cash-out

**Clearance**:
The **zk edge**'s signature that lets one state of a zk note leave by **mutual close** to one
destination. A state is spent once: by an allowance or by a clearance, never both. The zk edge
gives one to any payer whose **ownership proof** holds, and refuses only by a named rule.
_Avoid_: co-signature, release, exit signature

**Ownership proof**:
A proof, shown only to the **zk edge**, that the payer owns a zk note's current state. It is what
a clearance is given against. The vault refuses it.

**Subsidised allowance**:
An **allowance** whose charge is paid from the **zk edge**'s **subsidy budget** instead of by the
note that opened it. The note's state still advances, charged nothing.
_Avoid_: holding credit, free allowance, loyalty reward, anonymity mining

**Subsidy budget**:
What a **zk edge** chooses to spend, each **subsidy period**, on paying for subsidised allowances.
It may be zero. It is open while what remains covers the smallest tier, and closed otherwise.
_Avoid_: treasury, rewards pool, incentive fund

**Subsidy period**:
The span of time in which each zk note may claim at most one **subsidised allowance**: whole weeks
counted from the vault's creation, so every note and every zk edge agrees which period it is.
_Avoid_: epoch, round, claim window

**Per-period nullifier**:
The value a subsidised request proof publishes so that one zk note claims at most one subsidised
allowance per **subsidy period**. It cannot be linked to the note, nor to the same note's
per-period nullifiers in other periods.
_Avoid_: nullifier (that spends a state), claim ID

**Sponsor**:
A connector's Solana settlement key, in the seats it takes on a client's x402 `batch-settlement`
channel: fee payer and `rent_payer` of the `payment-channels` `open`, which it co-signs through the
public sponsor endpoint, and the channel's `payee` (ADR 0074 decisions 5 and 9). Always the
receiving operator itself, never a third party — a third-party sponsor could seal the channel before
this node lands its latest **voucher**. It pays the fees and floats the rent, which comes home at
`reclaim`, and only above a published minimum deposit. It controls when a channel closes, never
where the money goes.
_Avoid_: facilitator (x402's relayer, which on Solana would take these seats itself)

**Facilitator**:
x402's relayer: the service that sends a payer's signed EVM deposit into `x402BatchSettlement` and
pays its gas. In TOON the **operator** names it (`[settlement.eip155.<chainId>] facilitator_url`, published as
`facilitator`) and pays for it as a cost of the sale; the payer calls it, and the connector never
does ([ADR 0076](docs/adr/0076-the-operator-names-the-facilitator-and-pays-its-gas.md)). EVM only:
on Solana the **sponsor** does this job. A node's own outbound deposits use none.

**Covering claim**:
The claim that pays for one particular packet, carried **with** it rather than trailing behind it.
A packet arriving without one is greeted, not carried. This is what removes accumulation from the
model: nothing is ever owed between packets, so there is no window for a counterparty to walk away
inside. **Every PREPARE a connector sends now carries one** (ADR 0042, issue #1145): a peering this
node forwards to must name the channel it pays from (`[[pay_channels]]`, refused at load without
one), and a forward it cannot cover is refused rather than carried. On **arrival** it is enforced at
the client edge and at a priced termination unconditionally; on a _forwarded_ arrival it is enforced
per peering, behind `forwarded_claim_enforcement` (issue #1142), which still defaults to observing.

**Nonce** _(retired term, ADR 0075)_:
The counter that ordered `toon-channel` claims. A voucher has none; its amount orders it.

**Watermark**:
The highest cumulative amount a payee has accepted on a channel, which the next voucher must
strictly exceed.

**Exposure** _(retired term, [ADR 0033](docs/adr/0033-the-exposure-machinery-is-retired-not-restated.md), issue #882)_:
Value a payee had delivered but did not yet hold a claim for, under the pre-#868 credit window.
One packet under normal flow; more only when a payer had fulfilled packets and stopped claiming.
Retired by ADR 0033: nothing tracks it, and no projection produces it. The reasoning was that a packet
would carry its own claim (ADR 0042) and so leave nothing trailing — **true of every PREPARE this
connector sends since issue #1145**, and, on a forwarded _arrival_, true of a peering an operator has
set `forwarded_claim_enforcement = "enforce"` on. The retirement is still stated on ADR 0033's own
terms rather than on that one's, because it was decided before either was built. Kept here because
the term still appears in historical prose (`docs/protocol/peer-semantics-pre-868.md` §3.2–§3.4, §5.3; [`docs/protocol/money-model-pre-868.md`](docs/protocol/money-model-pre-868.md)).

**Ceiling** _(retired term, ADR 0033, issue #882)_:
The exposure a peering relation tolerated before the connector stopped forwarding for that
peer. Retired along with exposure, above. Not to be confused with the **cap** below, which
bounds one packet rather than an accumulation.
_Avoid_: credit limit, debt limit

**Cap**:
The largest amount a connector will forward to one peer in a single packet. A packet needing
more is refused with `T04`, never carried and never split — and that reject's message states the
cap, which is the only way a sender learns it. Bounds a single packet, not an accumulation — there
is no accumulation, because a packet carries its own claim. The cap is how far a connector trusts a
peer, expressed as the most it is willing to lose in one theft; the number comes from outside the
connector, which never raises its own (ADR 0049).
_Avoid_: ceiling, limit, liquidity bound

**Flush** _(retired term, ADR 0033, issue #882)_:
Sending a claim that would otherwise have waited to travel with the next packet to that peer.
Bounded how long a payee's trailing exposure could persist when traffic stopped; retired along
with exposure, above. The FLUSH frame that carried such a claim and `peer-carriage-spec.md` §6.4's
`Toon-Flush-Requested` hint outlived it until ADR 0075 (#1380): a voucher rides the packet it
covers, so no peering sends either now.

**In flight**:
The state of a packet that has been forwarded but has neither fulfilled nor been rejected nor
expired. An in-flight packet carries value — its claim rides with it — so value is at risk
between the forward and its outcome. Bounding that risk is the sender's business, not the
protocol's: small packets, and larger ones only on a path that has earned it.

**Journal**:
The durable record of what was signed or is otherwise irreversible — claims sent, claims accepted,
and the watermarks that came with them. It is the only money state the connector persists, which is
why recovery is replay rather than reconciliation between two stores that can disagree.

**Projection**:
Money state derived by replaying the journal — per-peer balances. Never a source of truth, always
rebuildable. (It once projected **exposure** as well; that is retired, ADR 0033.)

**Settlement**:
Making a claim's promised value real on-chain, by redeeming the latest claim or by
cooperative close. Rare and deliberate — the opposite of claims, which are constant and
automatic.
_Avoid_: payout, redemption (as a synonym for the whole act)

**Fee**:
What a connector charges to carry one packet across one peering relation. Flat per packet,
not proportional to the amount carried — and not varying with where the packet is headed, because
it pays for this hop's work and that work is the same whatever the destination. One number per
peering, held by the peering, denominated in that peering's unit — which at a hop crossing a
denomination is the **outgoing** leg's, subtracted after the conversion and not before
([ADR 0071](docs/adr/0071-a-forward-crosses-a-denomination-at-a-declared-rate.md)). What varies
by destination is the **price**; what a hop earns for crossing a denomination is the **spread**,
a separate earning. A fee is for carrying someone else's packet, so a packet the node's own
operator originates (`POST /packets`) pays that node no fee, and the node's fee is no part of
that packet's cost ([ADR 0061](docs/adr/0061-a-fee-attaches-to-a-peering-not-to-a-route.md),
update for #1466).
_Avoid_: commission; using fee for the dealing margin — that is the **spread**

**Price**:
What a terminated route charges for the work the app does. Distinct from a fee — a fee buys
carriage, a price buys the thing at the end. A **schedule** over the packet's payload length
since [ADR 0065](docs/adr/0065-a-price-is-a-schedule-over-payload-length.md): a `base` every
packet pays, plus a `per_kib` for each started kibibyte, and **flat** exactly when that slope is
zero — which is how every route the fleet runs is priced and the only shape that existed before.
What varies with size is the **charge**; the price is the rule that produces it.
The length measured is the sealed payload's, never anything inside it — a property of carriage,
so a connector still prices without ever interpreting what it carries. Pricing
granularity is handler granularity: an operator publishes a route per handler, and charges
differently for different _work_ by pointing at a different handler — charging differently for
the same work at different sizes is the slope's job, not a second handler's.
_Avoid_: per-byte price (the unit is a kibibyte)

**Charge**:
What one packet actually costs at one terminated route: that route's **price** evaluated at that
packet's payload length ([ADR 0065](docs/adr/0065-a-price-is-a-schedule-over-payload-length.md)).
A price is a rule and a charge is its answer for one packet — the two are the same number only
while the price is flat, which is why they are separate words. Every gate that takes money takes
the charge: the client edge's claim gate on both carriages, a peer arrival, a probe's reject, and
the termination itself, all computing it from the same bytes so they cannot disagree.
_Avoid_: using **price** for this — a price is what the route charges, a charge is what this
packet cost.

**Payload limit**:
The largest sealed payload a route accepts — its `max_bytes`, measured on the same length its
**price** is charged on ([ADR 0081](docs/adr/0081-a-route-may-refuse-a-payload-over-its-limit-before-it-is-paid.md)).
A packet over it is refused `F00` before any claim for it is taken, so it costs its sender nothing,
and the limit is published wherever the price is. One above 2 MiB raises the node's **request
limit** to carry it. Not to be confused with the **cap**, which bounds a packet's _amount_ at a peering.
_Avoid_: ceiling (a retired term, above), size cap

**Request limit**:
The largest request body a node reads before it can see which route a packet is for — a
`POST /ilp` body — derived from its routes: 2 MiB, or the largest **payload limit** plus 64 KiB of
framing ([ADR 0082](docs/adr/0082-a-route-may-raise-the-request-limit-to-carry-its-payload-limit.md)).
Over it, a body is refused `413`. There is no key for it. A BTP socket reads at a fixed figure
instead, the largest request limit any node can have, since responses share the socket.
_Avoid_: max request size

**Cost**:
What a caller must send for a packet to be delivered: the fees of every hop that carries it, plus
the **charge** of the route that terminates it. A reject states the cost of the path _that
packet_ travelled, which is how a probe discovers it. The sum only — never the per-hop breakdown,
and never the split between fees and price. The sum arrives in the asker's own unit: each
denomination boundary a reject crosses converts the running figure as it passes
([ADR 0071](docs/adr/0071-a-forward-crosses-a-denomination-at-a-declared-rate.md)), so the number
is always readable where it lands and the wire never needs to name a unit. Because a terminating
charge can depend on payload length (ADR 0065), a probe's figure is exact for a packet its own
size; what answers every size is
the terminating node's published **price**, on its greeting and its self-description.
_Avoid_: total fee, quote

**Reject reason**:
The name of the situation a client-edge reject answers, carried beside its code where one code covers situations that need different moves from the sender: an `F03` may be an **underpayment**, an **undercollateralized** claim, an amount over the **charge** for forwarding, or a **probe** to a route that terminates here, and an `F01` may be a replayed voucher (`amount_not_advancing`) rather than a malformed claim. A closed set. A replay and an underpayment also carry the channel's **watermark** (issue #1706). Only the connector that raised a reject attaches one; a relayed reject has none, so an absent reason means "not raised here", never "unknown", and the code and **cost** alone still tell the sender what to do (ADR 0051, issue #1532).
_Avoid_: error subtype, claim-ack reason (that is the peer carriage's verdict on a claim, not a reject's)

**Rate**:
The declared terms on which one connector crosses one denomination boundary: a rational over
**base units** — so many of the outgoing channel's for so many of the incoming one's — with the
two tokens' decimals folded into the ratio and direction included
([ADR 0071](docs/adr/0071-a-forward-crosses-a-denomination-at-a-declared-rate.md)). Declared or
absent, and absence is the safety rule: a pair this node declared nothing for is refused with a
final **`F02`** rather than passed through at an implied 1:1, and a rate whose observation has
aged out past its ttl with a retryable **`T00`** rather than dealt on dead. Nothing ever converts
silently. A node that declares no tokens resolves no denomination, crosses no boundary and
forwards unconverted at the flat fee — except that a node with an XRPL table must declare them, and
is refused at boot otherwise (ADR 0087); a node
that declares them is held to the rule on every ordered pair it can resolve, same asset or not,
because USDC on two chains is two of them. An operator who wants such a pair carried at par says
so in a row: there is no 1:1 rate to fall back on, deliberately. A rate is one connector's own
posted term, never a network fact: the network learns it the way it learns every cost, by probing
the route.
_Avoid_: exchange rate (a market's number; this is one connector's posted one), conversion factor

**Spread**:
What a connector earns at a denomination boundary: the part of the **mid** — the unwidened rate
the node holds for a pair, sourced or hand-tended — that it keeps when it deals, taken against
the sender in whichever direction the packet runs, and paid for carrying the dealing risk: a
stale source, a shoved pool, a packet held against a moving price
([ADR 0071](docs/adr/0071-a-forward-crosses-a-denomination-at-a-declared-rate.md)). Declared as a
**fraction** strictly below one — as `max_move` and a static rate are, and for the reason ADR 0010
deleted the basis-point fee: there are no floats on this path, and an operator dealing at half a
basis point writes `1/20000` rather than watching it round to zero. A separate
earning from the **fee**, which buys carriage; a hop that crosses no boundary earns no spread.
_Avoid_: arbitrage (riskless profit between venues — this is priced risk), margin

**Segment**:
A maximal run of hops sharing one denomination. One segment, one unit: every amount, fee and
running cost inside a segment is in that segment's unit, and a **path** is its segments joined at
denomination boundaries
([ADR 0071](docs/adr/0071-a-forward-crosses-a-denomination-at-a-declared-rate.md)). A
single-segment path is the only kind that existed before 0071, which is why older prose may use
"path" where it means this word.

**Native-coin leg**:
A peering leg whose channel holds only its chain's native coin, such as XRP on XRPL, whose
`PayChannel` can hold nothing else. It is an ordinary denomination boundary
([ADR 0071](docs/adr/0071-a-forward-crosses-a-denomination-at-a-declared-rate.md)): the rate is a static
`[[rates]]` row plus a spread, and with no rate there is no forward. Its asset is CAIP-19, `xrpl:<id>/slip44:144`;
`xrpl:native` and every other `<chain>:native` are refused by name
([ADR 0087](docs/adr/0087-xrpl-settles-over-the-ledgers-payment-channels.md) decisions 6–7).
_Avoid_: native token, `<chain>:native` (the refused spelling)

**XRPL settlement**:
A node's settlement over the ledger's own `PayChannel`, one `[settlement.xrpl.<id>]` table per network,
keyed by the ledger's `server_info` `network_id` (`0` mainnet, `1` testnet, `2` devnet, `1000` the
stand-alone harness and `local/`). A voucher is `CLM\0 ‖ channelId ‖ u64 drops` and binds **no
network**, so one XRPL account belongs to one network and boot refuses two tables on one account. A
payer's exit is answered by landing the latest voucher with `tfClose`. Lives in
`connector-settlement-xrpl`
([ADR 0087](docs/adr/0087-xrpl-settles-over-the-ledgers-payment-channels.md)).

**Minimum delivery** _(retired term, [ADR 0057](docs/adr/0057-minimum-delivery-is-retired-a-claim-bounds-erosion.md), issue #1143)_:
The amount a packet declared must reach its destination, checked by every hop after its own fee
and answered with `R01` when it could not be met. Retired: once a packet carries the claim that
pays for it (ADR 0042), the covering claim is already banked when a hop evaluates the floor, so
rejecting on it returns the sender nothing and only moves where the packet dies. What bounds
erosion is the claim itself — a hop mints one for the packet's **forwarded** value, so it holds a
claim for at least what it passes on, and that chains. The field, both its carriage bindings and its
two vectors are all deleted. `R01` is **not**: only its floor meaning went, and the code still
answers RFC 0027's own case — a hop's fee alone exceeding the arriving amount, so nothing would be
forwarded (ADR 0057 as corrected, ADR 0051). Kept here because the term still appears in historical prose
(`docs/protocol/peer-semantics-pre-868.md` §4, §5.1;
[`docs/protocol/money-model-pre-868.md`](docs/protocol/money-model-pre-868.md)) and in clauses
marked retired.
_Avoid_: floor, guaranteed delivery, minimum amount

**Probe**:
A packet sent in the expectation that it will be rejected, in order to learn from the reject
what the path costs. Not a distinct kind of packet — only a way of using one.

**Signer**:
What holds a connector's keys and signs with them — claims, settlement transactions, operator
writes. A local key or a key-management backend, with rotation, and nothing more: no mnemonic
recovery, no seed management, no human authentication. Those belong to an end-user wallet, which a
connector is not.
_Avoid_: wallet, key manager, custody

**Settlement backend**:
The chain-specific implementation of the settlement port for one chain: opening, funding, signing
and withdrawing on its outbound channels, and admitting and landing vouchers on its inbound ones
(ADR 0075).

**Settlement network**:
One network the node settles on, built from one settlement table
([ADR 0086](docs/adr/0086-a-node-settles-on-more-than-one-evm-network.md)), and the unit a chain
adapter plugs in at: a chain's **settlement backend** is bound as one settlement network per table.
The node holds them as one collection keyed by CAIP-2 network, and every caller finds a channel's
network by looking it up there, never by matching on the chain. Its handle exposes the batch port's
receiving and paying halves, the outbound voucher signer, the carriages that accept its vouchers,
the batch-settlement terms its greeting entry publishes, and starting its watcher. Boot restores
channels, publishes terms and starts watchers by iterating the collection. Two EVM networks are two settlement networks; one chain is not one network (spec #1684).
_Avoid_: settlement chain, backend (for the network rather than the chain's implementation)

### Storage

**Store**:
The storage node.
_Avoid_: DVM

### Operations

**Breaking deploy**:
A build that makes a configuration a box already runs invalid — a new required key, a renamed
field, a narrowed type. It may never ride an automatic tag move: either the change is made
backward-compatible first, or a promotion lands the config before the image.

**Packet history**:
The recent packets a connector handled, held in memory for its operator to watch; bounded, lossy
and gone on restart; never a record, and never read by anything that decides a packet's fate. A
packet is **delivered** when it ended at one of the connector's apps, **forwarded** when it arrived
from one side and left toward a peer, and **sent** when the operator originated it.
_Avoid_: packet log, audit log, transaction history

**Promotion**:
Moving the tag a box follows to one specific build, deliberately. The only moment at which a
candidate image and the fleet's committed configuration are in the same place, and therefore the
only place a breaking deploy can be caught.
