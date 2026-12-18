//! `[claim_store]`: the opt-in table that keeps a node's claims in a claim
//! store canister rather than only on its own disk (issue #1757, ADR 0091).
//!
//! It names the IC network and the canister, the file holding the key the
//! node calls the store as -- mounted by whatever runs the node, never one
//! the node made -- how long one save may take, and each settlement table's
//! **settle cap**: the most a channel may hold above what is landed on chain
//! before the node lands it, in that table's token's base units, and the
//! margin past it at which the node stops accepting vouchers on the channel.
//! Absent, the node is exactly what it was: its claims are only in its
//! journal.
//!
//! A node with `[claim_store]` is one a replacement machine with an empty
//! disk must be able to take over, so the table is refused beside anything
//! that keeps state only on disk or only in memory (ADR 0091 decision 8):
//! `[operator]` (its writes add peers and routes at runtime, open outbound
//! channels, and count a controller's spending on disk), `[[pay_channels]]`
//! (an outbound channel's signed watermark lives in a journal on disk) and
//! `[zk_note]` (an allowance's spend is a journal entry the store does not
//! keep).

use std::path::PathBuf;
use std::time::Duration;

use ic_principal::Principal;
use serde::Deserialize;
use thiserror::Error;
use url::Url;

use crate::error::ConfigError;
use crate::settlement::SettlementConfig;

/// How long one save may take when `save_deadline_secs` is not written.
pub const DEFAULT_CLAIM_STORE_SAVE_DEADLINE: Duration = Duration::from_secs(15);
/// The longest `save_deadline_secs` may be: an update call that has not
/// answered in a minute is not going to.
pub const MAX_CLAIM_STORE_SAVE_DEADLINE_SECS: u64 = 60;

/// Every way the `[claim_store]` rules refuse a config.
#[derive(Debug, Error)]
pub enum ClaimStoreRefusal {
    #[error("[claim_store] ic_url '{value}' is not an http or https URL")]
    IcUrlInvalid { value: String },

    #[error("[claim_store] canister_id '{value}' is not a canister id: {reason}")]
    CanisterIdInvalid { value: String, reason: String },

    #[error("[claim_store] key_file '{}' does not exist or is not a file", .0.display())]
    KeyFileNotFound(PathBuf),

    #[error(
        "[claim_store] save_deadline_secs is {value}: it must be between 1 and \
         {MAX_CLAIM_STORE_SAVE_DEADLINE_SECS}"
    )]
    SaveDeadlineOutOfRange { value: u64 },

    #[error(
        "[[claim_store.caps]] amount '{value}' for '{settlement}' is not a whole number of base \
         units"
    )]
    CapAmountInvalid { settlement: String, value: String },

    #[error(
        "[[claim_store.caps]] names settlement '{settlement}', which is no [settlement.*] table \
         of this node's"
    )]
    CapForNoSettlement { settlement: String },

    #[error("[[claim_store.caps]] names settlement '{settlement}' twice")]
    CapNamedTwice { settlement: String },

    #[error(
        "[settlement.{settlement}] has no [[claim_store.caps]] row: a node keeping its claims \
         in a claim store lands every network's channels past a cap of that network's own \
         token, so each settlement table needs one"
    )]
    CapMissing { settlement: String },

    #[error(
        "[claim_store] is refused beside {beside}: {why}. A node keeping its claims in a claim \
         store must be replaceable by a machine with an empty disk (ADR 0091 decision 8)"
    )]
    NeedsDisk {
        beside: &'static str,
        why: &'static str,
    },
}

/// A settle cap amount as written: a TOML integer, or a string of decimal
/// digits for an amount past what a TOML integer holds (an 18-decimal
/// token's).
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawAmount {
    Integer(u64),
    Text(String),
}

/// One `[[claim_store.caps]]` row as written.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSettleCap {
    settlement: String,
    settle_cap: RawAmount,
    refuse_margin: RawAmount,
}

/// `[claim_store]` as written.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawClaimStoreTable {
    ic_url: String,
    canister_id: String,
    key_file: PathBuf,
    #[serde(default)]
    save_deadline_secs: Option<u64>,
    #[serde(default)]
    caps: Vec<RawSettleCap>,
}

/// One settlement table's settle cap, in its token's base units.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimStoreCap {
    settlement: String,
    settle_cap: u128,
    refuse_margin: u128,
}

impl ClaimStoreCap {
    /// The settlement table's name, as written after `settlement.`.
    pub fn settlement(&self) -> &str {
        &self.settlement
    }

    /// A channel holding more than this above what is landed is landed.
    pub fn settle_cap(&self) -> u128 {
        self.settle_cap
    }

    /// How far past the cap a channel may go before the node refuses its
    /// vouchers until it is landed.
    pub fn refuse_margin(&self) -> u128 {
        self.refuse_margin
    }
}

/// A validated `[claim_store]` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimStoreConfig {
    ic_url: Url,
    canister_id: Principal,
    key_file: PathBuf,
    save_deadline: Duration,
    caps: Vec<ClaimStoreCap>,
}

impl ClaimStoreConfig {
    /// The IC network's API endpoint.
    pub fn ic_url(&self) -> &Url {
        &self.ic_url
    }

    /// The claim store canister's id, its checksum checked at load.
    pub fn canister_id(&self) -> Principal {
        self.canister_id
    }

    /// The key the node calls the store as: 32 raw bytes or 64 hex, a
    /// secp256k1 secret.
    pub fn key_file(&self) -> &PathBuf {
        &self.key_file
    }

    /// How long one save may take before it is given up and tried again.
    pub fn save_deadline(&self) -> Duration {
        self.save_deadline
    }

    /// Each settlement table's cap, one per table.
    pub fn caps(&self) -> &[ClaimStoreCap] {
        &self.caps
    }

    /// The cap of the settlement table named `settlement`. Every table has
    /// one, so `None` only for a name that is no table.
    pub fn cap_for(&self, settlement: &str) -> Option<&ClaimStoreCap> {
        self.caps.iter().find(|cap| cap.settlement == settlement)
    }
}

/// What else the config holds that `[claim_store]` is judged beside.
pub(crate) struct ClaimStoreNeighbours<'a> {
    pub(crate) settlements: &'a [SettlementConfig],
    pub(crate) operator: bool,
    pub(crate) pay_channels: bool,
    pub(crate) zk_note: bool,
}

pub(crate) fn resolve_claim_store(
    raw: RawClaimStoreTable,
    neighbours: &ClaimStoreNeighbours<'_>,
) -> Result<ClaimStoreConfig, ConfigError> {
    for (present, beside, why) in [
        (
            neighbours.operator,
            "[operator]",
            "its writes add peers and routes and open outbound channels that only this \
             machine would know of, and a controller's spending is counted on its disk",
        ),
        (
            neighbours.pay_channels,
            "[[pay_channels]]",
            "an outbound channel's signed watermark is kept only in a journal on this \
             machine's disk",
        ),
        (
            neighbours.zk_note,
            "[zk_note]",
            "an allowance's spending is kept only in this machine's journal, and the claim \
             store does not keep it",
        ),
    ] {
        if present {
            return Err(ClaimStoreRefusal::NeedsDisk { beside, why }.into());
        }
    }
    let ic_url = Url::parse(&raw.ic_url)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.host().is_some())
        .ok_or_else(|| ClaimStoreRefusal::IcUrlInvalid {
            value: raw.ic_url.clone(),
        })?;
    let canister_id = Principal::from_text(&raw.canister_id).map_err(|error| {
        ClaimStoreRefusal::CanisterIdInvalid {
            value: raw.canister_id.clone(),
            reason: error.to_string(),
        }
    })?;
    if !raw.key_file.is_file() {
        return Err(ClaimStoreRefusal::KeyFileNotFound(raw.key_file).into());
    }
    let save_deadline = match raw.save_deadline_secs {
        None => DEFAULT_CLAIM_STORE_SAVE_DEADLINE,
        Some(secs @ 1..=MAX_CLAIM_STORE_SAVE_DEADLINE_SECS) => Duration::from_secs(secs),
        Some(value) => return Err(ClaimStoreRefusal::SaveDeadlineOutOfRange { value }.into()),
    };
    let caps = resolve_caps(raw.caps, neighbours.settlements)?;
    Ok(ClaimStoreConfig {
        ic_url,
        canister_id,
        key_file: raw.key_file,
        save_deadline,
        caps,
    })
}

/// One row per settlement table, naming a table this node has, its
/// amounts whole numbers.
fn resolve_caps(
    raw: Vec<RawSettleCap>,
    settlements: &[SettlementConfig],
) -> Result<Vec<ClaimStoreCap>, ClaimStoreRefusal> {
    let tables: Vec<String> = settlements
        .iter()
        .map(SettlementConfig::table_name)
        .collect();
    let mut caps: Vec<ClaimStoreCap> = Vec::new();
    for row in raw {
        if !tables.contains(&row.settlement) {
            return Err(ClaimStoreRefusal::CapForNoSettlement {
                settlement: row.settlement,
            });
        }
        if caps.iter().any(|cap| cap.settlement == row.settlement) {
            return Err(ClaimStoreRefusal::CapNamedTwice {
                settlement: row.settlement,
            });
        }
        let amount = |raw: RawAmount| match raw {
            RawAmount::Integer(value) => Ok(u128::from(value)),
            RawAmount::Text(text) => {
                text.parse::<u128>()
                    .map_err(|_| ClaimStoreRefusal::CapAmountInvalid {
                        settlement: row.settlement.clone(),
                        value: text.clone(),
                    })
            }
        };
        let settle_cap = amount(row.settle_cap)?;
        let refuse_margin = amount(row.refuse_margin)?;
        caps.push(ClaimStoreCap {
            settlement: row.settlement,
            settle_cap,
            refuse_margin,
        });
    }
    if let Some(missing) = tables
        .into_iter()
        .find(|table| !caps.iter().any(|cap| &cap.settlement == table))
    {
        return Err(ClaimStoreRefusal::CapMissing {
            settlement: missing,
        });
    }
    Ok(caps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;
    use std::io::Write;
    use std::path::Path;

    const CANISTER: &str = "rrkah-fqaaa-aaaaa-aaaaq-cai";

    /// A config with `[signer]`, a Base Sepolia settlement table, and
    /// whatever `extra` writes, given the path of a claim store key file
    /// that exists.
    fn load(extra: impl Fn(&Path) -> String) -> Result<Config, ConfigError> {
        let mut signer = tempfile::NamedTempFile::new().expect("signer key");
        signer.write_all(b"not a real key").expect("write");
        let store_key = tempfile::NamedTempFile::new().expect("claim store key");
        let state_dir = tempfile::tempdir().expect("state dir");
        let text = format!(
            r#"
client_edge_addr = "127.0.0.1:3000"
state_dir = "{state_dir}"

[signer]
key_file = "{signer}"

[settlement.eip155.84532]
rpc_url = "https://base-sepolia.example"
token_address = "0x036CbD53842c5426634e7929541eC2318f3dCF7e"
decimals = 6
asset_eip712_name = "USDC"
asset_eip712_version = "2"

[settlement.eip155.84532.key]
key_file = "{signer}"

{extra}
"#,
            signer = signer.path().display(),
            state_dir = state_dir.path().display(),
            extra = extra(store_key.path()),
        );
        Config::from_toml_str(&text, Path::new("test.toml"))
    }

    fn table(ic_url: &str, canister: &str, key: &Path, extra: &str) -> String {
        format!(
            r#"
[claim_store]
ic_url = "{ic_url}"
canister_id = "{canister}"
key_file = "{key}"
{extra}

[[claim_store.caps]]
settlement = "eip155.84532"
settle_cap = 5000000
refuse_margin = "5000000"
"#,
            key = key.display(),
        )
    }

    fn refused(extra: impl Fn(&Path) -> String) -> String {
        load(extra).unwrap_err().to_string()
    }

    #[test]
    fn a_node_with_no_claim_store_keeps_its_claims_in_its_journal_only() {
        assert_eq!(load(|_| String::new()).expect("loads").claim_store(), None);
    }

    #[test]
    fn a_claim_store_table_loads_with_its_canister_deadline_and_caps() {
        let config = load(|key| table("https://icp-api.io", CANISTER, key, "")).expect("loads");
        let store = config.claim_store().expect("the table");
        assert_eq!(store.ic_url().as_str(), "https://icp-api.io/");
        assert_eq!(store.canister_id().to_text(), CANISTER);
        assert_eq!(store.save_deadline(), DEFAULT_CLAIM_STORE_SAVE_DEADLINE);
        let cap = store.cap_for("eip155.84532").expect("the table's cap");
        assert_eq!(
            (cap.settle_cap(), cap.refuse_margin()),
            (5_000_000, 5_000_000)
        );
    }

    /// An 18-decimal token's cap is past what a TOML integer holds, so it
    /// may be written as a string of digits.
    #[test]
    fn a_cap_past_a_toml_integer_is_written_as_a_string() {
        let config = load(|key| {
            table("https://icp-api.io", CANISTER, key, "").replace(
                "settle_cap = 5000000",
                "settle_cap = \"20000000000000000000\"",
            )
        })
        .expect("loads");
        let cap = config
            .claim_store()
            .unwrap()
            .cap_for("eip155.84532")
            .unwrap();
        assert_eq!(cap.settle_cap(), 20_000_000_000_000_000_000);
    }

    #[test]
    fn a_claim_store_table_is_refused_by_what_is_wrong_with_it() {
        assert!(refused(|key| table("ftp://icp-api.io", CANISTER, key, ""))
            .contains("ic_url 'ftp://icp-api.io' is not an http or https URL"));
        assert!(
            refused(|key| table("https://icp-api.io", "Not A Canister", key, ""))
                .contains("canister_id 'Not A Canister' is not a canister id")
        );
        // Well-formed groups, but the checksum is wrong: refused at load,
        // not at the first call.
        assert!(
            refused(|key| table("https://icp-api.io", "aaaaa-fqaaa-aaaaa-aaaaq-cai", key, ""))
                .contains("is not a canister id")
        );
        assert!(refused(|_| table(
            "https://icp-api.io",
            CANISTER,
            Path::new("/nonexistent/store-key"),
            ""
        ))
        .contains("key_file '/nonexistent/store-key' does not exist"));
        assert!(
            refused(|key| table("https://icp-api.io", CANISTER, key, "caller_key = 1"))
                .contains("unknown field `caller_key`")
        );
        for secs in [0, 61] {
            assert!(refused(|key| table(
                "https://icp-api.io",
                CANISTER,
                key,
                &format!("save_deadline_secs = {secs}")
            ))
            .contains(&format!("save_deadline_secs is {secs}")));
        }
    }

    /// Issue #1757: one cap per settlement table, because tokens differ in
    /// their decimals -- a cap for a table this node does not have, two for
    /// one, a table with none, or an amount that is no number are refused.
    #[test]
    fn every_settlement_table_has_exactly_one_cap_of_its_own() {
        let good = |key: &Path| table("https://icp-api.io", CANISTER, key, "");
        assert!(refused(|key| good(key).replace(
            "settlement = \"eip155.84532\"",
            "settlement = \"eip155.8453\""
        ))
        .contains("names settlement 'eip155.8453', which is no [settlement.*] table"));
        assert!(refused(|key| format!(
            "{}\n[[claim_store.caps]]\nsettlement = \"eip155.84532\"\nsettle_cap = 1\nrefuse_margin = 1\n",
            good(key)
        ))
        .contains("names settlement 'eip155.84532' twice"));
        assert!(refused(|key| good(key)
            .split("[[claim_store.caps]]")
            .next()
            .unwrap()
            .to_string())
        .contains("[settlement.eip155.84532] has no [[claim_store.caps]] row"));
        assert!(refused(|key| good(key).replace("\"5000000\"", "\"5e6\""))
            .contains("amount '5e6' for 'eip155.84532' is not a whole number"));
    }

    /// Issue #1757, ADR 0091 decision 8: a node whose replacement starts on
    /// an empty disk refuses at load what would leave state only on this
    /// machine.
    #[test]
    fn a_claim_store_is_refused_beside_state_only_this_machine_keeps() {
        let store = |key: &Path| table("https://icp-api.io", CANISTER, key, "");
        let operator = r#"
[operator]
bearer_token = "a-bearer-token-long-enough-to-pass"
write_keys = ["0101010101010101010101010101010101010101010101010101010101010101"]
"#;
        let error = refused(|key| format!("{operator}\n{}", store(key)));
        assert!(
            error.contains("[claim_store] is refused beside [operator]"),
            "{error}"
        );
        assert!(error.contains("empty disk"), "{error}");
    }

    #[test]
    fn a_claim_store_is_refused_beside_pay_channels_and_a_zk_edge() {
        let raw = || RawClaimStoreTable {
            ic_url: "https://icp-api.io".to_string(),
            canister_id: CANISTER.to_string(),
            key_file: PathBuf::from("/nonexistent"),
            save_deadline_secs: None,
            caps: vec![],
        };
        for (pay_channels, zk_note, beside) in [
            (true, false, "[[pay_channels]]"),
            (false, true, "[zk_note]"),
        ] {
            let error = resolve_claim_store(
                raw(),
                &ClaimStoreNeighbours {
                    settlements: &[],
                    operator: false,
                    pay_channels,
                    zk_note,
                },
            )
            .unwrap_err()
            .to_string();
            assert!(
                error.contains(&format!("[claim_store] is refused beside {beside}")),
                "{error}"
            );
        }
    }
}
