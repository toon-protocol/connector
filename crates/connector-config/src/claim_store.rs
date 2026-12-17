//! `[claim_store]`: the opt-in table that keeps a node's claims in a claim
//! store canister rather than only on its own disk (issue #1757, ADR 0091).
//!
//! It names the IC network and the canister, the file holding the key the
//! node calls the store as -- mounted by whatever runs the node, never one
//! the node made -- and the **settle cap**: the most a channel may hold
//! above what is landed on chain before the node lands it. Absent, the node
//! is exactly what it was: its claims are only in its journal.

use std::path::PathBuf;

use serde::Deserialize;
use thiserror::Error;
use url::Url;

use crate::error::ConfigError;

/// Every way the `[claim_store]` rules refuse a config.
#[derive(Debug, Error)]
pub enum ClaimStoreRefusal {
    #[error("[claim_store] ic_url '{value}' is not an http or https URL")]
    IcUrlInvalid { value: String },

    #[error(
        "[claim_store] canister_id '{value}' is not a canister id (groups of lowercase letters \
         and digits joined by '-')"
    )]
    CanisterIdInvalid { value: String },

    #[error("[claim_store] key_file '{}' does not exist or is not a file", .0.display())]
    KeyFileNotFound(PathBuf),
}

/// `[claim_store]` as written.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawClaimStoreTable {
    ic_url: String,
    canister_id: String,
    key_file: PathBuf,
    settle_cap: u64,
}

/// A validated `[claim_store]` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimStoreConfig {
    ic_url: Url,
    canister_id: String,
    key_file: PathBuf,
    settle_cap: u64,
}

impl ClaimStoreConfig {
    /// The IC network's API endpoint.
    pub fn ic_url(&self) -> &Url {
        &self.ic_url
    }

    /// The claim store canister's id, in its text form.
    pub fn canister_id(&self) -> &str {
        &self.canister_id
    }

    /// The key the node calls the store as: 32 raw bytes or 64 hex, a
    /// secp256k1 secret.
    pub fn key_file(&self) -> &PathBuf {
        &self.key_file
    }

    /// The most a channel may hold above what is landed before the node
    /// lands it, in the channel's token's base units.
    pub fn settle_cap(&self) -> u64 {
        self.settle_cap
    }
}

pub(crate) fn resolve_claim_store(
    raw: RawClaimStoreTable,
) -> Result<ClaimStoreConfig, ConfigError> {
    let ic_url = Url::parse(&raw.ic_url)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.host().is_some())
        .ok_or_else(|| ClaimStoreRefusal::IcUrlInvalid {
            value: raw.ic_url.clone(),
        })?;
    if !is_canister_id(&raw.canister_id) {
        return Err(ClaimStoreRefusal::CanisterIdInvalid {
            value: raw.canister_id,
        }
        .into());
    }
    if !raw.key_file.is_file() {
        return Err(ClaimStoreRefusal::KeyFileNotFound(raw.key_file).into());
    }
    Ok(ClaimStoreConfig {
        ic_url,
        canister_id: raw.canister_id,
        key_file: raw.key_file,
        settle_cap: raw.settle_cap,
    })
}

/// The text form of a principal: groups of at most five lowercase base32
/// characters joined by `-`. The checksum is the client's to check, at boot.
fn is_canister_id(text: &str) -> bool {
    !text.is_empty()
        && text.split('-').all(|group| {
            (1..=5).contains(&group.len())
                && group
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;
    use std::io::Write;
    use std::path::Path;

    const CANISTER: &str = "rrkah-fqaaa-aaaaa-aaaaq-cai";

    fn load(table: impl Fn(&Path) -> String) -> Result<Config, ConfigError> {
        let mut signer = tempfile::NamedTempFile::new().expect("signer key");
        signer.write_all(b"not a real key").expect("write");
        let agent_key = tempfile::NamedTempFile::new().expect("agent key");
        let text = format!(
            r#"
client_edge_addr = "127.0.0.1:3000"

[signer]
key_file = "{signer}"
{table}
"#,
            signer = signer.path().display(),
            table = table(agent_key.path()),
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
settle_cap = 5000000
{extra}
"#,
            key = key.display(),
        )
    }

    #[test]
    fn a_node_with_no_claim_store_keeps_its_claims_in_its_journal_only() {
        assert_eq!(load(|_| String::new()).expect("loads").claim_store(), None);
    }

    #[test]
    fn a_claim_store_table_loads_with_its_cap() {
        let config = load(|key| table("https://icp-api.io", CANISTER, key, "")).expect("loads");
        let store = config.claim_store().expect("the table");
        assert_eq!(store.ic_url().as_str(), "https://icp-api.io/");
        assert_eq!(store.canister_id(), CANISTER);
        assert_eq!(store.settle_cap(), 5_000_000);
    }

    #[test]
    fn a_claim_store_table_is_refused_by_what_is_wrong_with_it() {
        let refused = |text: &dyn Fn(&Path) -> String| load(text).unwrap_err().to_string();
        assert!(refused(&|key| table("ftp://icp-api.io", CANISTER, key, ""))
            .contains("ic_url 'ftp://icp-api.io' is not an http or https URL"));
        assert!(
            refused(&|key| table("https://icp-api.io", "Not A Canister", key, ""))
                .contains("canister_id 'Not A Canister' is not a canister id")
        );
        assert!(refused(&|_| table(
            "https://icp-api.io",
            CANISTER,
            Path::new("/nonexistent/agent-key"),
            ""
        ))
        .contains("key_file '/nonexistent/agent-key' does not exist"));
        assert!(
            refused(&|key| table("https://icp-api.io", CANISTER, key, "agent_key = 1"))
                .contains("unknown field `agent_key`")
        );
    }
}
