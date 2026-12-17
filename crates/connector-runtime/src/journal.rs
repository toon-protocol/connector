//! Durable persistence of money state (ADR 0005, issue #424): the [`Journal`]
//! port and its two implementations. Per the ADR, only what is signed or
//! irreversible is ever written here -- [`connector_domain::JournalEntry`]
//! is the exact alphabet, and everything else is recomputed from it by
//! replay, never stored directly. No ledger port, no database: [`FileJournal`] is a single
//! append-only file, matching "no separate accounting database exists" in
//! the issue's own acceptance criteria.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use connector_domain::{AllowanceSubsidy, JournalEntry};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum JournalError {
    #[error("journal I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("corrupt journal entry: {0}")]
    Corrupt(String),
}

/// Durable storage for the sequence of [`JournalEntry`] values ADR 0005
/// requires persisted. `append` MUST return only once `entry` is durable --
/// callers rely on that to write the journal before considering value moved
/// (ADR 0005's "Consequences").
pub trait Journal: Send + Sync {
    fn append(&self, entry: &JournalEntry) -> Result<(), JournalError>;

    /// Append `entries` in order, durably, as one operation -- the group
    /// commit issue #686 amortizes the client edge's per-claim fsync over.
    /// The contract is `append`'s, batched: when this returns `Ok`, every
    /// entry in the batch is durable, in the order given, with nothing
    /// interleaved between them from any concurrent append. An `Err` makes
    /// no promise about any entry in the batch -- a caller must treat the
    /// whole batch as not durably recorded, exactly as it would treat one
    /// failed `append`.
    ///
    /// The default is a per-entry loop, correct for any implementation --
    /// [`FileJournal`] overrides it to one write and one fsync, which is
    /// the entire point.
    fn append_batch(&self, entries: &[JournalEntry]) -> Result<(), JournalError> {
        for entry in entries {
            self.append(entry)?;
        }
        Ok(())
    }

    /// Every entry ever appended, in the order they were written -- what a
    /// node replays into its books' state on start.
    fn read_all(&self) -> Result<Vec<JournalEntry>, JournalError>;
}

/// An in-process, non-durable [`Journal`] (ADR 0007's fake, not a mock --
/// real behavior, just not backed by a disk). This is a book's default:
/// a node that never configures a real journal keeps working exactly as it
/// did before issue #424, just as a node with no settlement backend keeps
/// working with `settlement: None`. Nothing here survives a restart.
#[derive(Default)]
pub struct InMemoryJournal {
    entries: Mutex<Vec<JournalEntry>>,
}

impl InMemoryJournal {
    pub fn new() -> InMemoryJournal {
        InMemoryJournal::default()
    }
}

impl Journal for InMemoryJournal {
    fn append(&self, entry: &JournalEntry) -> Result<(), JournalError> {
        self.entries
            .lock()
            .expect("in-memory journal lock poisoned")
            .push(entry.clone());
        Ok(())
    }

    fn read_all(&self) -> Result<Vec<JournalEntry>, JournalError> {
        Ok(self
            .entries
            .lock()
            .expect("in-memory journal lock poisoned")
            .clone())
    }
}

/// Lowercase hex, no `0x` prefix -- the journal line's own encoding for a
/// signature, which (unlike `channel_id`/`peer_id`) is arbitrary bytes that
/// could otherwise contain a tab or newline.
fn encode_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn decode_hex(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
        .collect()
}

/// One line of the journal's on-disk encoding: a type tag followed by its
/// fields, tab-separated -- deliberately not `serde_json` or a binary
/// format: every field here is a `String` or an integer, none can themselves
/// contain a tab or newline (`channel_id`/`peer_id` are connector-assigned
/// identifiers, not untrusted wire input), so this is the simplest format
/// that round-trips exactly, human-readable in place, matching the
/// wire-level manual-encoding style already used throughout this crate
/// (`WireClaim::encode`, `Frame`) rather than pulling in a new dependency
/// for it.
pub(crate) fn encode_line(entry: &JournalEntry) -> String {
    match entry {
        JournalEntry::OutboundClaimSigned {
            peer_id,
            channel_id,
            nonce,
            cumulative_amount,
        } => {
            format!("outbound_claim_signed\t{peer_id}\t{channel_id}\t{nonce}\t{cumulative_amount}")
        }
        JournalEntry::InboundClaimAccepted {
            channel_id,
            nonce,
            cumulative_amount,
            signature,
        } => format!(
            "inbound_claim_accepted\t{channel_id}\t{nonce}\t{cumulative_amount}\t{}",
            encode_hex(signature)
        ),
        JournalEntry::InboundFulfillmentRecorded { channel_id, amount } => {
            format!("inbound_fulfillment_recorded\t{channel_id}\t{amount}")
        }
        JournalEntry::InboundClaimWatermarkReset { channel_id } => {
            format!("inbound_claim_watermark_reset\t{channel_id}")
        }
        JournalEntry::InboundClaimRolledBack {
            channel_id,
            nonce,
            cumulative_amount,
        } => format!("inbound_claim_rolled_back\t{channel_id}\t{nonce}\t{cumulative_amount}"),
        JournalEntry::BatchChannelAdmitted {
            channel_id,
            presentation,
        } => format!(
            "batch_channel_admitted\t{channel_id}\t{}",
            encode_hex(presentation)
        ),
        JournalEntry::OutboundChannelOpening { channel_id, record } => format!(
            "outbound_channel_opening\t{channel_id}\t{}",
            encode_hex(record)
        ),
        JournalEntry::OutboundChannelOpened { channel_id } => {
            format!("outbound_channel_opened\t{channel_id}")
        }
        JournalEntry::OutboundChannelAbandoned { channel_id } => {
            format!("outbound_channel_abandoned\t{channel_id}")
        }
        JournalEntry::OutboundVoucherSigned {
            channel_id,
            cumulative_amount,
        } => format!("outbound_voucher_signed\t{channel_id}\t{cumulative_amount}"),
        JournalEntry::OutboundWatermarkSet {
            channel_id,
            cumulative_amount,
        } => format!("outbound_watermark_set\t{channel_id}\t{cumulative_amount}"),
        JournalEntry::AllowanceGranted {
            allowance_id,
            nullifier,
            evidence_hash,
            tier,
            expires_at_ms,
            session_key_x,
            session_key_is_odd,
            commitment_x,
            commitment_y,
            subsidy,
        } => {
            let line = format!(
                "allowance_granted\t{allowance_id}\t{}\t{}\t{tier}\t{expires_at_ms}\t{}\t{}\t{}\t{}",
                encode_hex(nullifier),
                encode_hex(evidence_hash),
                encode_hex(session_key_x),
                u8::from(*session_key_is_odd),
                encode_hex(commitment_x),
                encode_hex(commitment_y),
            );
            // Two more columns only on a subsidised grant, so a journal an
            // earlier build wrote still reads.
            match subsidy {
                Some(subsidy) => format!(
                    "{line}\t{}\t{}",
                    subsidy.period,
                    encode_hex(&subsidy.period_nullifier)
                ),
                None => line,
            }
        }
        JournalEntry::AllowanceClosing { allowance_id } => {
            format!("allowance_closing\t{allowance_id}")
        }
        JournalEntry::AllowanceClosed {
            allowance_id,
            charge,
        } => format!("allowance_closed\t{allowance_id}\t{charge}"),
        JournalEntry::AllowanceSuccessorSigned {
            allowance_id,
            commitment_x,
            commitment_y,
            anchor,
            signature_rx,
            signature_s,
        } => format!(
            "allowance_successor_signed\t{allowance_id}\t{}\t{}\t{}\t{}\t{}",
            encode_hex(commitment_x),
            encode_hex(commitment_y),
            encode_hex(anchor),
            encode_hex(signature_rx),
            encode_hex(signature_s),
        ),
    }
}

pub(crate) fn decode_line(line: &str) -> Result<JournalEntry, JournalError> {
    let fields: Vec<&str> = line.split('\t').collect();
    let corrupt = || JournalError::Corrupt(line.to_string());
    let parse_u64 = |s: &str| s.parse::<u64>().map_err(|_| corrupt());
    let parse_u128 = |s: &str| s.parse::<u128>().map_err(|_| corrupt());
    match fields.as_slice() {
        ["outbound_claim_signed", peer_id, channel_id, nonce, cumulative_amount] => {
            Ok(JournalEntry::OutboundClaimSigned {
                peer_id: peer_id.to_string(),
                channel_id: channel_id.to_string(),
                nonce: parse_u64(nonce)?,
                cumulative_amount: parse_u64(cumulative_amount)?,
            })
        }
        ["inbound_claim_accepted", channel_id, nonce, cumulative_amount, signature] => {
            Ok(JournalEntry::InboundClaimAccepted {
                channel_id: channel_id.to_string(),
                nonce: parse_u64(nonce)?,
                cumulative_amount: parse_u128(cumulative_amount)?,
                signature: decode_hex(signature).ok_or_else(corrupt)?,
            })
        }
        ["inbound_fulfillment_recorded", channel_id, amount] => {
            Ok(JournalEntry::InboundFulfillmentRecorded {
                channel_id: channel_id.to_string(),
                amount: parse_u64(amount)?,
            })
        }
        ["inbound_claim_watermark_reset", channel_id] => {
            Ok(JournalEntry::InboundClaimWatermarkReset {
                channel_id: channel_id.to_string(),
            })
        }
        ["inbound_claim_rolled_back", channel_id, nonce, cumulative_amount] => {
            Ok(JournalEntry::InboundClaimRolledBack {
                channel_id: channel_id.to_string(),
                nonce: parse_u64(nonce)?,
                cumulative_amount: parse_u128(cumulative_amount)?,
            })
        }
        ["batch_channel_admitted", channel_id, presentation] => {
            Ok(JournalEntry::BatchChannelAdmitted {
                channel_id: channel_id.to_string(),
                presentation: decode_hex(presentation).ok_or_else(corrupt)?,
            })
        }
        ["outbound_channel_opening", channel_id, record] => {
            Ok(JournalEntry::OutboundChannelOpening {
                channel_id: channel_id.to_string(),
                record: decode_hex(record).ok_or_else(corrupt)?,
            })
        }
        ["outbound_channel_opened", channel_id] => Ok(JournalEntry::OutboundChannelOpened {
            channel_id: channel_id.to_string(),
        }),
        ["outbound_channel_abandoned", channel_id] => Ok(JournalEntry::OutboundChannelAbandoned {
            channel_id: channel_id.to_string(),
        }),
        ["outbound_voucher_signed", channel_id, cumulative_amount] => {
            Ok(JournalEntry::OutboundVoucherSigned {
                channel_id: channel_id.to_string(),
                cumulative_amount: cumulative_amount.parse::<u128>().map_err(|_| corrupt())?,
            })
        }
        ["outbound_watermark_set", channel_id, cumulative_amount] => {
            Ok(JournalEntry::OutboundWatermarkSet {
                channel_id: channel_id.to_string(),
                cumulative_amount: cumulative_amount.parse::<u128>().map_err(|_| corrupt())?,
            })
        }
        ["allowance_granted", allowance_id, nullifier, evidence_hash, tier, expires_at_ms, session_key_x, session_key_is_odd, commitment_x, commitment_y, subsidy @ ..]
            if subsidy.is_empty() || subsidy.len() == 2 =>
        {
            let bytes32 = |hex: &str| -> Result<[u8; 32], JournalError> {
                decode_hex(hex)
                    .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
                    .ok_or_else(corrupt)
            };
            Ok(JournalEntry::AllowanceGranted {
                allowance_id: allowance_id.to_string(),
                nullifier: bytes32(nullifier)?,
                evidence_hash: bytes32(evidence_hash)?,
                tier: parse_u64(tier)?,
                expires_at_ms: parse_u64(expires_at_ms)?,
                session_key_x: bytes32(session_key_x)?,
                session_key_is_odd: match *session_key_is_odd {
                    "0" => false,
                    "1" => true,
                    _ => return Err(corrupt()),
                },
                commitment_x: bytes32(commitment_x)?,
                commitment_y: bytes32(commitment_y)?,
                subsidy: match subsidy {
                    [period, period_nullifier] => Some(AllowanceSubsidy {
                        period: parse_u64(period)?,
                        period_nullifier: bytes32(period_nullifier)?,
                    }),
                    _ => None,
                },
            })
        }
        ["allowance_closing", allowance_id] => Ok(JournalEntry::AllowanceClosing {
            allowance_id: allowance_id.to_string(),
        }),
        ["allowance_closed", allowance_id, charge] => Ok(JournalEntry::AllowanceClosed {
            allowance_id: allowance_id.to_string(),
            charge: parse_u64(charge)?,
        }),
        ["allowance_successor_signed", allowance_id, commitment_x, commitment_y, anchor, signature_rx, signature_s] =>
        {
            let bytes32 = |hex: &str| -> Result<[u8; 32], JournalError> {
                decode_hex(hex)
                    .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
                    .ok_or_else(corrupt)
            };
            Ok(JournalEntry::AllowanceSuccessorSigned {
                allowance_id: allowance_id.to_string(),
                commitment_x: bytes32(commitment_x)?,
                commitment_y: bytes32(commitment_y)?,
                anchor: bytes32(anchor)?,
                signature_rx: bytes32(signature_rx)?,
                signature_s: bytes32(signature_s)?,
            })
        }
        _ => Err(corrupt()),
    }
}

/// A [`Journal`] backed by a single append-only file -- one line per entry,
/// `fsync`'d before `append` returns so a crash immediately after cannot
/// lose it (ADR 0005: "the journal being written before value is considered
/// moved").
pub struct FileJournal {
    path: PathBuf,
    file: Mutex<File>,
}

impl FileJournal {
    /// Open `path` for appending, creating it if it does not exist yet --
    /// the file itself is this node's entire durable money state, per ADR
    /// 0005 ("no separate accounting database exists").
    pub fn open(path: impl AsRef<Path>) -> Result<FileJournal, JournalError> {
        let path = path.as_ref().to_path_buf();
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .read(true)
            .open(&path)?;
        Ok(FileJournal {
            path,
            file: Mutex::new(file),
        })
    }
}

impl Journal for FileJournal {
    /// A batch of one, so the entry and its newline go out in a single
    /// `write_all` -- see `append_batch` (#1319).
    fn append(&self, entry: &JournalEntry) -> Result<(), JournalError> {
        self.append_batch(std::slice::from_ref(entry))
    }

    /// One buffered write and one `fsync` for the whole batch -- the fsync
    /// is the per-entry cost issue #686 exists to amortize, and batching
    /// `write` calls beside it keeps a batch's lines contiguous under the
    /// one lock hold.
    ///
    /// `append` is a batch of one, so a single entry and its newline also
    /// reach the file in one `write_all`. The file is opened in append mode
    /// and the lock only serialises writers inside this process; a separate
    /// write for the newline (what `writeln!` issues) would let another
    /// handle on the same file land between entry and newline and glue two
    /// entries onto one line, which `read_all` refuses as corrupt (#1319).
    fn append_batch(&self, entries: &[JournalEntry]) -> Result<(), JournalError> {
        if entries.is_empty() {
            return Ok(());
        }
        let mut lines = String::new();
        for entry in entries {
            lines.push_str(&encode_line(entry));
            lines.push('\n');
        }
        let mut file = self.file.lock().expect("file journal lock poisoned");
        file.write_all(lines.as_bytes())?;
        file.sync_data()?;
        Ok(())
    }

    fn read_all(&self) -> Result<Vec<JournalEntry>, JournalError> {
        let file = File::open(&self.path)?;
        BufReader::new(file)
            .lines()
            .map(|line| decode_line(&line?))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn sample_entries() -> Vec<JournalEntry> {
        vec![
            JournalEntry::OutboundClaimSigned {
                peer_id: "peer-b".to_string(),
                channel_id: "channel-a".to_string(),
                nonce: 1,
                cumulative_amount: 100,
            },
            JournalEntry::InboundClaimAccepted {
                channel_id: "channel-c".to_string(),
                nonce: 3,
                cumulative_amount: 250,
                signature: vec![0xde, 0xad, 0xbe, 0xef],
            },
            JournalEntry::InboundFulfillmentRecorded {
                channel_id: "channel-c".to_string(),
                amount: 25,
            },
            JournalEntry::InboundClaimWatermarkReset {
                channel_id: "solana:channel-c".to_string(),
            },
            JournalEntry::InboundClaimRolledBack {
                channel_id: "channel-c".to_string(),
                nonce: 2,
                cumulative_amount: 150,
            },
            JournalEntry::BatchChannelAdmitted {
                channel_id: "evm:0xabcd".to_string(),
                presentation: vec![0x01, 0x02, 0x03],
            },
            // A Solana channel's presentation is empty, and must still
            // round-trip rather than lose its trailing field.
            JournalEntry::BatchChannelAdmitted {
                channel_id: "solana:channel-d".to_string(),
                presentation: Vec::new(),
            },
            JournalEntry::OutboundChannelOpening {
                channel_id: "evm:0xef01".to_string(),
                record: vec![0x01, 0x01, 0xff],
            },
            JournalEntry::OutboundChannelOpened {
                channel_id: "evm:0xef01".to_string(),
            },
            JournalEntry::OutboundChannelAbandoned {
                channel_id: "solana:channel-e".to_string(),
            },
            // A voucher amount is a u128, and must survive the text line
            // whole.
            JournalEntry::OutboundVoucherSigned {
                channel_id: "evm:0xef01".to_string(),
                cumulative_amount: u128::MAX,
            },
            JournalEntry::OutboundWatermarkSet {
                channel_id: "evm:0xef01".to_string(),
                cumulative_amount: 7,
            },
            JournalEntry::AllowanceGranted {
                allowance_id: "00112233445566778899aabbccddeeff".to_string(),
                nullifier: [0x01; 32],
                evidence_hash: [0x02; 32],
                tier: 100_000_000,
                expires_at_ms: u64::MAX,
                session_key_x: [0x03; 32],
                session_key_is_odd: true,
                commitment_x: [0x04; 32],
                commitment_y: [0x05; 32],
                subsidy: None,
            },
            JournalEntry::AllowanceGranted {
                allowance_id: "ffeeddccbbaa99887766554433221100".to_string(),
                nullifier: [0x0b; 32],
                evidence_hash: [0x0c; 32],
                tier: 10_000_000,
                expires_at_ms: 1,
                session_key_x: [0x0d; 32],
                session_key_is_odd: false,
                commitment_x: [0x0e; 32],
                commitment_y: [0x0f; 32],
                subsidy: Some(AllowanceSubsidy {
                    period: 7,
                    period_nullifier: [0x10; 32],
                }),
            },
            JournalEntry::AllowanceClosing {
                allowance_id: "00112233445566778899aabbccddeeff".to_string(),
            },
            JournalEntry::AllowanceClosed {
                allowance_id: "00112233445566778899aabbccddeeff".to_string(),
                charge: 250,
            },
            JournalEntry::AllowanceSuccessorSigned {
                allowance_id: "00112233445566778899aabbccddeeff".to_string(),
                commitment_x: [0x06; 32],
                commitment_y: [0x07; 32],
                anchor: [0x08; 32],
                signature_rx: [0x09; 32],
                signature_s: [0x0a; 32],
            },
        ]
    }

    #[test]
    fn an_in_memory_journal_reads_back_everything_appended_in_order() {
        let journal = InMemoryJournal::new();
        for entry in sample_entries() {
            journal.append(&entry).unwrap();
        }

        assert_eq!(journal.read_all().unwrap(), sample_entries());
    }

    #[test]
    fn a_file_journal_reads_back_everything_appended_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let journal = FileJournal::open(dir.path().join("journal.log")).unwrap();
        for entry in sample_entries() {
            journal.append(&entry).unwrap();
        }

        assert_eq!(journal.read_all().unwrap(), sample_entries());
    }

    #[test]
    fn a_file_journal_reopened_on_the_same_path_still_has_every_entry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.log");
        {
            let journal = FileJournal::open(&path).unwrap();
            for entry in sample_entries() {
                journal.append(&entry).unwrap();
            }
        }

        // A fresh handle on the same path, standing in for a restart: the
        // entries a prior process instance wrote are still there.
        let reopened = FileJournal::open(&path).unwrap();
        assert_eq!(reopened.read_all().unwrap(), sample_entries());
    }

    #[test]
    fn a_file_journal_batch_reads_back_in_order_beside_single_appends() {
        let dir = tempfile::tempdir().unwrap();
        let journal = FileJournal::open(dir.path().join("journal.log")).unwrap();
        let entries = sample_entries();
        journal.append(&entries[0]).unwrap();
        journal.append_batch(&entries[1..]).unwrap();

        assert_eq!(journal.read_all().unwrap(), entries);
    }

    #[test]
    fn an_empty_batch_appends_nothing_and_syncs_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let journal = FileJournal::open(dir.path().join("journal.log")).unwrap();
        journal.append_batch(&[]).unwrap();

        assert!(journal.read_all().unwrap().is_empty());
    }

    #[test]
    fn the_default_batch_is_the_per_entry_loop() {
        let journal = InMemoryJournal::new();
        journal.append_batch(&sample_entries()).unwrap();

        assert_eq!(journal.read_all().unwrap(), sample_entries());
    }

    #[test]
    fn a_file_journal_starts_empty_for_a_path_that_does_not_exist_yet() {
        let dir = tempfile::tempdir().unwrap();
        let journal = FileJournal::open(dir.path().join("fresh.log")).unwrap();

        assert!(journal.read_all().unwrap().is_empty());
    }

    #[test]
    fn every_entry_kind_round_trips_through_the_line_encoding() {
        for entry in sample_entries() {
            assert_eq!(decode_line(&encode_line(&entry)).unwrap(), entry);
        }
    }

    /// ADR 0074 decision 3, amended 2026-09-30 (#1429): a journal line a
    /// pre-widening build wrote -- a `u64`-range decimal amount, in the
    /// exact text that build produced -- still decodes, now into a `u128`
    /// field, unchanged.
    #[test]
    fn a_pre_widening_u64_range_journal_line_still_decodes() {
        assert_eq!(
            decode_line("inbound_claim_accepted\tevm:0xabcd\t0\t18446744073709551615\tdead")
                .unwrap(),
            JournalEntry::InboundClaimAccepted {
                channel_id: "evm:0xabcd".to_string(),
                nonce: 0,
                cumulative_amount: u128::from(u64::MAX),
                signature: vec![0xde, 0xad],
            }
        );
        assert_eq!(
            decode_line("inbound_claim_rolled_back\tevm:0xabcd\t0\t250").unwrap(),
            JournalEntry::InboundClaimRolledBack {
                channel_id: "evm:0xabcd".to_string(),
                nonce: 0,
                cumulative_amount: 250,
            }
        );
    }

    /// The widening's own point: a cumulative amount above what a `u64`
    /// journal could ever have held decodes exactly, never truncated.
    #[test]
    fn an_inbound_claim_above_u64_round_trips() {
        let above = u128::from(u64::MAX) + 1;
        let entry = JournalEntry::InboundClaimAccepted {
            channel_id: "evm:0xabcd".to_string(),
            nonce: 0,
            cumulative_amount: above,
            signature: vec![0xab],
        };
        assert_eq!(decode_line(&encode_line(&entry)).unwrap(), entry);
    }

    /// Probabilistic: against the old `writeln!` (entry and newline as two
    /// writes) this fails often, not always, so a green run before the fix
    /// proves nothing. The iteration count is sized to make that failure
    /// reliable. Real file, real threads, no stand-in writer (ADR 0007).
    #[test]
    fn two_handles_on_one_file_never_glue_single_appends_onto_one_line() {
        const PER_HANDLE: u64 = 3000;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.log");
        let handles: Vec<_> = (0..2)
            .map(|_| Arc::new(FileJournal::open(&path).unwrap()))
            .collect();

        let writers: Vec<_> = handles
            .iter()
            .enumerate()
            .map(|(h, journal)| {
                let journal = Arc::clone(journal);
                std::thread::spawn(move || {
                    for i in 0..PER_HANDLE {
                        journal
                            .append(&JournalEntry::InboundFulfillmentRecorded {
                                channel_id: format!("handle-{h}"),
                                amount: i,
                            })
                            .unwrap();
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }

        let mut got: Vec<(String, u64)> = handles[0]
            .read_all()
            .expect("interleaved appends left an undecodable line")
            .into_iter()
            .map(|entry| match entry {
                JournalEntry::InboundFulfillmentRecorded { channel_id, amount } => {
                    (channel_id, amount)
                }
                other => panic!("unexpected entry {other:?}"),
            })
            .collect();
        got.sort();
        let mut want: Vec<(String, u64)> = (0..2)
            .flat_map(|h| (0..PER_HANDLE).map(move |i| (format!("handle-{h}"), i)))
            .collect();
        want.sort();
        assert_eq!(got, want);
    }
}
