use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use super::held::HeldVouchers;
use super::port::{BatchSettlementBackend, BatchSettlementError, Landed};
use crate::ChannelId;

/// Lands a channel's latest voucher whenever what it holds above what is
/// landed passes a cap (issue #1757): so a node that keeps its claims
/// somewhere a write can be lost loses at most the cap on a channel.
///
/// One settler per network, over that network's receiving half and the
/// vouchers held on its channels. [`CapSettler::pass`] reads only this
/// process's record of what is landed, and reads the chain only for a
/// channel it has no record of or whose record says it is over the cap, so
/// a pass over channels under the cap costs no I/O. Whatever else lands a
/// channel (a sweep, a watcher) only makes the record low, which costs one
/// read before the next landing.
pub struct CapSettler {
    backend: Arc<dyn BatchSettlementBackend>,
    held: Arc<dyn HeldVouchers>,
    cap: u128,
    landed: Mutex<HashMap<ChannelId, u128>>,
}

impl CapSettler {
    /// A settler landing `held`'s vouchers through `backend` once a
    /// channel's unlanded amount passes `cap` base units.
    pub fn new(
        backend: Arc<dyn BatchSettlementBackend>,
        held: Arc<dyn HeldVouchers>,
        cap: u128,
    ) -> CapSettler {
        CapSettler {
            backend,
            held,
            cap,
            landed: Mutex::new(HashMap::new()),
        }
    }

    /// Land every held voucher whose amount above the channel's landed
    /// amount is more than the cap. Returns each landing tried: the
    /// transaction, or why it failed. A failed one is tried again on the
    /// next pass.
    pub async fn pass(&self) -> Vec<Result<Landed, BatchSettlementError>> {
        let mut outcomes = Vec::new();
        for held in self.held.held_vouchers() {
            let channel = held.presentation.channel().clone();
            let amount = held.voucher.cumulative_amount;
            let recorded = self.recorded(&channel);
            if recorded.is_some_and(|landed| !self.over_cap(amount, landed)) {
                continue;
            }
            // No record, or the record says over the cap: read the chain
            // fresh. Restoring an admitted channel only re-reads it, and
            // brings back one this process never admitted.
            let state = match self.backend.restore(held.presentation.clone()).await {
                Ok(state) => state,
                Err(error) => {
                    outcomes.push(Err(error));
                    continue;
                }
            };
            self.record(&channel, state.landed);
            if !self.over_cap(amount, state.landed) {
                continue;
            }
            let landing = self.backend.land(&channel, held.voucher).await;
            if let Ok(landed) = &landing {
                self.record(&channel, landed.state.landed);
            }
            outcomes.push(landing);
        }
        outcomes
    }

    fn over_cap(&self, amount: u128, landed: u128) -> bool {
        amount.saturating_sub(landed) > self.cap
    }

    fn recorded(&self, channel: &ChannelId) -> Option<u128> {
        self.landed
            .lock()
            .expect("cap settler lock")
            .get(channel)
            .copied()
    }

    fn record(&self, channel: &ChannelId, landed: u128) {
        self.landed
            .lock()
            .expect("cap settler lock")
            .insert(channel.clone(), landed);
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
        let node = Arc::new(InMemoryBatchSettlement::new(PayerExit::Close, 3_600));
        let presentation = ChannelPresentation::Solana {
            channel: ChannelId("cap-channel".to_string()),
        };
        node.client_opened(&presentation, VoucherSigner::Solana([0x21; 32]), 10_000);
        let held = Arc::new(RwLock::new(Vec::new()));
        let settler = CapSettler::new(
            Arc::clone(&node) as Arc<dyn BatchSettlementBackend>,
            Arc::clone(&held) as Arc<dyn HeldVouchers>,
            cap,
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

    /// A chain that cannot be read is reported and tried again next pass.
    #[tokio::test]
    async fn a_failed_read_is_reported_and_tried_again() {
        let f = fixture(0);
        f.hold(10);
        f.node.set_unreachable(true);
        assert!(f.settler.pass().await[0].is_err());
        f.node.set_unreachable(false);
        assert!(f.settler.pass().await[0].is_ok());
        assert_eq!(f.landed().await, 10);
    }
}
