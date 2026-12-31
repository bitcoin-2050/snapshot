// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The hash of a whole set of coins, `hash_serialized_3` in the answers of a node: the double
//! SHA-256 of every coin, one after the other.
//!
//! The coins go by txid, then by the **number** of the output, while a snapshot has them in the
//! order of a database (`snapshot_coin.rs`). The two differ for a transaction with unspent outputs
//! on both sides of number 16,512: `tests/data` has one, with outputs 0 to 16,599.

use std::fmt;

use bitcoin2050_primitives::{Hash256, Sha256, write_compact_size};
use bitcoin2050_utxo_store::{Coin, OutPoint};

use crate::snapshot_coin::{
    Admission, DatabaseOrder, MAX_HEIGHT, OutOfDatabaseOrder, SnapshotCoin, height_code_of,
};

/// Bytes of serialized coins hashed at once: large updates keep the SHA-256 on its fast
/// path.
const STAGED_BYTES_BEFORE_HASHING: usize = 1 << 16;
/// Room for one staging block and the transaction that crosses it, reserved once.
const STAGED_CAPACITY_BYTES: usize = 2 * STAGED_BYTES_BEFORE_HASHING;

const HASH_SIZE_BYTES: usize = 32;
const HEX_DIGITS_PER_BYTE: usize = 2;
const HEX_DIGITS_PER_HASH: usize = HASH_SIZE_BYTES * HEX_DIGITS_PER_BYTE;
const BITS_PER_HEX_DIGIT: u32 = 4;
const DECIMAL_DIGIT_COUNT: u8 = 10;

/// The hash of a set of coins, `hash_serialized_3` in the answers of a node.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct UtxoSetHash(Hash256);

impl UtxoSetHash {
    /// Reads the hash as nodes show it (`gettxoutsetinfo`, `dumptxoutset`): 64 lower-case
    /// hexadecimal digits, the last byte first.
    ///
    /// # Errors
    ///
    /// [`HashHexError`]: not 64 lower-case hexadecimal digits.
    pub fn from_display_hex(display_hex: &str) -> Result<UtxoSetHash, HashHexError> {
        parse_display_hex(display_hex).map(UtxoSetHash)
    }

    /// Wraps a hash in serialization order.
    #[must_use]
    pub const fn from_hash(hash: Hash256) -> UtxoSetHash {
        UtxoSetHash(hash)
    }

    /// The hash as nodes show it.
    #[must_use]
    pub fn to_display_hex(&self) -> String {
        self.0.to_display_hex()
    }
}

impl std::str::FromStr for UtxoSetHash {
    type Err = HashHexError;

    /// [`UtxoSetHash::from_display_hex`], for `text.parse()`.
    fn from_str(display_hex: &str) -> Result<UtxoSetHash, HashHexError> {
        UtxoSetHash::from_display_hex(display_hex)
    }
}

impl fmt::Display for UtxoSetHash {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, formatter)
    }
}

impl fmt::Debug for UtxoSetHash {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, formatter)
    }
}

/// Why the text of a hash is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HashHexError {
    /// Not 64 characters.
    WrongLength {
        /// The length found, in bytes of text.
        length: usize,
    },
    /// A character that is not a lower-case hexadecimal digit.
    NotLowerCaseHexDigit {
        /// Its position in the text.
        position: usize,
    },
}

impl fmt::Display for HashHexError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HashHexError::WrongLength { length } => write!(
                formatter,
                "a hash is {HEX_DIGITS_PER_HASH} hexadecimal digits, not {length}"
            ),
            HashHexError::NotLowerCaseHexDigit { position } => write!(
                formatter,
                "character {position} of the hash is not a lower-case hexadecimal digit"
            ),
        }
    }
}

impl std::error::Error for HashHexError {}

/// The value of a lower-case hexadecimal digit.
const fn lower_case_hex_value(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + DECIMAL_DIGIT_COUNT),
        _ => None,
    }
}

/// Reads a hash of 256 bits as nodes and explorers show it: lower case, the last byte first. It
/// works in a constant, for an anchor of your own.
///
/// # Errors
///
/// [`HashHexError`]: not 64 characters, or a character that is not a lower-case hexadecimal digit.
#[expect(
    clippy::indexing_slicing,
    reason = "every index is below the length checked first, or below the array's length by the loop bound"
)]
pub const fn parse_display_hex(display_hex: &str) -> Result<Hash256, HashHexError> {
    let digits = display_hex.as_bytes();
    if digits.len() != HEX_DIGITS_PER_HASH {
        return Err(HashHexError::WrongLength {
            length: digits.len(),
        });
    }
    let mut bytes = [0_u8; HASH_SIZE_BYTES];
    let mut byte_position = 0;
    while byte_position < HASH_SIZE_BYTES {
        let high_position = HEX_DIGITS_PER_BYTE * byte_position;
        let low_position = high_position + 1;
        let Some(high) = lower_case_hex_value(digits[high_position]) else {
            return Err(HashHexError::NotLowerCaseHexDigit {
                position: high_position,
            });
        };
        let Some(low) = lower_case_hex_value(digits[low_position]) else {
            return Err(HashHexError::NotLowerCaseHexDigit {
                position: low_position,
            });
        };
        // The last byte is shown first.
        bytes[HASH_SIZE_BYTES - 1 - byte_position] = (high << BITS_PER_HEX_DIGIT) | low;
        byte_position += 1;
    }
    Ok(Hash256::from_bytes(bytes))
}

/// Where the bytes of one coin are in the staged bytes.
#[derive(Debug, Clone, Copy)]
struct StagedOutput {
    output_index: u32,
    start: usize,
    end: usize,
}

/// Why a coin cannot be added to the hash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetHashError {
    /// The coin does not come strictly after the previous one in the order of a snapshot: hashed
    /// anyway, it would give a wrong hash in silence.
    CoinOutOfDatabaseOrder {
        /// The coin before it.
        previous: OutPoint,
        /// The coin refused.
        current: OutPoint,
    },
    /// A height that does not fit in 31 bits: hashed anyway, it would give the hash of another
    /// coin.
    HeightAboveLimit {
        /// The coin.
        outpoint: OutPoint,
        /// Its height.
        height: u32,
    },
    /// The staged offsets of a transaction disagree with its staged bytes: a defect of
    /// the hasher, never of the input.
    StagedOffsetsInconsistent,
}

impl fmt::Display for SetHashError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SetHashError::CoinOutOfDatabaseOrder { previous, current } if previous == current => {
                write!(formatter, "coin {current} is there twice")
            }
            SetHashError::CoinOutOfDatabaseOrder { previous, current } => write!(
                formatter,
                "coin {current} does not come after {previous} in the order of a snapshot"
            ),
            SetHashError::HeightAboveLimit { outpoint, height } => write!(
                formatter,
                "coin {outpoint} is at height {height}, which does not fit in 31 bits"
            ),
            SetHashError::StagedOffsetsInconsistent => {
                write!(formatter, "the hasher's staged offsets are inconsistent")
            }
        }
    }
}

impl std::error::Error for SetHashError {}

impl From<OutOfDatabaseOrder> for SetHashError {
    fn from(out_of_order: OutOfDatabaseOrder) -> SetHashError {
        SetHashError::CoinOutOfDatabaseOrder {
            previous: out_of_order.previous,
            current: out_of_order.current,
        }
    }
}

/// Hashes a set of coins, given one by one in the order of a snapshot
/// ([`compare_in_database_order`](crate::compare_in_database_order)), which it checks.
///
/// It holds the outputs of one transaction at a time. A [`ContentChecker`](crate::ContentChecker)
/// before it bounds them: at most a block's base size of scripts.
pub struct SetHasher {
    first_pass: Sha256,
    order: DatabaseOrder,
    staged_bytes: Vec<u8>,
    transaction_start: usize,
    transaction_outputs: Vec<StagedOutput>,
    is_numeric_order: bool,
}

impl fmt::Debug for SetHasher {
    /// Without the bytes that wait to be hashed.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SetHasher")
            .field("staged_bytes", &self.staged_bytes.len())
            .finish_non_exhaustive()
    }
}

impl Default for SetHasher {
    fn default() -> SetHasher {
        SetHasher::new()
    }
}

impl SetHasher {
    /// No coin yet.
    #[must_use]
    pub fn new() -> SetHasher {
        SetHasher {
            first_pass: Sha256::new(),
            order: DatabaseOrder::default(),
            staged_bytes: Vec::with_capacity(STAGED_CAPACITY_BYTES),
            transaction_start: 0,
            transaction_outputs: Vec::new(),
            is_numeric_order: true,
        }
    }

    /// Adds the next coin.
    ///
    /// # Errors
    /// The coin does not come strictly after the previous one, goes on with the last transaction of a part,
    /// or no node can hold its height; it is then not added.
    pub fn add(&mut self, coin: &SnapshotCoin) -> Result<(), SetHashError> {
        check_height(&coin.outpoint, &coin.coin)?;
        if self.order.admit(&coin.outpoint)? == Admission::NewTransaction {
            self.close_transaction()?;
        }
        let output_index = coin.outpoint.output_index;
        if let Some(previous) = self.transaction_outputs.last()
            && previous.output_index > output_index
        {
            self.is_numeric_order = false;
        }
        let start = self.staged_bytes.len();
        write_hashed_coin(&coin.outpoint, &coin.coin, &mut self.staged_bytes);
        self.transaction_outputs.push(StagedOutput {
            output_index,
            start,
            end: self.staged_bytes.len(),
        });
        Ok(())
    }

    /// Adds the coins of `part`, whose first transaction comes after every coin added before.
    ///
    /// # Errors
    /// It does not: the part is then not added.
    pub fn add_part(&mut self, part: &SetPart) -> Result<(), SetHashError> {
        let (Some(first), Some(last)) = (part.first, part.last) else {
            return Ok(());
        };
        self.order.go_on_after_a_part(&first, &last)?;
        self.close_transaction()?;
        self.first_pass.update(&self.staged_bytes);
        self.staged_bytes.clear();
        self.transaction_start = 0;
        self.first_pass.update(&part.hashed_bytes);
        Ok(())
    }

    /// Bytes held in memory: at most one staging block and the transaction being added.
    #[cfg(test)]
    pub(crate) fn buffered_bytes(&self) -> usize {
        self.staged_bytes.len()
    }

    /// The hash of every coin added.
    ///
    /// # Errors
    /// Only [`SetHashError::StagedOffsetsInconsistent`], a defect of the hasher.
    pub fn finish(mut self) -> Result<UtxoSetHash, SetHashError> {
        self.close_transaction()?;
        self.first_pass.update(&self.staged_bytes);
        Ok(UtxoSetHash(Hash256::from_first_sha256_pass(
            self.first_pass,
        )))
    }

    /// Puts the ending transaction's outputs in numeric order, then hashes the staged
    /// bytes if they are large enough.
    fn close_transaction(&mut self) -> Result<(), SetHashError> {
        if !self.is_numeric_order {
            self.reorder_transaction_outputs()?;
        }
        self.transaction_outputs.clear();
        self.is_numeric_order = true;
        if self.staged_bytes.len() >= STAGED_BYTES_BEFORE_HASHING {
            self.first_pass.update(&self.staged_bytes);
            self.staged_bytes.clear();
        }
        self.transaction_start = self.staged_bytes.len();
        Ok(())
    }

    fn reorder_transaction_outputs(&mut self) -> Result<(), SetHashError> {
        let file_order_bytes = self.staged_bytes.split_off(self.transaction_start);
        self.transaction_outputs
            .sort_unstable_by_key(|output| output.output_index);
        for output in &self.transaction_outputs {
            let relative_start = output.start.checked_sub(self.transaction_start);
            let relative_end = output.end.checked_sub(self.transaction_start);
            let serialized = relative_start
                .zip(relative_end)
                .and_then(|(start, end)| file_order_bytes.get(start..end))
                .ok_or(SetHashError::StagedOffsetsInconsistent)?;
            self.staged_bytes.extend_from_slice(serialized);
        }
        Ok(())
    }
}

/// The bytes of one coin in the hash: txid, output index (4 bytes), height code (4), amount (8),
/// length of the script (`CompactSize`), script; the numbers little-endian.
fn write_hashed_coin(outpoint: &OutPoint, coin: &Coin, output: &mut Vec<u8>) {
    output.extend_from_slice(&outpoint.txid);
    output.extend_from_slice(&outpoint.output_index.to_le_bytes());
    output.extend_from_slice(&height_code_of(coin).to_le_bytes());
    output.extend_from_slice(&coin.amount_sats.to_le_bytes());
    let script_size = u64::try_from(coin.script_pubkey.len()).unwrap_or(u64::MAX);
    write_compact_size(output, script_size);
    output.extend_from_slice(&coin.script_pubkey);
}

/// Refuses a height the hash cannot hold.
fn check_height(outpoint: &OutPoint, coin: &Coin) -> Result<(), SetHashError> {
    if coin.height > MAX_HEIGHT {
        return Err(SetHashError::HeightAboveLimit {
            outpoint: *outpoint,
            height: coin.height,
        });
    }
    Ok(())
}

/// Consecutive transactions of a set, whole, made ready for the hash on a thread of its own: only
/// the hash itself ([`SetHasher::add_part`]) must go through a set in one order.
///
/// The coins come in the order of the hash: by txid, then by the **number** of the output, which is
/// the order of a store and not of a snapshot. A part holds the bytes of all its coins.
#[derive(Debug, Clone, Default)]
pub struct SetPart {
    hashed_bytes: Vec<u8>,
    first: Option<OutPoint>,
    last: Option<OutPoint>,
    coin_count: u64,
}

impl SetPart {
    /// No coin yet.
    #[must_use]
    pub fn new() -> SetPart {
        SetPart::default()
    }

    /// The coins added.
    #[must_use]
    pub fn coin_count(&self) -> u64 {
        self.coin_count
    }

    /// Adds the next coin.
    ///
    /// # Errors
    /// The coin does not come strictly after the previous one, or no node can hold its height; it
    /// is then not added.
    pub fn add(&mut self, outpoint: &OutPoint, coin: &Coin) -> Result<(), SetHashError> {
        check_height(outpoint, coin)?;
        if let Some(previous) = self.last
            && previous >= *outpoint
        {
            return Err(SetHashError::CoinOutOfDatabaseOrder {
                previous,
                current: *outpoint,
            });
        }
        write_hashed_coin(outpoint, coin, &mut self.hashed_bytes);
        self.first.get_or_insert(*outpoint);
        self.last = Some(*outpoint);
        self.coin_count = self.coin_count.saturating_add(1);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One coin of transaction `txid_byte`, at `output_index`, holding `amount_sats` and a
    /// script of `script_size_bytes` bytes of `OP_TRUE`.
    fn coin_at(
        txid_byte: u8,
        output_index: u32,
        amount_sats: u64,
        script_size_bytes: usize,
    ) -> SnapshotCoin {
        let mut coin = SnapshotCoin::empty();
        coin.outpoint = OutPoint {
            txid: [txid_byte; 32],
            output_index,
        };
        coin.coin.height = 1;
        coin.coin.amount_sats = amount_sats;
        coin.coin.script_pubkey = vec![0x51; script_size_bytes].into();
        coin
    }

    /// What the hasher holds stays below a staging block (64 KiB) plus the
    /// transaction being added, however many coins pass through it, even after a
    /// transaction larger than a staging block.
    #[test]
    fn derived_set_hasher_holds_at_most_one_transaction_and_one_staging_block() {
        const STAGING_BLOCK_BYTES: usize = 1 << 16;
        const LARGE_SCRIPT_BYTES: usize = 10_000;
        const LARGE_OUTPUT_COUNT: u32 = 10;
        let one_coin_bytes = |script_bytes: usize| 32 + 4 + 4 + 8 + 3 + script_bytes;
        let mut hasher = SetHasher::new();
        for output_index in 0..LARGE_OUTPUT_COUNT {
            hasher
                .add(&coin_at(0, output_index, 1, LARGE_SCRIPT_BYTES))
                .unwrap();
        }
        let large_transaction_bytes =
            usize::try_from(LARGE_OUTPUT_COUNT).unwrap() * one_coin_bytes(LARGE_SCRIPT_BYTES);
        let mut largest_buffered = hasher.buffered_bytes();
        for number in 1_u32..100_000 {
            let mut coin = coin_at(0, 0, 1, 25);
            coin.outpoint.txid[..4].copy_from_slice(&number.to_be_bytes());
            hasher.add(&coin).unwrap();
            largest_buffered = largest_buffered.max(hasher.buffered_bytes());
        }
        let bound = STAGING_BLOCK_BYTES + large_transaction_bytes + one_coin_bytes(25);
        assert!(
            largest_buffered < bound,
            "the hasher held {largest_buffered} bytes, bound {bound}"
        );
    }
}
