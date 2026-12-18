//! The settle cap (issue #1757, ADR 0091 decision 6): what bounds the money a
//! node loses when it dies holding vouchers it had not yet saved anywhere a
//! replacement could read them.
//!
//! A node that keeps its claims in a claim store saves them beside the
//! packet path, and a save can be lost. A voucher that is landed cannot. So
//! [`CapSettler`] lands a channel once what it holds above what is landed
//! passes the cap, and [`CapSettler::admits`] is what the client edge asks
//! before it accepts a voucher: one that would leave more than the cap and
//! its margin unlanded is refused, so a landing that keeps failing, or lags
//! the packets, cannot let the unlanded amount grow without bound.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use super::held::HeldVouchers;
use super::port::{BatchSettlementBackend, BatchSettlementError, Landed};
use crate::ChannelId;

/// The most passes a channel whose chain read or landing keeps failing
/// waits before it is tried again: with a pass a second, about a minute.
pub const MAX_BACKOFF_PASSES: u32 = 60;

/// One network's settle cap, in the base units of its token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettleCap {
    /// A channel holding more than this above what is landed is landed.
    pub cap: u128,
    /// How far past the cap a channel may go while its landing is on its
    /// way: a voucher that would leave more than `cap + refuse_margin`
    /// unlanded is not admitted.
    pub refuse_margin: u128,
}

impl SettleCap {
    /// The most a channel may hold above what is landed.
    pub fn ceiling(&self) -> u128 {
        self.cap.saturating_add(self.refuse_margin)
    }
}

/// A voucher [`CapSettler::admits`] refused: it would leave `unlanded`
/// above what is landed, more than the `ceiling`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverCeiling {
    pub unlanded: u128,
    pub ceiling: u128,
}

/// Lands a channel's latest voucher whenever what it holds above what is
/// landed passes a cap (issue #1757): so a node that keeps its claims
/// somewhere a write can be lost loses at most the cap and its margin on a
/// channel.
///
/// One settler per network, over that network's receiving half and the
/// vouchers held on its channels. [`CapSettler::pass`] reads only this
/// process's record of what is landed, and reads the chain only for a
/// channel it has no record of or whose record says it is over the cap, so
/// a pass over channels under the cap costs no I/O. Whatever else lands a
/// channel (a sweep, a watcher) only makes the record low, which costs one
/// read before the next landing. A channel whose read or landing fails is
/// tried again after 1, 3, 7, ... passes, up to [`MAX_BACKOFF_PASSES`].
pub struct CapSettler {
    backend: Arc<dyn BatchSettlementBackend>,
    held: Arc<dyn HeldVouchers>,
    limits: SettleCap,
    channels: Mutex<HashMap<ChannelId, Record>>,
}

/// What a settler knows of one channel.
#[derive(Debug, Default, Clone, Copy)]
struct Record {
    /// What is landed, as last read or landed by this settler.
    landed: Option<u128>,
    /// Failed tries in a row.
    failures: u32,
    /// Passes left to skip before the next try.
    skip: u32,
}

/// The settler's map is held for one lookup or update of plain data and
/// never across an await, so no holder can panic and leave it poisoned.
const RECORDS_LOCK: &str = "the cap settler's records are held only for one map operation, \
                            which does not panic";

impl CapSettler {
    /// A settler landing `held`'s vouchers through `backend` once a
    /// channel's unlanded amount passes `limits.cap` base units.
    pub fn new(
        backend: Arc<dyn BatchSettlementBackend>,
        held: Arc<dyn HeldVouchers>,
        limits: SettleCap,
    ) -> CapSettler {
        CapSettler {
            backend,
            held,
            limits,
            channels: Mutex::new(HashMap::new()),
        }
    }

    /// Whether a voucher of `cumulative` on `channel` may be accepted: not
    /// when it would leave more than the cap and its margin above what this
    /// settler knows is landed. A channel it has no record of counts as
    /// nothing landed, until its first pass reads the chain: refusing then
    /// is the safe answer, and lasts one pass.
    pub fn admits(&self, channel: &ChannelId, cumulative: u128) -> Result<(), OverCeiling> {
        let landed = self.record(channel).landed.unwrap_or(0);
        let unlanded = cumulative.saturating_sub(landed);
        let ceiling = self.limits.ceiling();
        if unlanded > ceiling {
            return Err(OverCeiling { unlanded, ceiling });
        }
        Ok(())
    }

    /// Land every held voucher whose amount above the channel's landed
    /// amount is more than the cap. Returns each landing tried: the
    /// transaction, or why it failed. A failed one is tried again once its
    /// backoff has passed.
    pub async fn pass(&self) -> Vec<Result<Landed, BatchSettlementError>> {
        let mut outcomes = Vec::new();
        for held in self.held.held_vouchers() {
            let channel = held.presentation.channel().clone();
            let amount = held.voucher.cumulative_amount;
            let record = self.record(&channel);
            if record.skip > 0 {
                self.update(&channel, |record| record.skip -= 1);
                continue;
            }
            if record
                .landed
                .is_some_and(|landed| !self.over_cap(amount, landed))
            {
                continue;
            }
            // No record, or the record says over the cap: read the chain
            // fresh. Restoring an admitted channel only re-reads it, and
            // brings back one this process never admitted.
            let state = match self.backend.restore(held.presentation.clone()).await {
                Ok(state) => state,
                Err(error) => {
                    self.failed(&channel);
                    outcomes.push(Err(error));
                    continue;
                }
            };
            self.landed(&channel, state.landed);
            if !self.over_cap(amount, state.landed) {
                continue;
            }
            let landing = self.backend.land(&channel, held.voucher).await;
            match &landing {
                Ok(landed) => self.landed(&channel, landed.state.landed),
                Err(_) => self.failed(&channel),
            }
            outcomes.push(landing);
        }
        outcomes
    }

    fn over_cap(&self, amount: u128, landed: u128) -> bool {
        amount.saturating_sub(landed) > self.limits.cap
    }

    fn record(&self, channel: &ChannelId) -> Record {
        self.channels
            .lock()
            .expect(RECORDS_LOCK)
            .get(channel)
            .copied()
            .unwrap_or_default()
    }

    fn update(&self, channel: &ChannelId, change: impl FnOnce(&mut Record)) {
        change(
            self.channels
                .lock()
                .expect(RECORDS_LOCK)
                .entry(channel.clone())
                .or_default(),
        );
    }

    /// The chain answered: `landed` is landed, and the backoff is over.
    fn landed(&self, channel: &ChannelId, landed: u128) {
        self.update(channel, |record| {
            *record = Record {
                landed: Some(landed),
                ..Record::default()
            }
        });
    }

    /// A read or landing failed: skip the channel for twice as many passes
    /// as last time, plus one, up to [`MAX_BACKOFF_PASSES`].
    fn failed(&self, channel: &ChannelId) {
        self.update(channel, |record| {
            record.failures = record.failures.saturating_add(1);
            record.skip = 2u32
                .saturating_pow(record.failures)
                .saturating_sub(1)
                .min(MAX_BACKOFF_PASSES);
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::RwLock;

    use super::*;
    use crate::batch::{
        ChannelPresentation, HeldVoucher, InMemoryBatchSettlement, PayerExit, Voucher,
        VoucherSigner,
    };

    struct Fixture {
        node: Arc<InMemoryBatchSettlement>,
        held: Arc<RwLock<Vec<HeldVoucher>>>,
        presentation: ChannelPresentation,
        settler: CapSettler,
    }

    fn fixture(cap: u128) -> Fixture {
        fixture_with(SettleCap {
            cap,
            refuse_margin: 0,
        })
    }

    fn fixture_with(limits: SettleCap) -> Fixture {
        let node = Arc::new(InMemoryBatchSettlement::new(PayerExit::Close, 3_600));
        let presentation = ChannelPresentation::Solana {
            channel: ChannelId("cap-channel".to_string()),
        };
        node.client_opened(&presentation, VoucherSigner::Solana([0x21; 32]), 10_000);
        let held = Arc::new(RwLock::new(Vec::new()));
        let settler = CapSettler::new(
            Arc::clone(&node) as Arc<dyn BatchSettlementBackend>,
            Arc::clone(&held) as Arc<dyn HeldVouchers>,
            limits,
        );
        Fixture {
            node,
            held,
            presentation,
            settler,
        }
    }

    impl Fixture {
        fn hold(&self, amount: u128) {
            *self.held.write().unwrap() = vec![HeldVoucher {
                presentation: self.presentation.clone(),
                voucher: Voucher {
                    cumulative_amount: amount,
                    signature: vec![0x5a; 64],
                },
            }];
        }

        async fn landed(&self) -> u128 {
            self.node
                .restore(self.presentation.clone())
                .await
                .expect("the channel")
                .landed
        }
    }

    /// AC: settlement fires when the unsettled amount passes the cap, and
    /// not before.
    #[tokio::test]
    async fn a_channel_is_landed_once_its_unlanded_amount_passes_the_cap() {
        let f = fixture(100);
        f.hold(100);
        assert!(f.settler.pass().await.is_empty(), "100 unlanded is the cap");
        assert_eq!(f.landed().await, 0);

        f.hold(101);
        let landed = f.settler.pass().await;
        assert_eq!(landed.len(), 1);
        assert_eq!(landed[0].as_ref().expect("landed").state.landed, 101);
        assert_eq!(f.landed().await, 101);

        f.hold(201);
        assert!(f.settler.pass().await.is_empty(), "100 above what landed");
        f.hold(202);
        f.settler.pass().await;
        assert_eq!(f.landed().await, 202);
    }

    /// A pass over channels under the cap reads the chain only for a channel
    /// it has no record of.
    #[tokio::test]
    async fn a_pass_under_the_cap_reads_the_chain_once_a_channel() {
        let f = fixture(1_000);
        f.hold(10);
        f.settler.pass().await;
        let reads = f.node.reads();
        f.hold(900);
        f.settler.pass().await;
        f.settler.pass().await;
        assert_eq!(f.node.reads(), reads);
    }

    /// A channel landed by someone else since the record is read fresh
    /// before landing, so the cap counts from what is landed now.
    #[tokio::test]
    async fn the_cap_counts_from_what_the_chain_has_landed() {
        let f = fixture(100);
        f.hold(50);
        f.settler.pass().await;
        // A sweep lands 150 behind the settler's back.
        f.node
            .land(
                f.presentation.channel(),
                Voucher {
                    cumulative_amount: 150,
                    signature: vec![0x5a; 64],
                },
            )
            .await
            .expect("the sweep lands");
        f.hold(200);
        assert!(
            f.settler.pass().await.is_empty(),
            "50 above 150 is under the cap"
        );
        assert_eq!(f.landed().await, 150);
    }

    /// A chain that cannot be read is reported and tried again, after a
    /// pass's wait.
    #[tokio::test]
    async fn a_failed_read_is_reported_and_tried_again() {
        let f = fixture(0);
        f.hold(10);
        f.node.set_unreachable(true);
        assert!(f.settler.pass().await[0].is_err());
        f.node.set_unreachable(false);
        assert!(f.settler.pass().await.is_empty(), "one pass's wait");
        assert!(f.settler.pass().await[0].is_ok());
        assert_eq!(f.landed().await, 10);
    }

    /// A channel whose chain read keeps failing is asked again after one
    /// pass, then three, then seven, doubling up to [`MAX_BACKOFF_PASSES`]:
    /// a dead RPC is not called every second.
    #[tokio::test]
    async fn a_channel_whose_read_keeps_failing_is_tried_less_and_less_often() {
        let f = fixture(0);
        f.hold(10);
        f.node.set_unreachable(true);
        let mut tried = Vec::new();
        for pass in 0..250 {
            let reads = f.node.reads();
            f.settler.pass().await;
            if f.node.reads() > reads {
                tried.push(pass);
            }
        }
        assert_eq!(MAX_BACKOFF_PASSES, 60);
        assert_eq!(tried, [0, 2, 6, 14, 30, 62, 123, 184, 245]);
    }

    /// Once the chain answers again, the channel is landed and its backoff
    /// forgotten.
    #[tokio::test]
    async fn a_channel_that_reads_again_is_landed_and_tried_every_pass() {
        let f = fixture(0);
        f.hold(10);
        f.node.set_unreachable(true);
        f.settler.pass().await;
        f.node.set_unreachable(false);
        assert!(
            f.settler.pass().await.is_empty(),
            "the pass after a failure waits"
        );
        assert!(f.settler.pass().await[0].is_ok());
        f.hold(20);
        assert!(f.settler.pass().await[0].is_ok(), "no backoff is left");
        assert_eq!(f.landed().await, 20);
    }

    /// The client edge asks before it accepts a voucher: one that would
    /// leave more than the cap and its margin unlanded is refused, counted
    /// from what this settler knows is landed (nothing, before it knows).
    #[tokio::test]
    async fn a_voucher_past_the_cap_and_its_margin_is_not_admitted() {
        let f = fixture_with(SettleCap {
            cap: 100,
            refuse_margin: 50,
        });
        let channel = f.presentation.channel().clone();
        assert_eq!(f.settler.admits(&channel, 150), Ok(()));
        assert_eq!(
            f.settler.admits(&channel, 151),
            Err(OverCeiling {
                unlanded: 151,
                ceiling: 150
            })
        );
        f.hold(120);
        f.settler.pass().await;
        assert_eq!(f.landed().await, 120);
        assert_eq!(f.settler.admits(&channel, 270), Ok(()));
        assert_eq!(
            f.settler.admits(&channel, 271),
            Err(OverCeiling {
                unlanded: 151,
                ceiling: 150
            })
        );
    }
}
