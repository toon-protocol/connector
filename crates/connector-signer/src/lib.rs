//! Signing (ADR 0001; ADR 0012, as superseded by issue #556 -- see that
//! ADR's own superseding note).
//!
//! This crate is the connector's sole owner of key handling: the [`Signer`]
//! port with its [`LocalSigner`] and [`KmsSigner`] implementations. No other
//! crate in this workspace holds key material or performs a signing
//! operation directly -- anything that needs to sign a claim or a
//! settlement transaction takes a `&dyn Signer`. It is also where a claim's
//! signature is checked: every claim is an x402 `batch-settlement` voucher
//! (ADR 0074, ADR 0075), and each chain's voucher is one [`VoucherScheme`]
//! (spec #1685; EVM's is [`EvmVoucherScheme`]): its wire spelling, its
//! signature, its channel id, its verification against the signer the chain
//! records, and its claim-state challenge. Verifying needs no key material,
//! only the signer a channel names; encoding an outbound voucher takes a
//! signer port. TOON's own
//! balance-proof claim and its verification are deleted (ADR 0075, issue
//! #1385). [`verify`] is unrelated: it is the `Signer` contract suite's own
//! "a signature recovers to its signer's own public key" check
//! (`src/contract.rs`).
//!
//! Every key file a config names is read here ([`read_secret_key_file`]), so
//! no other crate reads a secret: `[signer]`, each settlement key, and the
//! claim store's caller key ([`IcCallerKey::from_key_file`], issue #1757).
//!
//! A zk edge's Mina state key (ADR 0080) is here too, as [`ZkStateSigner`]:
//! read from its key file, held, and used to sign successor states, exposing
//! nothing but its public half and that one operation.
//!
//! Deliberately absent, per ADR 0012: mnemonic recovery, seed management,
//! human wallet authentication, a wallet database, and any fraud or
//! anomaly rule engine. Those invariants are enforced elsewhere, by
//! watermarks and signature verification on the packet plane.
//!
//! Also deliberately absent as of ADR 0046 (issue #1074): NIP-01 event
//! signing. This crate held one function for it, `sign_ilp_peer_info`, and one
//! event kind, `ILP_PEER_INFO_KIND` (10032) -- the connector's own announce.
//! A connector answers when asked and never announces, so there is no event
//! for it to author, and the BIP-340 Schnorr machinery that signed one is gone
//! with it. `nip59` remains: wrapping a claim to a receiver is not announcing.
//!
//! ADR 0012 also named a treasury component (`Treasury`/`ChainClient`) that
//! spends and reports a balance through a `Signer`. It never had a caller
//! outside its own `#[cfg(test)]` module on any running node -- the real,
//! wired collateral path is `connector-settlement`'s settlement port
//! (constructed in `connector-cli::runtime` and integration-tested against a
//! real chain). Issue #556 removed it, on
//! ADR 0033's own precedent that a component whose job is already done
//! elsewhere is removed rather than restated.

mod address;
mod claim_state_challenge;
mod crypto;
mod ed25519_signer;
mod eip712;
mod error;
pub mod giftwrap;
mod ic_caller;
mod key_file;
mod kms;
mod local;
pub mod nip59;
mod signer;
mod voucher_scheme;
mod voucher_signature;
mod xrpl;
mod zk_state;

pub use address::{derive_evm_address, to_hex, Address};
pub use claim_state_challenge::{
    evm_voucher_claim_state_challenge_digest, solana_voucher_claim_state_challenge_message,
    verify_evm_voucher_claim_state_challenge, verify_solana_voucher_claim_state_challenge,
};
pub use ed25519_signer::{Ed25519Signer, LocalEd25519Signer};
pub use error::SignerError;
pub use giftwrap::GiftWrapError;
pub use ic_caller::IcCallerKey;
pub use key_file::{read_secret_key_file, KeyFileError};
pub use kms::{InMemoryKmsBackend, KmsBackend, KmsSigner};
pub use local::LocalSigner;
pub use nip59::{unwrap_claim, wrap_claim, Nip59Error, WrappedClaim};
pub use signer::{verify, PublicKeyBytes, Signature, Signer};
pub use voucher_scheme::{
    EvmVoucherScheme, ParsedEvmVoucher, ParsedSolanaVoucher, ParsedXrplVoucher,
    RecordedSolanaChannel, SolanaChannelSeeds, SolanaVoucherDomain, SolanaVoucherScheme,
    VoucherRefusal, VoucherScheme, XrplChannelParts, XrplVoucherDomain, XrplVoucherScheme,
};
pub use voucher_signature::{
    evm_batch_channel_id, evm_voucher_digest, evm_voucher_signer, solana_voucher_message,
    verify_evm_voucher, verify_solana_voucher, BatchChannelConfig, BatchSettlementDomain,
    VoucherSignature, SOLANA_VOUCHER_PREFIX, X402_BATCH_SETTLEMENT_ADDRESS,
    X402_BATCH_SETTLEMENT_EIP712_NAME, X402_BATCH_SETTLEMENT_EIP712_VERSION,
};
pub use xrpl::{
    checked_drops, decode_xrpl_classic_address, sha512_half, verify_xrpl_claim,
    verify_xrpl_signature, verify_xrpl_voucher_claim_state_challenge, xrpl_account_id,
    xrpl_channel_id, xrpl_claim_message, xrpl_classic_address, xrpl_family_seed,
    xrpl_voucher_claim_state_challenge_message, XrplAlgorithm, XrplError, XrplSigner,
    XRPL_CLAIM_PREFIX, XRPL_CLAIM_STATE_CHALLENGE_TAG, XRPL_ED25519_PREFIX, XRPL_MAX_DROPS,
};
pub use zk_state::{ZkStateKeyError, ZkStateSigner};

#[cfg(test)]
mod contract;
