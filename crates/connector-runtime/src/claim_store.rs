//! The claim store (issue #1757, ADR 0091): where a connector that keeps
//! nothing on disk saves its latest claim on each channel, and where a
//! connector on a fresh machine reads them back before it serves.
//!
//! [`ClaimStore`] is the port. A claim holds no secret -- its payer signed
//! it and only its payee can redeem it -- so a store may show every claim to
//! anyone; what it must uphold is that a claim it keeps for a channel is
//! replaced only by a **higher** cumulative amount, so a late or replayed
//! write never takes the connector back. [`InMemoryClaimStore`] is the fake
//! (ADR 0007), held to [`assert_upholds_the_claim_store_contract`]; the real
//! store is a canister, reached through `connector-claim-store-ic`.
//!
//! What a store keeps is an encoding of this module's own, versioned
//! ([`STORED_CLAIM_VERSION`]), and never a journal line: a store outlives
//! any one build, so ADR 0090's journal encodings may change without the
//! stored claims changing with them. A build that reads a version it does
//! not know refuses to start, by name.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use connector_domain::JournalEntry;
use futures_util::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::Notify;

use crate::journal::Journal;
use crate::journal::JournalError;

/// One channel's claim as a store keeps it: the channel's journal key, the
/// claim's cumulative amount, and the claim itself as the connector wrote it
/// (opaque to the store).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredClaim {
    pub channel: String,
    pub cumulative: u128,
    pub claim: Vec<u8>,
}

/// Why a store kept nothing of a claim it was sent.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SaveRefusal {
    /// The store does not take writes from this connector's key.
    #[error("the claim store does not take writes from this connector's key")]
    NotTrusted,
    /// The claim kept for the channel is `held`, at least the one sent.
    #[error("the claim store holds {held} for the channel, at least the claim sent")]
    NotHigher { held: u128 },
    /// The channel's id is empty or too long, or the claim too large.
    #[error("the claim or its channel id is larger than the claim store keeps")]
    TooLarge,
    /// The store keeps as many channels as it may.
    #[error("the claim store keeps as many channels as it may")]
    TooMany,
}

/// What a claim store call came to, other than an answer.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ClaimStoreError {
    /// The store answered and kept nothing.
    #[error("{0}")]
    Refused(SaveRefusal),
    /// No answer: the network, a timeout, a reject, or an answer that did
    /// not decode.
    #[error("the claim store did not answer: {0}")]
    Unanswered(String),
    /// The store answered with a claim this connector cannot read back.
    #[error("the claim store holds a claim for '{channel}' this build cannot read: {reason}")]
    Unreadable { channel: String, reason: String },
    /// The journal the store's journal wraps -- this machine's own, on its
    /// disk -- could not be read at open.
    #[error("the client edge's own journal could not be read: {reason}")]
    LocalJournalUnreadable { reason: String },
}

/// Where a connector keeps its latest claim on each channel (issue #1757).
#[async_trait]
pub trait ClaimStore: Send + Sync {
    /// Keep `claim` for its channel, if it is higher than the one kept.
    /// A claim not higher is refused with [`SaveRefusal::NotHigher`], naming
    /// what is held, and changes nothing. A caller the store does not
    /// trust is refused [`SaveRefusal::NotTrusted`] before anything else is
    /// judged.
    async fn save(&self, claim: StoredClaim) -> Result<(), ClaimStoreError>;

    /// Every claim kept, one a channel, in the order of the channels' ids.
    async fn claims(&self) -> Result<Vec<StoredClaim>, ClaimStoreError>;
}

/// The in-process [`ClaimStore`] (ADR 0007's fake): the canister's rules,
/// kept in memory. Shared by two connectors in a test, it is the store a
/// dead one leaves behind and a fresh one reads.
#[derive(Debug, Default)]
pub struct InMemoryClaimStore {
    claims: Mutex<BTreeMap<String, StoredClaim>>,
    unreachable: AtomicBool,
    untrusting: AtomicBool,
    attempts: Mutex<Vec<StoredClaim>>,
}

/// Every lock in [`InMemoryClaimStore`] is held for one push, insert or
/// clone of plain data and released before anything else runs, so no
/// holder can panic and leave one poisoned.
const FAKE_LOCK: &str = "the in-memory claim store's locks are held only for one map or vec \
                         operation, which does not panic";

impl InMemoryClaimStore {
    pub fn new() -> InMemoryClaimStore {
        InMemoryClaimStore::default()
    }

    /// Make every call fail unanswered (`true`), as a store that cannot be
    /// reached does, or answer again (`false`).
    pub fn set_unreachable(&self, unreachable: bool) {
        self.unreachable.store(unreachable, Ordering::SeqCst);
    }

    /// Refuse every save as [`SaveRefusal::NotTrusted`] (`false`), as a
    /// store not given this connector's key does, or trust it (`true`).
    pub fn set_trusting(&self, trusting: bool) {
        self.untrusting.store(!trusting, Ordering::SeqCst);
    }

    /// Every claim this store was sent and answered, kept or refused, in
    /// order: what a test reads to show a lower claim was never sent.
    pub fn attempts(&self) -> Vec<StoredClaim> {
        self.attempts.lock().expect(FAKE_LOCK).clone()
    }

    fn reachable(&self) -> Result<(), ClaimStoreError> {
        if self.unreachable.load(Ordering::SeqCst) {
            return Err(ClaimStoreError::Unanswered(
                "the in-memory claim store is unreachable".to_string(),
            ));
        }
        Ok(())
    }
}

#[async_trait]
impl ClaimStore for InMemoryClaimStore {
    async fn save(&self, claim: StoredClaim) -> Result<(), ClaimStoreError> {
        self.reachable()?;
        self.attempts.lock().expect(FAKE_LOCK).push(claim.clone());
        if self.untrusting.load(Ordering::SeqCst) {
            return Err(ClaimStoreError::Refused(SaveRefusal::NotTrusted));
        }
        let mut claims = self.claims.lock().expect(FAKE_LOCK);
        if let Some(held) = claims.get(&claim.channel) {
            if held.cumulative >= claim.cumulative {
                return Err(ClaimStoreError::Refused(SaveRefusal::NotHigher {
                    held: held.cumulative,
                }));
            }
        }
        claims.insert(claim.channel.clone(), claim);
        Ok(())
    }

    async fn claims(&self) -> Result<Vec<StoredClaim>, ClaimStoreError> {
        self.reachable()?;
        Ok(self
            .claims
            .lock()
            .expect(FAKE_LOCK)
            .values()
            .cloned()
            .collect())
    }
}

/// The claim store contract: what every [`ClaimStore`] must do, run against
/// an empty store. A store that keeps a lower claim over a higher one, or
/// loses one channel's claim to another's, fails it.
pub async fn assert_upholds_the_claim_store_contract(store: &dyn ClaimStore) {
    let claim = |channel: &str, cumulative: u128| StoredClaim {
        channel: channel.to_string(),
        cumulative,
        claim: format!("{channel}@{cumulative}").into_bytes(),
    };
    assert_eq!(
        store.claims().await,
        Ok(vec![]),
        "an empty store holds none"
    );

    store
        .save(claim("evm:0xb", 100))
        .await
        .expect("a first claim is kept");
    store
        .save(claim("evm:0xa", 7))
        .await
        .expect("another channel's is kept");
    store
        .save(claim("evm:0xb", 150))
        .await
        .expect("a higher claim replaces it");
    for lower in [150, 120] {
        assert_eq!(
            store.save(claim("evm:0xb", lower)).await,
            Err(ClaimStoreError::Refused(SaveRefusal::NotHigher {
                held: 150
            })),
            "a claim of {lower} is not higher than 150"
        );
    }
    assert_eq!(
        store.claims().await,
        Ok(vec![claim("evm:0xa", 7), claim("evm:0xb", 150)]),
        "one claim a channel, the highest, in the order of the channels' ids"
    );
}

/// The version of the encoding a claim is stored in. Version 1 is a JSON
/// object of this module's own (`StoredClaimV1`), not a journal line: a
/// change to a journal's encoding (ADR 0090) changes nothing here. A change
/// to this encoding is a new version, and an older build refuses it at
/// open, by name ([`ClaimStoreError::Unreadable`]): stored claims are only
/// ever rolled forward, as ADR 0090 says of a journal.
pub const STORED_CLAIM_VERSION: u32 = 1;

/// A batch channel's latest accepted claim, as version 1 stores it: the
/// channel's admission (its presentation) and the claim itself. Bytes are
/// standard base64, and the amount a decimal string, so no JSON reader
/// rounds it.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredClaimV1 {
    version: u32,
    channel: String,
    presentation: String,
    nonce: u64,
    cumulative: String,
    signature: String,
}

/// Only the version, read first, so a version this build does not know is
/// refused as that rather than as a malformed claim.
#[derive(Deserialize)]
struct StoredClaimVersion {
    version: u32,
}

/// Saves at most this many claims at once: a pass over many channels does
/// not wait for each save in turn, nor open a call per channel at once.
pub const MAX_CONCURRENT_SAVES: usize = 8;

/// A [`Journal`] that also saves each channel's latest accepted claim to a
/// [`ClaimStore`], and on open reads every stored claim back into its replay
/// (issue #1757). It wraps the client edge's journal: the claim gate writes
/// and replays through it unchanged.
///
/// **What is saved.** For each batch-settlement channel, its latest
/// [`JournalEntry::InboundClaimAccepted`] together with the channel's
/// [`JournalEntry::BatchChannelAdmitted`] presentation, in the store's own
/// encoding ([`STORED_CLAIM_VERSION`]), so a connector on an empty disk
/// replays a channel it never admitted itself, presentation and all. A key
/// with no presentation (a zk allowance's) is not a channel any chain lands
/// and is not saved; a `[claim_store]` node is no zk edge (ADR 0091).
///
/// **When.** An append is durable once the wrapped journal says so, as
/// before; the save follows on [`Self::write_pending`], which a writer task
/// runs ([`Self::spawn_writer`]). Only each channel's highest unsaved claim
/// is sent, [`MAX_CONCURRENT_SAVES`] at a time. A claim not higher than what
/// the store is known to hold is never sent, so a rolled-back watermark is
/// never written back over a higher stored one. A write that fails stays
/// queued for the next pass; what a dead machine had not saved is bounded
/// by the settle cap.
pub struct ClaimStoreJournal {
    inner: Arc<dyn Journal>,
    store: Arc<dyn ClaimStore>,
    restored: Vec<JournalEntry>,
    mirror: Mutex<Mirror>,
    wake: Notify,
}

#[derive(Default)]
struct Mirror {
    /// Each batch channel's `batch_channel_admitted` presentation.
    presentations: HashMap<String, Vec<u8>>,
    /// The highest cumulative amount the store is known to hold, by channel.
    held: HashMap<String, u128>,
    /// The highest claim not yet saved, by channel. A claim leaves only
    /// once the store is known to hold it or more, so a pass that fails --
    /// or a writer that dies mid-pass -- loses nothing.
    pending: BTreeMap<String, StoredClaim>,
}

impl Mirror {
    /// Remember what `entry` says about a channel, and queue its claim if
    /// it is one the store does not hold yet.
    fn observe(&mut self, entry: &JournalEntry) {
        match entry {
            JournalEntry::BatchChannelAdmitted {
                channel_id,
                presentation,
            } => {
                self.presentations
                    .insert(channel_id.clone(), presentation.clone());
            }
            JournalEntry::InboundClaimAccepted {
                channel_id,
                nonce,
                cumulative_amount,
                signature,
            } => {
                let Some(presentation) = self.presentations.get(channel_id) else {
                    return;
                };
                let known = self.held.get(channel_id).copied();
                let queued = self.pending.get(channel_id).map(|claim| claim.cumulative);
                if known
                    .max(queued)
                    .is_some_and(|high| high >= *cumulative_amount)
                {
                    return;
                }
                let claim = encode_claim(
                    channel_id,
                    presentation,
                    *nonce,
                    *cumulative_amount,
                    signature,
                );
                self.pending.insert(
                    channel_id.clone(),
                    StoredClaim {
                        channel: channel_id.clone(),
                        cumulative: *cumulative_amount,
                        claim,
                    },
                );
            }
            _ => {}
        }
    }

    /// Record that the store holds at least `held` for `channel`, and drop
    /// a queued claim it already covers.
    fn record_held(&mut self, channel: &str, held: u128) {
        let known = self.held.entry(channel.to_string()).or_insert(held);
        *known = (*known).max(held);
        if self
            .pending
            .get(channel)
            .is_some_and(|claim| claim.cumulative <= held)
        {
            self.pending.remove(channel);
        }
    }
}

/// What one [`ClaimStoreJournal::write_pending`] pass did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WritePass {
    /// Claims the store kept.
    pub saved: usize,
    /// Claims the store already held as high, or higher.
    pub held_already: usize,
    /// Claims left for the next pass: the store did not answer, or keeps no
    /// more channels.
    pub retrying: usize,
    /// Claims the store refused because it does not trust this connector's
    /// key: left for the next pass too, but no save will succeed until the
    /// store is given the key. Kept apart from [`Self::retrying`] so the
    /// writer can say so loudly.
    pub not_trusted: usize,
    /// Claims the store refused as too large, dropped.
    pub dropped: usize,
}

impl ClaimStoreJournal {
    /// Wrap `inner`, reading back every claim `store` holds first. A store
    /// that does not answer, or holds a claim this build cannot read, is an
    /// error: a connector must not serve from an empty replay when its
    /// claims are only somewhere it could not read.
    ///
    /// When the store holds a claim, the first one is sent back to it once,
    /// as a check that the store takes this connector's writes: a store that
    /// does is bound to answer [`SaveRefusal::NotHigher`] and keep nothing,
    /// and one that does not answers [`SaveRefusal::NotTrusted`], which
    /// refuses the open. An empty store has nothing to send back, so a key
    /// it does not trust is found at the first save instead
    /// ([`WritePass::not_trusted`]).
    ///
    /// Claims `inner` holds (a restart on the same disk) that are higher
    /// than what the store holds are queued, so they are saved on the first
    /// pass.
    pub async fn open(
        inner: Arc<dyn Journal>,
        store: Arc<dyn ClaimStore>,
    ) -> Result<ClaimStoreJournal, ClaimStoreError> {
        let stored = store.claims().await?;
        let mut mirror = Mirror::default();
        let mut restored = Vec::new();
        for claim in &stored {
            let entries = read_back(claim)?;
            for entry in &entries {
                mirror.observe(entry);
            }
            mirror.record_held(&claim.channel, claim.cumulative);
            restored.extend(entries);
        }
        if let Some(first) = stored.first() {
            match store.save(first.clone()).await {
                Err(ClaimStoreError::Refused(SaveRefusal::NotTrusted)) => {
                    return Err(ClaimStoreError::Refused(SaveRefusal::NotTrusted))
                }
                Err(error @ ClaimStoreError::Unanswered(_)) => return Err(error),
                // Anything else is an answer from a store that judged the
                // claim, so it trusts the caller.
                _ => {}
            }
        }
        let local = inner
            .read_all()
            .map_err(|error| ClaimStoreError::LocalJournalUnreadable {
                reason: error.to_string(),
            })?;
        for entry in &local {
            mirror.observe(entry);
        }
        Ok(ClaimStoreJournal {
            inner,
            store,
            restored,
            mirror: Mutex::new(mirror),
            wake: Notify::new(),
        })
    }

    /// The mirror, even after a panic while it was held: every change to it
    /// keeps a maximum or replaces a claim with a higher one, so a change
    /// cut short leaves it lower than it could be, never wrong -- at worst
    /// a claim is sent that the store then refuses as not higher.
    fn mirror(&self) -> MutexGuard<'_, Mirror> {
        self.mirror.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Send every pending claim to the store, [`MAX_CONCURRENT_SAVES`] at a
    /// time. A claim stays pending until the store is known to hold it.
    pub async fn write_pending(&self) -> WritePass {
        let pending: Vec<StoredClaim> = self.mirror().pending.values().cloned().collect();
        let outcomes: Vec<(StoredClaim, Result<(), ClaimStoreError>)> = stream::iter(pending)
            .map(|claim| async move {
                let outcome = self.store.save(claim.clone()).await;
                (claim, outcome)
            })
            .buffer_unordered(MAX_CONCURRENT_SAVES)
            .collect()
            .await;
        let mut pass = WritePass::default();
        let mut mirror = self.mirror();
        for (claim, outcome) in outcomes {
            let channel = claim.channel;
            let cumulative = claim.cumulative;
            match outcome {
                Ok(()) => {
                    pass.saved += 1;
                    mirror.record_held(&channel, cumulative);
                }
                Err(ClaimStoreError::Refused(SaveRefusal::NotHigher { held })) => {
                    pass.held_already += 1;
                    mirror.record_held(&channel, held);
                }
                Err(ClaimStoreError::Refused(SaveRefusal::TooLarge)) => {
                    pass.dropped += 1;
                    if mirror
                        .pending
                        .get(&channel)
                        .is_some_and(|queued| queued.cumulative == cumulative)
                    {
                        mirror.pending.remove(&channel);
                    }
                    tracing::error!(
                        channel,
                        cumulative = %cumulative,
                        "the claim store refused a claim as too large; it is not saved, and \
                         only settling protects it"
                    );
                }
                Err(ClaimStoreError::Refused(SaveRefusal::NotTrusted)) => {
                    pass.not_trusted += 1;
                }
                Err(error) => {
                    pass.retrying += 1;
                    tracing::warn!(channel, %error, "a claim was not saved; trying again");
                }
            }
        }
        if pass.not_trusted > 0 {
            tracing::error!(
                claims = pass.not_trusted,
                "the claim store does not trust this node's key, so no claim is saved there: \
                 give the store the caller principal this node logged at boot. Until then only \
                 the settle cap protects what this node is paid"
            );
        }
        pass
    }

    /// Run [`Self::write_pending`] whenever a claim is appended, and every
    /// `retry_every` while one is left over, for the life of the process.
    ///
    /// The writer is supervised: should a pass panic, the panic is logged
    /// and the writer started again after `retry_every`. Nothing pending is
    /// lost by it, since a claim stays pending until it is saved. The
    /// returned handle is the supervisor's, which ends only if the runtime
    /// cancels it.
    pub fn spawn_writer(self: &Arc<Self>, retry_every: Duration) -> tokio::task::JoinHandle<()> {
        let journal = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                let writer = Arc::clone(&journal);
                let run = tokio::spawn(async move {
                    loop {
                        let _ = tokio::time::timeout(retry_every, writer.wake.notified()).await;
                        writer.write_pending().await;
                    }
                });
                match run.await {
                    Err(error) if error.is_panic() => {
                        tracing::error!(
                            %error,
                            "the claim store writer panicked; starting it again"
                        );
                        tokio::time::sleep(retry_every).await;
                    }
                    // Cancelled with the runtime, or (never) returned.
                    _ => return,
                }
            }
        })
    }
}

/// `channel`'s latest claim in the store's encoding, version 1.
fn encode_claim(
    channel: &str,
    presentation: &[u8],
    nonce: u64,
    cumulative: u128,
    signature: &[u8],
) -> Vec<u8> {
    let base64 = base64::engine::general_purpose::STANDARD;
    let v1 = StoredClaimV1 {
        version: STORED_CLAIM_VERSION,
        channel: channel.to_string(),
        presentation: base64.encode(presentation),
        nonce,
        cumulative: cumulative.to_string(),
        signature: base64.encode(signature),
    };
    serde_json::to_vec(&v1).expect("a struct of strings and integers serialises to JSON")
}

/// A stored claim's journal entries, checked against what the store says it
/// is: the channel's admission, then its accepted claim, of the stored
/// channel and amount.
fn read_back(claim: &StoredClaim) -> Result<Vec<JournalEntry>, ClaimStoreError> {
    let unreadable = |reason: String| ClaimStoreError::Unreadable {
        channel: claim.channel.clone(),
        reason,
    };
    let version: StoredClaimVersion = serde_json::from_slice(&claim.claim)
        .map_err(|_| unreadable("it is not a stored claim of any version".to_string()))?;
    if version.version != STORED_CLAIM_VERSION {
        return Err(unreadable(format!(
            "it is stored in encoding version {}, and this build reads only version \
             {STORED_CLAIM_VERSION}: run a build that reads it (stored claims are only rolled \
             forward, ADR 0090)",
            version.version
        )));
    }
    let v1: StoredClaimV1 = serde_json::from_slice(&claim.claim)
        .map_err(|error| unreadable(format!("it is not a version 1 stored claim: {error}")))?;
    let base64 = base64::engine::general_purpose::STANDARD;
    let presentation = base64
        .decode(&v1.presentation)
        .map_err(|_| unreadable("its presentation is not base64".to_string()))?;
    let signature = base64
        .decode(&v1.signature)
        .map_err(|_| unreadable("its signature is not base64".to_string()))?;
    let cumulative = v1
        .cumulative
        .parse::<u128>()
        .map_err(|_| unreadable("its cumulative amount is not a number".to_string()))?;
    if v1.channel != claim.channel || cumulative != claim.cumulative {
        return Err(unreadable(
            "it is not this channel's claim of the stored amount".to_string(),
        ));
    }
    Ok(vec![
        JournalEntry::BatchChannelAdmitted {
            channel_id: v1.channel.clone(),
            presentation,
        },
        JournalEntry::InboundClaimAccepted {
            channel_id: v1.channel,
            nonce: v1.nonce,
            cumulative_amount: cumulative,
            signature,
        },
    ])
}

impl Journal for ClaimStoreJournal {
    fn append(&self, entry: &JournalEntry) -> Result<(), JournalError> {
        self.append_batch(std::slice::from_ref(entry))
    }

    fn append_batch(&self, entries: &[JournalEntry]) -> Result<(), JournalError> {
        self.inner.append_batch(entries)?;
        let mut mirror = self.mirror();
        for entry in entries {
            mirror.observe(entry);
        }
        if !mirror.pending.is_empty() {
            self.wake.notify_one();
        }
        Ok(())
    }

    /// The claims read back from the store at open, then everything the
    /// wrapped journal holds: a replay folds a channel's claims by maximum,
    /// so a claim held in both counts once.
    fn read_all(&self) -> Result<Vec<JournalEntry>, JournalError> {
        let mut entries = self.restored.clone();
        entries.extend(self.inner.read_all()?);
        Ok(entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_in_memory_store_upholds_the_contract() {
        assert_upholds_the_claim_store_contract(&InMemoryClaimStore::new()).await;
    }

    #[tokio::test]
    async fn an_unreachable_store_answers_nothing_and_keeps_nothing() {
        let store = InMemoryClaimStore::new();
        store.set_unreachable(true);
        let claim = StoredClaim {
            channel: "evm:0xa".to_string(),
            cumulative: 1,
            claim: vec![],
        };
        assert!(matches!(
            store.save(claim).await,
            Err(ClaimStoreError::Unanswered(_))
        ));
        store.set_unreachable(false);
        assert_eq!(store.claims().await, Ok(vec![]));
    }

    // -- ClaimStoreJournal (issue #1757) --

    use crate::journal::InMemoryJournal;

    const CHANNEL: &str = "evm:0xaaaa";

    fn admitted(channel: &str) -> JournalEntry {
        JournalEntry::BatchChannelAdmitted {
            channel_id: channel.to_string(),
            presentation: vec![0x01, 0x02, 0x03],
        }
    }

    fn accepted(channel: &str, cumulative: u128) -> JournalEntry {
        JournalEntry::InboundClaimAccepted {
            channel_id: channel.to_string(),
            nonce: 0,
            cumulative_amount: cumulative,
            signature: vec![cumulative as u8; 65],
        }
    }

    async fn journal_over(
        inner: Arc<dyn Journal>,
        store: &Arc<InMemoryClaimStore>,
    ) -> ClaimStoreJournal {
        ClaimStoreJournal::open(inner, Arc::clone(store) as Arc<dyn ClaimStore>)
            .await
            .expect("the store answers")
    }

    fn sent(store: &InMemoryClaimStore) -> Vec<(String, u128)> {
        store
            .attempts()
            .into_iter()
            .map(|claim| (claim.channel, claim.cumulative))
            .collect()
    }

    /// The claim a connector accepted is saved with its channel's admission,
    /// and a connector on an empty disk replays both from the store alone.
    #[tokio::test]
    async fn a_saved_claim_replays_on_an_empty_disk_with_its_channel() {
        let store = Arc::new(InMemoryClaimStore::new());
        let first = journal_over(Arc::new(InMemoryJournal::new()), &store).await;
        first
            .append_batch(&[admitted(CHANNEL), accepted(CHANNEL, 100)])
            .unwrap();
        first.append(&accepted(CHANNEL, 250)).unwrap();
        assert_eq!(first.write_pending().await.saved, 1);
        drop(first);

        let fresh = journal_over(Arc::new(InMemoryJournal::new()), &store).await;
        assert_eq!(
            fresh.read_all().unwrap(),
            vec![admitted(CHANNEL), accepted(CHANNEL, 250)]
        );
    }

    /// Only each channel's latest claim is sent, however many were accepted
    /// since the last pass.
    #[tokio::test]
    async fn only_the_latest_claim_of_each_channel_is_sent() {
        let store = Arc::new(InMemoryClaimStore::new());
        let journal = journal_over(Arc::new(InMemoryJournal::new()), &store).await;
        journal
            .append_batch(&[admitted(CHANNEL), accepted(CHANNEL, 100)])
            .unwrap();
        journal.append(&accepted(CHANNEL, 200)).unwrap();
        journal.append(&accepted(CHANNEL, 300)).unwrap();
        journal
            .append_batch(&[admitted("evm:0xbbbb"), accepted("evm:0xbbbb", 5)])
            .unwrap();
        journal.write_pending().await;
        assert_eq!(
            sent(&store),
            [(CHANNEL.to_string(), 300), ("evm:0xbbbb".to_string(), 5)]
        );
    }

    /// AC: a claim lower than the stored one is never written back -- not
    /// after a rollback took the watermark below it, and not one a fresh
    /// connector accepts below what its dead predecessor saved. The open's
    /// trust check sends the stored claim back as it is, never a lower one.
    #[tokio::test]
    async fn a_claim_lower_than_the_stored_one_is_never_written_back() {
        let store = Arc::new(InMemoryClaimStore::new());
        let dead = journal_over(Arc::new(InMemoryJournal::new()), &store).await;
        dead.append_batch(&[admitted(CHANNEL), accepted(CHANNEL, 300)])
            .unwrap();
        dead.write_pending().await;
        drop(dead);

        let fresh = journal_over(Arc::new(InMemoryJournal::new()), &store).await;
        fresh
            .append(&JournalEntry::InboundClaimRolledBack {
                channel_id: CHANNEL.to_string(),
                nonce: 0,
                cumulative_amount: 200,
            })
            .unwrap();
        for lower in [250, 300] {
            fresh.append(&accepted(CHANNEL, lower)).unwrap();
        }
        assert_eq!(fresh.write_pending().await, WritePass::default());
        assert_eq!(
            sent(&store),
            [(CHANNEL.to_string(), 300), (CHANNEL.to_string(), 300)],
            "the save, then the open's check, and nothing lower"
        );

        fresh.append(&accepted(CHANNEL, 350)).unwrap();
        fresh.write_pending().await;
        assert_eq!(sent(&store).last(), Some(&(CHANNEL.to_string(), 350)));
    }

    /// A write the store did not answer is tried again on the next pass, and
    /// a higher claim accepted meanwhile is the one sent.
    #[tokio::test]
    async fn a_claim_the_store_did_not_answer_is_tried_again() {
        let store = Arc::new(InMemoryClaimStore::new());
        let journal = journal_over(Arc::new(InMemoryJournal::new()), &store).await;
        journal
            .append_batch(&[admitted(CHANNEL), accepted(CHANNEL, 100)])
            .unwrap();
        store.set_unreachable(true);
        assert_eq!(journal.write_pending().await.retrying, 1);
        journal.append(&accepted(CHANNEL, 150)).unwrap();
        store.set_unreachable(false);
        assert_eq!(journal.write_pending().await.saved, 1);
        assert_eq!(sent(&store), [(CHANNEL.to_string(), 150)]);
    }

    /// A key no channel was admitted under -- a zk allowance's -- is no
    /// claim any chain lands, and is not saved.
    #[tokio::test]
    async fn a_claim_with_no_admitted_channel_is_not_saved() {
        let store = Arc::new(InMemoryClaimStore::new());
        let journal = journal_over(Arc::new(InMemoryJournal::new()), &store).await;
        journal.append(&accepted("zk-note:0011", 40)).unwrap();
        journal.write_pending().await;
        assert!(store.attempts().is_empty());
    }

    /// A restart on the same disk saves what the disk holds above the store:
    /// a claim accepted while the store could not be reached.
    #[tokio::test]
    async fn a_claim_on_the_disk_above_the_store_is_saved_after_a_restart() {
        let store = Arc::new(InMemoryClaimStore::new());
        let disk: Arc<dyn Journal> = Arc::new(InMemoryJournal::new());
        let before = journal_over(Arc::clone(&disk), &store).await;
        before
            .append_batch(&[admitted(CHANNEL), accepted(CHANNEL, 100)])
            .unwrap();
        before.write_pending().await;
        before.append(&accepted(CHANNEL, 180)).unwrap();
        drop(before);

        let after = journal_over(disk, &store).await;
        after.write_pending().await;
        assert_eq!(
            sent(&store),
            [
                (CHANNEL.to_string(), 100),
                (CHANNEL.to_string(), 100),
                (CHANNEL.to_string(), 180)
            ],
            "the save, the open's check, then the claim the disk held above it"
        );
    }

    /// A stored claim this build cannot read back refuses the open: serving
    /// from a replay that silently lost a channel would forget a claim.
    #[tokio::test]
    async fn a_stored_claim_that_does_not_read_back_refuses_the_open() {
        let v1 = |channel: &str, cumulative: u128| {
            encode_claim(channel, &[0x01], 0, cumulative, &[0x02])
        };
        for (cumulative, claim, reason) in [
            (100, b"accepted\tevm:0xaaaa".to_vec(), "not a stored claim"),
            (999, v1(CHANNEL, 100), "not this channel's claim"),
            (100, v1("evm:0xbbbb", 100), "not this channel's claim"),
            (
                100,
                br#"{"version":2,"channel":"evm:0xaaaa"}"#.to_vec(),
                "stored in encoding version 2, and this build reads only version 1",
            ),
        ] {
            let store = Arc::new(InMemoryClaimStore::new());
            store
                .save(StoredClaim {
                    channel: CHANNEL.to_string(),
                    cumulative,
                    claim,
                })
                .await
                .unwrap();
            let opened = ClaimStoreJournal::open(
                Arc::new(InMemoryJournal::new()),
                store as Arc<dyn ClaimStore>,
            )
            .await;
            match opened {
                Err(error @ ClaimStoreError::Unreadable { .. }) => {
                    assert!(error.to_string().contains(CHANNEL), "{error}");
                    assert!(error.to_string().contains(reason), "{error}");
                }
                other => panic!("{:?}", other.err()),
            }
        }
    }

    /// Version 1 of the stored encoding, byte for byte: a change to it is a
    /// new version, never an edit of this one.
    #[test]
    fn version_1_of_the_stored_claim_is_pinned() {
        assert_eq!(
            String::from_utf8(encode_claim("evm:0xaaaa", &[1, 2, 3], 7, 250, &[0xff; 2])).unwrap(),
            r#"{"version":1,"channel":"evm:0xaaaa","presentation":"AQID","nonce":7,"cumulative":"250","signature":"//8="}"#
        );
    }

    /// A key the store does not trust refuses the open when the store holds
    /// a claim to check it with -- before the node serves anything.
    #[tokio::test]
    async fn a_key_the_store_does_not_trust_refuses_the_open() {
        let store = Arc::new(InMemoryClaimStore::new());
        let first = journal_over(Arc::new(InMemoryJournal::new()), &store).await;
        first
            .append_batch(&[admitted(CHANNEL), accepted(CHANNEL, 100)])
            .unwrap();
        first.write_pending().await;
        store.set_trusting(false);
        let opened = ClaimStoreJournal::open(
            Arc::new(InMemoryJournal::new()),
            Arc::clone(&store) as Arc<dyn ClaimStore>,
        )
        .await;
        assert_eq!(
            opened.err(),
            Some(ClaimStoreError::Refused(SaveRefusal::NotTrusted))
        );
    }

    /// On an empty store there is nothing to check the key with, so the
    /// first save finds out -- and says so apart from a save that went
    /// unanswered.
    #[tokio::test]
    async fn a_save_the_store_does_not_trust_is_told_apart_from_an_unanswered_one() {
        let store = Arc::new(InMemoryClaimStore::new());
        store.set_trusting(false);
        let journal = journal_over(Arc::new(InMemoryJournal::new()), &store).await;
        journal
            .append_batch(&[admitted(CHANNEL), accepted(CHANNEL, 100)])
            .unwrap();
        assert_eq!(
            journal.write_pending().await,
            WritePass {
                not_trusted: 1,
                ..WritePass::default()
            }
        );
        store.set_trusting(true);
        assert_eq!(journal.write_pending().await.saved, 1, "still pending");
    }

    /// A journal whose `read_all` fails.
    struct UnreadableJournal;

    impl Journal for UnreadableJournal {
        fn append(&self, _: &JournalEntry) -> Result<(), JournalError> {
            Ok(())
        }
        fn append_batch(&self, _: &[JournalEntry]) -> Result<(), JournalError> {
            Ok(())
        }
        fn read_all(&self) -> Result<Vec<JournalEntry>, JournalError> {
            Err(JournalError::Corrupt("a line".to_string()))
        }
    }

    /// This machine's own journal failing to read is not a claim in the
    /// store that cannot be read, and is not reported as one.
    #[tokio::test]
    async fn a_local_journal_that_cannot_be_read_is_reported_as_that() {
        let opened = ClaimStoreJournal::open(
            Arc::new(UnreadableJournal),
            Arc::new(InMemoryClaimStore::new()) as Arc<dyn ClaimStore>,
        )
        .await;
        assert!(
            matches!(
                opened,
                Err(ClaimStoreError::LocalJournalUnreadable { ref reason }) if reason.contains("a line")
            ),
            "{:?}",
            opened.err()
        );
    }

    /// A store whose saves each take a second and count how many are in
    /// flight at once; its first save panics when `panic_once` is set.
    #[derive(Default)]
    struct SlowStore {
        inner: InMemoryClaimStore,
        in_flight: std::sync::atomic::AtomicUsize,
        most_in_flight: std::sync::atomic::AtomicUsize,
        panic_once: AtomicBool,
    }

    #[async_trait]
    impl ClaimStore for SlowStore {
        async fn save(&self, claim: StoredClaim) -> Result<(), ClaimStoreError> {
            if self.panic_once.swap(false, Ordering::SeqCst) {
                panic!("the store's client panicked");
            }
            let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.most_in_flight.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_secs(1)).await;
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            self.inner.save(claim).await
        }

        async fn claims(&self) -> Result<Vec<StoredClaim>, ClaimStoreError> {
            self.inner.claims().await
        }
    }

    /// A pass saves its channels at once, at most
    /// [`MAX_CONCURRENT_SAVES`] at a time, not one after another.
    #[tokio::test(start_paused = true)]
    async fn a_pass_saves_channels_concurrently_up_to_the_bound() {
        let store = Arc::new(SlowStore::default());
        let journal = ClaimStoreJournal::open(
            Arc::new(InMemoryJournal::new()),
            Arc::clone(&store) as Arc<dyn ClaimStore>,
        )
        .await
        .unwrap();
        for n in 0..20 {
            let channel = format!("evm:0x{n:04x}");
            journal
                .append_batch(&[admitted(&channel), accepted(&channel, 5)])
                .unwrap();
        }
        let started = tokio::time::Instant::now();
        assert_eq!(journal.write_pending().await.saved, 20);
        assert_eq!(
            store.most_in_flight.load(Ordering::SeqCst),
            MAX_CONCURRENT_SAVES
        );
        assert_eq!(started.elapsed().as_secs(), 3, "20 saves, 8 at a time");
    }

    /// A writer that panics is started again, and the claim it was saving
    /// is still saved: nothing pending was lost with it.
    #[tokio::test(start_paused = true)]
    async fn a_writer_that_panics_is_started_again_and_loses_nothing() {
        let store = Arc::new(SlowStore::default());
        store.panic_once.store(true, Ordering::SeqCst);
        let journal = Arc::new(
            ClaimStoreJournal::open(
                Arc::new(InMemoryJournal::new()),
                Arc::clone(&store) as Arc<dyn ClaimStore>,
            )
            .await
            .unwrap(),
        );
        let supervisor = journal.spawn_writer(Duration::from_secs(10));
        journal
            .append_batch(&[admitted(CHANNEL), accepted(CHANNEL, 100)])
            .unwrap();
        for _ in 0..100 {
            if !store.inner.claims().await.unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        assert_eq!(
            store.inner.claims().await.unwrap()[0].cumulative,
            100,
            "the claim was saved after the writer panicked"
        );
        assert!(!supervisor.is_finished(), "the supervisor keeps running");
        supervisor.abort();
    }

    /// A store that cannot be reached at open refuses it: a fresh machine
    /// must not serve before it has its claims.
    #[tokio::test]
    async fn a_store_that_cannot_be_read_refuses_the_open() {
        let store = Arc::new(InMemoryClaimStore::new());
        store.set_unreachable(true);
        let opened = ClaimStoreJournal::open(
            Arc::new(InMemoryJournal::new()),
            store as Arc<dyn ClaimStore>,
        )
        .await;
        assert!(matches!(opened, Err(ClaimStoreError::Unanswered(_))));
    }
}
