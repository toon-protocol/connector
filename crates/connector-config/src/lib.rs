//! Configuration: one typed file, fully validated at boot, held as an
//! immutable value for the process lifetime. See ADR 0001, ADR 0009.
//!
//! There is no environment-variable override layer -- [`Config::load`] reads
//! exactly one file, so there is exactly one place any value comes from.
//! Convenience forms (`[[children]]`) are desugared here, so the rest of the
//! connector only ever sees ordinary [`StaticRoute`]s. Key material is never
//! read into this crate; a [`SecretLocation`] is a pointer (a file path or a
//! KMS identifier), validated for presence but not for content.
//!
//! There is no exception for a peering, and there used to be one: a
//! `[[peers]] credential` held a shared secret this crate read in full. ADR
//! 0060 deleted it -- a peering is proven by a voucher signed by the key its
//! `[[peer_channels]]` row names (ADR 0075), so there is no bearer string left to compare
//! against and none to keep out of a `Debug` rendering. The key is parsed
//! solely to be refused by name ([`PeerRefusal::PeerCredentialRemoved`]).

mod address;
mod batch_settlement;
mod claim_store;
mod client_channel_asset;
mod config;
mod controller_keys;
mod cross_table;
mod denomination;
mod encoding;
mod error;
mod identity;
mod node;
mod operator;
mod pay_channel;
mod peer;
mod peer_channel;
mod peering_asset;
mod route;
mod secret;
mod settlement;
mod x402_row;
mod zk_note;

pub use address::AddressRefusal;
pub use batch_settlement::{
    BatchSettlementRefusal, EvmBatchSettlementConfig, SolanaBatchSettlementConfig,
    BATCH_SETTLEMENT_DELAY_FLOOR_SECS, DEFAULT_BATCH_SETTLEMENT_MIN_DELAY_SECS,
    EVM_BATCH_SETTLEMENT_MAX_WITHDRAW_DELAY_SECS,
};
pub use claim_store::{
    ClaimStoreCap, ClaimStoreConfig, ClaimStoreRefusal, DEFAULT_CLAIM_STORE_SAVE_DEADLINE,
    MAX_CLAIM_STORE_SAVE_DEADLINE_SECS,
};
pub use client_channel_asset::{ClientChannelAssetRefusal, ClientChannelAssets};
pub use config::{parse_socks_proxy, Config, ConfigFileRefusal};
pub use controller_keys::{
    ControllerKey, ControllerKeysFile, ControllerKeysRefusal, DepositLimit, SpendingLimit,
    WriteScope,
};
pub use cross_table::{CrossTableRefusal, PeeringAdmissionRefusal};
pub use denomination::{
    DeclaredToken, DenominationConfig, DenominationRefusal, QuoteLeg, QuotePath, RateRow,
};
pub use error::ConfigError;
pub use identity::{ClientIdentityConfig, ClientIdentityRefusal};
pub use node::{NodeConfig, NodeRefusal};
pub use operator::{OperatorConfig, OperatorRefusal};
pub use pay_channel::{PayChannelConfig, PayChannelRefusal};
pub use peer::{
    is_onion_endpoint, plaintext_permitted, ForwardedClaimEnforcement, PeerCarriage, PeerConfig,
    PeerExposure, PeerRefusal, DEFAULT_MAX_PACKET_AMOUNT, DEFAULT_PEER_TIMEOUT_MS,
};
pub use peer_channel::{PeerChannelConfig, PeerChannelRefusal};
pub use peering_asset::{PeeringAssetRefusal, PeeringAssets};
pub use route::{PeerRouteConfig, RouteRefusal, StaticRoute, TransportPolicy};
pub use secret::{SecretLocation, SignerRefusal};
pub use settlement::{
    EvmSettlementConfig, NetworkTableFamily, SettlementChain, SettlementConfig, SettlementRefusal,
    SolanaSettlementConfig, UnknownSettlementChain, XrplSettlementConfig,
    DEFAULT_XRPL_MAX_FEE_DROPS, DEFAULT_XRPL_MIN_SETTLE_DELAY_SECS,
    DEFAULT_XRPL_REDEMPTION_SAFETY_SECS, XRPL_MIN_SETTLE_DELAY_FLOOR_SECS,
};
pub use zk_note::{
    MinaNetwork, ZkNoteConfig, ZkNoteRefusal, MAX_ALLOWANCE_LIFETIME_SECS, ZK_NOTE_DECIMALS,
};
