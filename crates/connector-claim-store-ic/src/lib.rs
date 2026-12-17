//! The claim store as a canister (issue #1757, ADR 0091): the real
//! [`ClaimStore`], calling the two methods of the store's Candid interface
//! the connector needs (`vendor/claim-store/claim-store.did`) as the
//! machine's key.
//!
//! **Who calls.** The store takes writes only from keys it trusts. The
//! connector calls as an [`IcCallerKey`]: the machine's secp256k1 key, whose
//! principal is the self-authenticating one of its even-y point. The key's
//! secret stays in `connector-signer`; this crate only asks it to sign.
//!
//! **What it costs.** A save is an update call, answered once the subnet
//! agrees, a few seconds; it is never on a packet's path
//! ([`connector_runtime::ClaimStoreJournal`] sends them from its own task).
//! Reading every claim is one query.

use std::time::Duration;

use async_trait::async_trait;
use candid::{decode_one, encode_one, CandidType, Deserialize, Principal};
use connector_runtime::{ClaimStore, ClaimStoreError, SaveRefusal, StoredClaim};
use connector_signer::IcCallerKey;
use ic_agent::agent::EnvelopeContent;
use ic_agent::identity::{Identity, Signature};
use ic_agent::Agent;
use serde_bytes::ByteBuf;
use thiserror::Error;
use url::Url;

/// How long a save may take before it is reported unanswered and retried.
const CALL_DEADLINE: Duration = Duration::from_secs(60);
/// How long a read may take: a query is answered by one node.
const QUERY_DEADLINE: Duration = Duration::from_secs(20);

/// `Claim` in `claim-store.did`: what the connector saves.
#[derive(CandidType, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    pub channel: String,
    pub cumulative: u128,
    pub claim: ByteBuf,
}

/// `SavedClaim` in `claim-store.did`: a claim as the store keeps it.
#[derive(CandidType, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct SavedClaim {
    pub channel: String,
    pub cumulative: u128,
    pub claim: ByteBuf,
    pub saved_at: u64,
    pub vm: u64,
}

/// `ClaimRefusal` in `claim-store.did`.
#[derive(CandidType, Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum ClaimRefusal {
    NotTrusted,
    NotHigher { held: u128 },
    TooLarge,
    TooMany,
}

/// `save_claim`'s answer: `variant { Ok; Err : ClaimRefusal }`.
pub type SaveReply = Result<(), ClaimRefusal>;

impl From<ClaimRefusal> for SaveRefusal {
    fn from(refusal: ClaimRefusal) -> SaveRefusal {
        match refusal {
            ClaimRefusal::NotTrusted => SaveRefusal::NotTrusted,
            ClaimRefusal::NotHigher { held } => SaveRefusal::NotHigher { held },
            ClaimRefusal::TooLarge => SaveRefusal::TooLarge,
            ClaimRefusal::TooMany => SaveRefusal::TooMany,
        }
    }
}

impl From<StoredClaim> for Claim {
    fn from(claim: StoredClaim) -> Claim {
        Claim {
            channel: claim.channel,
            cumulative: claim.cumulative,
            claim: ByteBuf::from(claim.claim),
        }
    }
}

impl From<SavedClaim> for StoredClaim {
    fn from(saved: SavedClaim) -> StoredClaim {
        StoredClaim {
            channel: saved.channel,
            cumulative: saved.cumulative,
            claim: saved.claim.into_vec(),
        }
    }
}

/// The principal `key` calls as: what an operator gives the store to trust.
pub fn caller_principal(key: &IcCallerKey) -> Principal {
    Principal::self_authenticating(key.public_key_der())
}

/// An [`IcCallerKey`] as an IC agent's identity.
pub struct CallerIdentity(pub IcCallerKey);

impl Identity for CallerIdentity {
    fn sender(&self) -> Result<Principal, String> {
        Ok(caller_principal(&self.0))
    }

    fn public_key(&self) -> Option<Vec<u8>> {
        Some(self.0.public_key_der().to_vec())
    }

    fn sign(&self, content: &EnvelopeContent) -> Result<Signature, String> {
        self.sign_arbitrary(&content.to_request_id().signable())
    }

    fn sign_arbitrary(&self, content: &[u8]) -> Result<Signature, String> {
        Ok(Signature {
            public_key: self.public_key(),
            signature: Some(self.0.sign(content).to_vec()),
            delegations: None,
        })
    }
}

/// Why the claim store could not be reached at boot.
#[derive(Debug, Error)]
pub enum ConnectError {
    #[error("claim store canister id '{0}' is not a principal")]
    CanisterId(String),
    #[error("the IC network at '{url}' could not be reached: {reason}")]
    Unreachable { url: String, reason: String },
}

/// The claim store canister, called as one key.
pub struct IcClaimStore {
    agent: Agent,
    canister: Principal,
}

impl std::fmt::Debug for IcClaimStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IcClaimStore")
            .field("canister", &self.canister.to_text())
            .finish_non_exhaustive()
    }
}

impl IcClaimStore {
    /// An agent for `canister` on the IC network at `url`, calling as `key`.
    /// A loopback network's root key is fetched from it; any other network's
    /// is mainnet's, which the agent carries.
    pub async fn connect(
        url: &Url,
        canister: &str,
        key: IcCallerKey,
    ) -> Result<IcClaimStore, ConnectError> {
        let canister = Principal::from_text(canister)
            .map_err(|_| ConnectError::CanisterId(canister.to_string()))?;
        let unreachable = |reason: String| ConnectError::Unreachable {
            url: url.to_string(),
            reason,
        };
        let agent = Agent::builder()
            .with_url(url.as_str())
            .with_identity(CallerIdentity(key))
            .with_max_polling_time(CALL_DEADLINE)
            .build()
            .map_err(|error| unreachable(error.to_string()))?;
        if is_loopback(url) {
            tokio::time::timeout(QUERY_DEADLINE, agent.fetch_root_key())
                .await
                .map_err(|_| unreachable("no answer".to_string()))?
                .map_err(|error| unreachable(error.to_string()))?;
        }
        Ok(IcClaimStore { agent, canister })
    }
}

fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(host)) => host == "localhost",
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

fn unanswered(error: impl std::fmt::Display) -> ClaimStoreError {
    ClaimStoreError::Unanswered(error.to_string())
}

#[async_trait]
impl ClaimStore for IcClaimStore {
    async fn save(&self, claim: StoredClaim) -> Result<(), ClaimStoreError> {
        let arg = encode_one(Claim::from(claim)).map_err(unanswered)?;
        let call = self
            .agent
            .update(&self.canister, "save_claim")
            .with_arg(arg)
            .call_and_wait();
        let reply = tokio::time::timeout(CALL_DEADLINE, call)
            .await
            .map_err(|_| unanswered("no answer in time"))?
            .map_err(unanswered)?;
        decode_one::<SaveReply>(&reply)
            .map_err(unanswered)?
            .map_err(|refusal| ClaimStoreError::Refused(refusal.into()))
    }

    async fn claims(&self) -> Result<Vec<StoredClaim>, ClaimStoreError> {
        let arg = candid::encode_args(()).map_err(unanswered)?;
        let call = self
            .agent
            .query(&self.canister, "claims")
            .with_arg(arg)
            .call();
        let reply = tokio::time::timeout(QUERY_DEADLINE, call)
            .await
            .map_err(|_| unanswered("no answer in time"))?
            .map_err(unanswered)?;
        let saved: Vec<SavedClaim> = decode_one(&reply).map_err(unanswered)?;
        Ok(saved.into_iter().map(StoredClaim::from).collect())
    }
}
