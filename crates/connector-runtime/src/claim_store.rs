//! The claim store (issue #1757): where a connector that keeps nothing on
//! disk saves its latest claim on each channel, and where a connector on a
//! fresh machine reads them back before it serves.
//!
//! [`ClaimStore`] is the port. A claim holds no secret -- its payer signed
//! it and only its payee can redeem it -- so a store may show every claim to
//! anyone; what it must uphold is that a claim it keeps for a channel is
//! replaced only by a **higher** cumulative amount, so a late or replayed
//! write never takes the connector back. [`InMemoryClaimStore`] is the fake
//! (ADR 0007), held to [`assert_upholds_the_claim_store_contract`]; the real
//! store is a canister, reached through `connector-claim-store-ic`.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use connector_domain::JournalEntry;
use thiserror::Error;
use tokio::sync::Notify;

use crate::journal::{decode_line, encode_line, Journal, JournalError};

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
}

/// Where a connector keeps its latest claim on each channel (issue #1757).
#[async_trait]
pub trait ClaimStore: Send + Sync {
    /// Keep `claim` for its channel, if it is higher than the one kept.
    /// A claim not higher is refused with [`SaveRefusal::NotHigher`], naming
    /// what is held, and changes nothing.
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
    attempts: Mutex<Vec<StoredClaim>>,
}

impl InMemoryClaimStore {
    pub fn new() -> InMemoryClaimStore {
        InMemoryClaimStore::default()
    }

    /// Make every call fail unanswered (`true`), as a store that cannot be
    /// reached does, or answer again (`false`).
    pub fn set_unreachable(&self, unreachable: bool) {
        self.unreachable.store(unreachable, Ordering::SeqCst);
    }

    /// Every claim this store was sent and answered, kept or refused, in
    /// order: what a test reads to show a lower claim was never sent.
    pub fn attempts(&self) -> Vec<StoredClaim> {
        self.attempts.lock().expect("claim store lock").clone()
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
        self.attempts
            .lock()
            .expect("claim store lock")
            .push(claim.clone());
        let mut claims = self.claims.lock().expect("claim store lock");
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
            .expect("claim store lock")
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

/// A [`Journal`] that also saves each channel's latest accepted claim to a
/// [`ClaimStore`], and on open reads every stored claim back into its replay
/// (issue #1757). It wraps the client edge's journal: the claim gate writes
/// and replays through it unchanged.
///
/// **What is saved.** For each batch-settlement channel, its latest
/// [`JournalEntry::InboundClaimAccepted`], together with the channel's
/// [`JournalEntry::BatchChannelAdmitted`] -- the two journal lines, as the
/// claim's bytes -- so a connector on an empty disk replays a channel it
/// never admitted itself, presentation and all. A key with no presentation
/// (a zk allowance's) is not a channel any chain lands and is not saved.
///
/// **When.** An append is durable once the wrapped journal says so, as
/// before; the save follows on [`Self::write_pending`], which a writer task
/// runs ([`Self::spawn_writer`]). Only each channel's highest unsaved claim
/// is sent. A claim not higher than what the store is known to hold is
/// never sent, so a rolled-back watermark is never written back over a
/// higher stored one. A write that fails is tried again on the next pass;
/// what a dead machine had not saved is bounded by the settle cap.
pub struct ClaimStoreJournal {
    inner: Arc<dyn Journal>,
    store: Arc<dyn ClaimStore>,
    restored: Vec<JournalEntry>,
    mirror: Mutex<Mirror>,
    wake: Notify,
}

#[derive(Default)]
struct Mirror {
    /// Each batch channel's `batch_channel_admitted` line's entry.
    presentations: HashMap<String, Vec<u8>>,
    /// The highest cumulative amount the store is known to hold, by channel.
    held: HashMap<String, u128>,
    /// The highest claim not yet saved, by channel.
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
                cumulative_amount,
                ..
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
                let admitted = JournalEntry::BatchChannelAdmitted {
                    channel_id: channel_id.clone(),
                    presentation: presentation.clone(),
                };
                let claim = format!("{}\n{}", encode_line(&admitted), encode_line(entry));
                self.pending.insert(
                    channel_id.clone(),
                    StoredClaim {
                        channel: channel_id.clone(),
                        cumulative: *cumulative_amount,
                        claim: claim.into_bytes(),
                    },
                );
            }
            _ => {}
        }
    }

    /// The store holds at least `held` for `channel`: drop a queued claim
    /// it already covers.
    fn holds(&mut self, channel: &str, held: u128) {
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
    /// Claims left for the next pass: the store did not answer, or does not
    /// trust this connector's key yet, or keeps no more channels.
    pub retrying: usize,
    /// Claims the store refused as too large, dropped.
    pub dropped: usize,
}

impl ClaimStoreJournal {
    /// Wrap `inner`, reading back every claim `store` holds first. A store
    /// that does not answer, or holds a claim this build cannot read, is an
    /// error: a connector must not serve from an empty replay when its
    /// claims are only somewhere it could not read.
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
        for claim in stored {
            let entries = read_back(&claim)?;
            for entry in &entries {
                mirror.observe(entry);
            }
            mirror.holds(&claim.channel, claim.cumulative);
            restored.extend(entries);
        }
        let local = inner
            .read_all()
            .map_err(|error| ClaimStoreError::Unreadable {
                channel: String::new(),
                reason: format!("the wrapped journal could not be read: {error}"),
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

    /// Send every pending claim to the store, once each.
    pub async fn write_pending(&self) -> WritePass {
        let pending: Vec<StoredClaim> = {
            let mut mirror = self.mirror.lock().expect("claim store mirror lock");
            std::mem::take(&mut mirror.pending).into_values().collect()
        };
        let mut pass = WritePass::default();
        for claim in pending {
            let channel = claim.channel.clone();
            let cumulative = claim.cumulative;
            let outcome = self.store.save(claim.clone()).await;
            let mut mirror = self.mirror.lock().expect("claim store mirror lock");
            match outcome {
                Ok(()) => {
                    pass.saved += 1;
                    mirror.holds(&channel, cumulative);
                }
                Err(ClaimStoreError::Refused(SaveRefusal::NotHigher { held })) => {
                    pass.held_already += 1;
                    mirror.holds(&channel, held);
                }
                Err(ClaimStoreError::Refused(SaveRefusal::TooLarge)) => {
                    pass.dropped += 1;
                    tracing::error!(
                        channel,
                        cumulative = %cumulative,
                        "the claim store refused a claim as too large; it is not saved, and \
                         only settling protects it"
                    );
                }
                Err(error) => {
                    pass.retrying += 1;
                    tracing::warn!(channel, %error, "a claim was not saved; trying again");
                    // A higher claim queued meanwhile supersedes this one.
                    mirror.pending.entry(channel).or_insert(claim);
                }
            }
        }
        pass
    }

    /// Run [`Self::write_pending`] whenever a claim is appended, and every
    /// `retry_every` while one is left over. Spawned for the life of the
    /// process.
    pub fn spawn_writer(self: &Arc<Self>, retry_every: Duration) -> tokio::task::JoinHandle<()> {
        let journal = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                let _ = tokio::time::timeout(retry_every, journal.wake.notified()).await;
                journal.write_pending().await;
            }
        })
    }
}

/// A stored claim's journal lines, checked against what the store says it
/// is: the channel's admission, then its accepted claim, of the stored
/// channel and amount.
fn read_back(claim: &StoredClaim) -> Result<Vec<JournalEntry>, ClaimStoreError> {
    let unreadable = |reason: String| ClaimStoreError::Unreadable {
        channel: claim.channel.clone(),
        reason,
    };
    let text = std::str::from_utf8(&claim.claim)
        .map_err(|_| unreadable("its bytes are not journal lines".to_string()))?;
    let entries = text
        .lines()
        .map(decode_line)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| unreadable(error.to_string()))?;
    match entries.as_slice() {
        [JournalEntry::BatchChannelAdmitted {
            channel_id: admitted,
            ..
        }, JournalEntry::InboundClaimAccepted {
            channel_id,
            cumulative_amount,
            ..
        }] if *admitted == claim.channel
            && *channel_id == claim.channel
            && *cumulative_amount == claim.cumulative =>
        {
            Ok(entries)
        }
        _ => Err(unreadable(
            "it is not this channel's admission and its claim of the stored amount".to_string(),
        )),
    }
}

impl Journal for ClaimStoreJournal {
    fn append(&self, entry: &JournalEntry) -> Result<(), JournalError> {
        self.append_batch(std::slice::from_ref(entry))
    }

    fn append_batch(&self, entries: &[JournalEntry]) -> Result<(), JournalError> {
        self.inner.append_batch(entries)?;
        let mut mirror = self.mirror.lock().expect("claim store mirror lock");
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
    /// connector accepts below what its dead predecessor saved.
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
            [(CHANNEL.to_string(), 300)],
            "nothing more was sent"
        );

        fresh.append(&accepted(CHANNEL, 350)).unwrap();
        fresh.write_pending().await;
        assert_eq!(
            sent(&store),
            [(CHANNEL.to_string(), 300), (CHANNEL.to_string(), 350)]
        );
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
            [(CHANNEL.to_string(), 100), (CHANNEL.to_string(), 180)]
        );
    }

    /// A stored claim this build cannot read back refuses the open: serving
    /// from a replay that silently lost a channel would forget a claim.
    #[tokio::test]
    async fn a_stored_claim_that_does_not_read_back_refuses_the_open() {
        let lines = |entries: &[JournalEntry]| {
            entries
                .iter()
                .map(encode_line)
                .collect::<Vec<_>>()
                .join("\n")
                .into_bytes()
        };
        for (cumulative, claim) in [
            (100, b"not a journal line".to_vec()),
            (100, lines(&[accepted(CHANNEL, 100)])),
            (999, lines(&[admitted(CHANNEL), accepted(CHANNEL, 100)])),
            (
                100,
                lines(&[admitted("evm:0xbbbb"), accepted("evm:0xbbbb", 100)]),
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
            assert!(
                matches!(opened, Err(ClaimStoreError::Unreadable { ref channel, .. }) if channel == CHANNEL),
                "{:?}",
                opened.err()
            );
        }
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
