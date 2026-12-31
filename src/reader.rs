// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Reads a snapshot written by `dumptxoutset`, coin by coin.
//!
//! After the metadata, the coins come by transaction: the txid, how many coins (`CompactSize`),
//! then for each its output index (`CompactSize`), its height code, its compressed amount and its
//! script, as a node keeps them (`bitcoin2050-compact-encoding`).
//!
//! It refuses what every node refuses: a number not in its shortest form or too large, a
//! transaction with more coins than are left, a byte after the last coin. It is stricter on two
//! points, on files that no node writes: an amount above 21 million coins is refused where it is
//! read ([`ReadError::AmountOutOfRange`]), and so is an endless line of transactions without a
//! coin, which nodes go past one by one ([`ReadError::TooManyEmptyGroups`]).
//!
//! The file comes from outside: no size read from it is ever reserved, the only buffer has a fixed
//! size, and a script is never longer than the longest one that can be spent. What the coins may
//! contain is judged afterwards, by [`ContentChecker`](crate::ContentChecker).

use std::fmt;
use std::io::{self, Read};

use bitcoin2050_compact_encoding::{
    MAX_VAR_INT_SIZE_BYTES, VarIntError, decompress_amount, read_var_int,
};
use bitcoin2050_primitives::constants::MAX_SCRIPT_SIZE_BYTES;
use bitcoin2050_primitives::{ByteReader, DecodeError, DecodeErrorKind};
use bitcoin2050_utxo_store::OutPoint;

use crate::metadata::{METADATA_SIZE_BYTES, MetadataError, SnapshotMetadata, decode_metadata};
use crate::parts::SnapshotPart;
use crate::script_form::{
    SCRIPT_READ_FOR_AN_OVERLONG_ONE, StoredScript, classify_size_code, restore_script,
};
use crate::snapshot_coin::{MAX_VAR_INT_32_BYTES, SnapshotCoin, split_height_code};

/// Bytes read from the source at once.
const READ_BUFFER_BYTES: usize = 4 << 20;
const TXID_SIZE_BYTES: usize = 32;
/// The longest `CompactSize`: a prefix and eight bytes.
pub(crate) const COMPACT_SIZE_MAX_BYTES: usize = 9;
/// The longest group header: a txid and its coin count.
const GROUP_HEADER_MAX_BYTES: usize = TXID_SIZE_BYTES + COMPACT_SIZE_MAX_BYTES;
/// The longest coin header: output index, height code, compressed amount, script size.
const COIN_HEADER_MAX_BYTES: usize =
    COMPACT_SIZE_MAX_BYTES + MAX_VAR_INT_32_BYTES + MAX_VAR_INT_SIZE_BYTES + MAX_VAR_INT_32_BYTES;

/// The most transactions without a coin that a file may have, whatever it announces: 33 megabytes of them.
const MOST_EMPTY_GROUPS: u64 = 1 << 20;

// A whole coin header and the longest stored script fit in the buffer at once.
const _: () = assert!(READ_BUFFER_BYTES >= COIN_HEADER_MAX_BYTES + MAX_SCRIPT_SIZE_BYTES);

/// Why a snapshot cannot be decoded. Offsets count bytes from the start of the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadError {
    /// The source failed.
    SourceFailed {
        /// Offset of the first byte not read.
        offset_bytes: u64,
        /// The error of the source.
        description: String,
    },
    /// The metadata is refused.
    Metadata(MetadataError),
    /// The file ends inside a value.
    UnexpectedEnd {
        /// Offset of the value that could not be read.
        offset_bytes: u64,
    },
    /// A `CompactSize` written longer than its value needs.
    NonCanonicalCompactSize {
        /// Offset of the `CompactSize`.
        offset_bytes: u64,
        /// Its value.
        value: u64,
    },
    /// A count or an output index above the largest any list may have, 33,554,432.
    CompactSizeAboveLimit {
        /// Offset of the `CompactSize`.
        offset_bytes: u64,
        /// Its value.
        value: u64,
    },
    /// A height, an amount or a script size above the integer it is read into.
    VarIntAboveWidth {
        /// Offset of the number.
        offset_bytes: u64,
        /// The largest value of that integer.
        max_value: u64,
    },
    /// An amount that is no amount: its compressed form stands for more than 21 million coins, or
    /// for more than 64 bits hold. No node writes one; other readers may take what is left of it
    /// after the overflow.
    AmountOutOfRange {
        /// Offset of the amount.
        offset_bytes: u64,
        /// Its compressed form.
        compressed: u64,
    },
    /// A transaction announces more coins than the metadata leaves.
    GroupLargerThanRemaining {
        /// Offset of the group.
        offset_bytes: u64,
        /// Coins announced by the group.
        announced: u64,
        /// Coins the metadata still promises.
        remaining: u64,
    },
    /// More transactions without a coin than coins in the whole file, or than 1,048,576. Nodes write none, and go past those that
    /// they find; a file of zeros is an endless line of them, which would never give a coin nor an error.
    TooManyEmptyGroups {
        /// Offset of the first one too many.
        offset_bytes: u64,
        /// Coins announced by the metadata.
        coin_count: u64,
    },
    /// Bytes follow the last coin the metadata announced.
    TrailingBytes {
        /// Offset of the first extra byte.
        offset_bytes: u64,
    },
    /// The reader of `bitcoin2050-primitives` gave an error that reading a number cannot give: a
    /// defect, reported rather than taken for an early end.
    UnexpectedPrimitiveError {
        /// Offset of the value.
        offset_bytes: u64,
        /// The error.
        description: String,
    },
    /// The reader's own buffer accounting broke an invariant: a defect of the reader,
    /// never of the file.
    BufferAccountingDefect {
        /// Offset where it was seen.
        offset_bytes: u64,
    },
}

impl ReadError {
    /// Where in the file; the metadata tells its own place.
    fn offset_bytes(&self) -> Option<u64> {
        match self {
            ReadError::Metadata(_) => None,
            ReadError::SourceFailed { offset_bytes, .. }
            | ReadError::UnexpectedEnd { offset_bytes }
            | ReadError::NonCanonicalCompactSize { offset_bytes, .. }
            | ReadError::CompactSizeAboveLimit { offset_bytes, .. }
            | ReadError::VarIntAboveWidth { offset_bytes, .. }
            | ReadError::AmountOutOfRange { offset_bytes, .. }
            | ReadError::GroupLargerThanRemaining { offset_bytes, .. }
            | ReadError::TooManyEmptyGroups { offset_bytes, .. }
            | ReadError::TrailingBytes { offset_bytes }
            | ReadError::UnexpectedPrimitiveError { offset_bytes, .. }
            | ReadError::BufferAccountingDefect { offset_bytes } => Some(*offset_bytes),
        }
    }
}

impl fmt::Display for ReadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(offset_bytes) = self.offset_bytes() {
            write!(formatter, "snapshot, byte {offset_bytes}: ")?;
        }
        match self {
            ReadError::Metadata(error) => write!(formatter, "{error}"),
            ReadError::SourceFailed { description, .. } => formatter.write_str(description),
            ReadError::UnexpectedEnd { .. } => formatter.write_str("it ends inside a value"),
            ReadError::NonCanonicalCompactSize { value, .. } => {
                write!(formatter, "non-canonical CompactSize for {value}")
            }
            ReadError::CompactSizeAboveLimit { value, .. } => {
                write!(formatter, "count or output index {value} too large")
            }
            ReadError::VarIntAboveWidth { max_value, .. } => {
                write!(formatter, "number above {max_value}")
            }
            ReadError::AmountOutOfRange { compressed, .. } => write!(
                formatter,
                "amount above 21 million coins (compressed: {compressed})"
            ),
            ReadError::GroupLargerThanRemaining {
                announced,
                remaining,
                ..
            } => write!(
                formatter,
                "a transaction announces {announced} coins, {remaining} remain"
            ),
            ReadError::TooManyEmptyGroups { coin_count, .. } if *coin_count > MOST_EMPTY_GROUPS => {
                write!(
                    formatter,
                    "more than {MOST_EMPTY_GROUPS} transactions without a coin"
                )
            }
            ReadError::TooManyEmptyGroups { coin_count, .. } => write!(
                formatter,
                "more transactions without a coin than the {coin_count} coins announced"
            ),
            ReadError::TrailingBytes { .. } => formatter.write_str("bytes after the last coin"),
            ReadError::UnexpectedPrimitiveError { description, .. } => {
                write!(formatter, "unexpected decoding error: {description}")
            }
            ReadError::BufferAccountingDefect { .. } => {
                formatter.write_str("the reader lost count of its buffer")
            }
        }
    }
}

impl std::error::Error for ReadError {}

/// What [`SnapshotReader::read_coin`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadProgress {
    /// The next coin was read into the caller's coin.
    CoinRead,
    /// Every announced coin was read, and nothing follows them.
    AllCoinsRead,
}

/// A fixed buffer over the source, with the file offset of its first unread byte.
///
/// Invariant: `start <= end <= buffer.len()`. Every method keeps it; where a slice
/// accessor still needs a fallback, the fallback is an empty slice, which makes the
/// next read fail (fail closed), never succeed on wrong bytes.
struct BufferedInput<Source> {
    source: Source,
    buffer: Box<[u8]>,
    start: usize,
    end: usize,
    offset_of_start: u64,
    is_source_exhausted: bool,
}

impl<Source: Read> BufferedInput<Source> {
    /// The bytes of `source`, whose first one is at `offset_bytes` of the file.
    fn starting_at(offset_bytes: u64, source: Source) -> BufferedInput<Source> {
        BufferedInput {
            source,
            buffer: vec![0; READ_BUFFER_BYTES].into_boxed_slice(),
            start: 0,
            end: 0,
            offset_of_start: offset_bytes,
            is_source_exhausted: false,
        }
    }

    fn available(&self) -> &[u8] {
        self.buffer.get(self.start..self.end).unwrap_or_default()
    }

    fn accounting_defect(&self) -> ReadError {
        ReadError::BufferAccountingDefect {
            offset_bytes: self.offset_of_start,
        }
    }

    /// Reads until `wanted` bytes are available, or the source ends.
    #[inline]
    fn fill_at_least(&mut self, wanted: usize) -> Result<(), ReadError> {
        if self.available().len() >= wanted || self.is_source_exhausted {
            return Ok(());
        }
        self.fill_again(wanted)
    }

    /// Once every four megabytes: out of the way of the coins, that nearly all find their bytes there.
    #[cold]
    fn fill_again(&mut self, wanted: usize) -> Result<(), ReadError> {
        let available_bytes = self.available().len();
        self.buffer.copy_within(self.start..self.end, 0);
        self.start = 0;
        self.end = available_bytes;
        while self.end < wanted && !self.is_source_exhausted {
            self.read_more()?;
        }
        Ok(())
    }

    fn read_more(&mut self) -> Result<(), ReadError> {
        let Some(free_space) = self.buffer.get_mut(self.end..) else {
            return Err(self.accounting_defect());
        };
        match self.source.read(free_space) {
            Ok(0) => self.is_source_exhausted = true,
            Ok(read_bytes) => {
                self.end = self
                    .end
                    .checked_add(read_bytes)
                    .filter(|end| *end <= self.buffer.len())
                    .ok_or_else(|| self.accounting_defect())?;
            }
            Err(io_error) if io_error.kind() == io::ErrorKind::Interrupted => {}
            Err(io_error) => {
                return Err(ReadError::SourceFailed {
                    offset_bytes: self
                        .offset_of_start
                        .saturating_add(self.available_as_offset()),
                    description: io_error.to_string(),
                });
            }
        }
        Ok(())
    }

    fn available_as_offset(&self) -> u64 {
        u64::try_from(self.available().len()).unwrap_or(u64::MAX)
    }

    /// Consumes `consumed_bytes` available bytes; asking for more is a defect.
    fn consume(&mut self, consumed_bytes: usize) -> Result<(), ReadError> {
        if consumed_bytes > self.available().len() {
            return Err(self.accounting_defect());
        }
        self.start += consumed_bytes;
        let consumed_offset =
            u64::try_from(consumed_bytes).map_err(|_| self.accounting_defect())?;
        self.offset_of_start = self.offset_of_start.saturating_add(consumed_offset);
        Ok(())
    }

    /// The next `size_bytes` bytes, consumed.
    fn take(&mut self, size_bytes: usize) -> Result<&[u8], ReadError> {
        self.fill_at_least(size_bytes)?;
        if self.available().len() < size_bytes {
            return Err(ReadError::UnexpectedEnd {
                offset_bytes: self.offset_of_start,
            });
        }
        let taken_start = self.start;
        self.consume(size_bytes)?;
        self.buffer
            .get(taken_start..self.start)
            .ok_or(ReadError::BufferAccountingDefect {
                offset_bytes: self.offset_of_start,
            })
    }

    /// Skips `skipped_bytes` bytes without keeping them.
    fn skip(&mut self, skipped_bytes: u64) -> Result<(), ReadError> {
        let value_offset = self.offset_of_start;
        let mut left_bytes = skipped_bytes;
        while left_bytes > 0 {
            self.fill_at_least(1)?;
            let available_bytes = self.available().len();
            if available_bytes == 0 {
                return Err(ReadError::UnexpectedEnd {
                    offset_bytes: value_offset,
                });
            }
            let skipped_now = usize::try_from(left_bytes)
                .map_or(available_bytes, |left| left.min(available_bytes));
            self.consume(skipped_now)?;
            let skipped_now_offset =
                u64::try_from(skipped_now).map_err(|_| self.accounting_defect())?;
            left_bytes = left_bytes
                .checked_sub(skipped_now_offset)
                .ok_or_else(|| self.accounting_defect())?;
        }
        Ok(())
    }
}

/// A size in the units of a file; no buffer is larger than 64 bits count.
fn size_as_u64(size_bytes: usize) -> u64 {
    u64::try_from(size_bytes).unwrap_or(u64::MAX)
}

/// The fields before a coin's script.
struct CoinHeader {
    output_index: u32,
    height_code: u32,
    amount_sats: u64,
    script_size_code: u64,
    size_bytes: usize,
}

/// Reads a snapshot coin by coin, in file order.
pub struct SnapshotReader<Source> {
    input: BufferedInput<Source>,
    metadata: SnapshotMetadata,
    coins_left: u64,
    /// How many more transactions without a coin it goes past.
    empty_groups_left: u64,
    group_txid: [u8; TXID_SIZE_BYTES],
    group_coins_left: u64,
    script_buffer: Vec<u8>,
    /// Why the reading ended: a source that failed once would else go on in the middle of a coin.
    failure: Option<ReadError>,
}

impl<Source> fmt::Debug for SnapshotReader<Source> {
    /// Without its buffers: they hold four megabytes of the file.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SnapshotReader")
            .field("metadata", &self.metadata)
            .field("coins_left", &self.coins_left)
            .finish_non_exhaustive()
    }
}

impl<Source: Read> SnapshotReader<Source> {
    /// Reads the metadata; the coins follow with [`SnapshotReader::read_coin`]. It reads the source
    /// 4 MiB at a time: give it a file as it is.
    ///
    /// # Errors
    ///
    /// The source fails, ends inside the metadata, or the metadata is refused. A file of another kind is
    /// said to be no snapshot, however short it is; one that starts as a snapshot and stops too early is
    /// said to end inside a value.
    pub fn open(source: Source) -> Result<SnapshotReader<Source>, ReadError> {
        let mut input = BufferedInput::starting_at(0, source);
        input.fill_at_least(METADATA_SIZE_BYTES)?;
        let metadata = match decode_metadata(input.available()) {
            Ok(metadata) => metadata,
            Err(MetadataError::Truncated { .. }) => {
                return Err(ReadError::UnexpectedEnd { offset_bytes: 0 });
            }
            Err(refusal) => return Err(ReadError::Metadata(refusal)),
        };
        input.consume(METADATA_SIZE_BYTES)?;
        Ok(SnapshotReader {
            input,
            metadata,
            coins_left: metadata.coin_count,
            empty_groups_left: metadata.coin_count.min(MOST_EMPTY_GROUPS),
            group_txid: [0; TXID_SIZE_BYTES],
            group_coins_left: 0,
            script_buffer: Vec::new(),
            failure: None,
        })
    }

    /// Reads the coins of `part`, which `source` holds from its first byte, and nothing after them.
    pub(crate) fn of_part(
        part: &SnapshotPart,
        source: Source,
        metadata: SnapshotMetadata,
    ) -> SnapshotReader<Source> {
        SnapshotReader {
            input: BufferedInput::starting_at(part.offset_bytes, source),
            metadata,
            coins_left: part.coin_count,
            empty_groups_left: part.empty_groups_left,
            group_txid: [0; TXID_SIZE_BYTES],
            group_coins_left: 0,
            script_buffer: Vec::new(),
            failure: None,
        }
    }

    /// The metadata of the snapshot.
    #[must_use]
    pub fn metadata(&self) -> &SnapshotMetadata {
        &self.metadata
    }

    /// Bytes of the file read so far.
    #[must_use]
    pub fn position_bytes(&self) -> u64 {
        self.input.offset_of_start
    }

    /// Reads the next coin into `coin`, reusing its script buffer.
    ///
    /// # Errors
    /// Any [`ReadError`]: the coin is then left in an unspecified state, and nothing more is read. Every
    /// call that follows gives the same error; to try again, open the file again.
    pub fn read_coin(&mut self, coin: &mut SnapshotCoin) -> Result<ReadProgress, ReadError> {
        self.until_a_failure(|reader| {
            if reader.go_to_next_coin()? == ReadProgress::AllCoinsRead {
                return Ok(ReadProgress::AllCoinsRead);
            }
            reader.read_coin_body(coin)?;
            reader.count_coin()?;
            Ok(ReadProgress::CoinRead)
        })
    }

    /// What `read` gives, or the failure that ended the reading, kept from the first one on.
    fn until_a_failure<Value>(
        &mut self,
        read: impl FnOnce(&mut Self) -> Result<Value, ReadError>,
    ) -> Result<Value, ReadError> {
        if let Some(failure) = &self.failure {
            return Err(failure.clone());
        }
        read(self).map_err(|failure| self.keep(failure))
    }

    /// Out of the way of the coins, that nearly all are read.
    #[cold]
    fn keep(&mut self, failure: ReadError) -> ReadError {
        self.failure = Some(failure.clone());
        failure
    }

    /// The coins not read yet.
    pub(crate) fn coins_left(&self) -> u64 {
        self.coins_left
    }

    /// How many more transactions without a coin it would go past.
    pub(crate) fn empty_groups_left(&self) -> u64 {
        self.empty_groups_left
    }

    /// Reads the headers up to the next coin, whose txid it gives: `None` after the last coin.
    pub(crate) fn next_txid(&mut self) -> Result<Option<[u8; TXID_SIZE_BYTES]>, ReadError> {
        let progress = self.until_a_failure(Self::go_to_next_coin)?;
        Ok((progress == ReadProgress::CoinRead).then_some(self.group_txid))
    }

    /// Goes past the next coin, which [`SnapshotReader::next_txid`] found, and says which it was: its
    /// numbers are read and refused as [`SnapshotReader::read_coin`] does, its script is not rebuilt.
    pub(crate) fn skip_coin(&mut self) -> Result<OutPoint, ReadError> {
        self.until_a_failure(Self::pass_coin)
    }

    fn pass_coin(&mut self) -> Result<OutPoint, ReadError> {
        let header = self.read_coin_header()?;
        let script_size_bytes = match classify_size_code(header.script_size_code) {
            StoredScript::Special(form) => size_as_u64(form.payload_size_bytes()),
            StoredScript::Plain { size_bytes } => size_as_u64(size_bytes),
            StoredScript::Overlong { skipped_bytes } => skipped_bytes,
        };
        self.input.skip(script_size_bytes)?;
        self.count_coin()?;
        Ok(OutPoint {
            txid: self.group_txid,
            output_index: header.output_index,
        })
    }

    fn go_to_next_coin(&mut self) -> Result<ReadProgress, ReadError> {
        while self.group_coins_left == 0 {
            if self.coins_left == 0 {
                self.expect_end()?;
                return Ok(ReadProgress::AllCoinsRead);
            }
            self.read_group_header()?;
        }
        Ok(ReadProgress::CoinRead)
    }

    fn count_coin(&mut self) -> Result<(), ReadError> {
        // Both counts are above zero here: the reader is in a group with coins, and a group never
        // announces more coins than remain.
        let defect = || self.input.accounting_defect();
        self.group_coins_left = self.group_coins_left.checked_sub(1).ok_or_else(defect)?;
        self.coins_left = self.coins_left.checked_sub(1).ok_or_else(defect)?;
        Ok(())
    }

    fn expect_end(&mut self) -> Result<(), ReadError> {
        self.input.fill_at_least(1)?;
        if !self.input.available().is_empty() {
            return Err(ReadError::TrailingBytes {
                offset_bytes: self.input.offset_of_start,
            });
        }
        Ok(())
    }

    fn read_group_header(&mut self) -> Result<(), ReadError> {
        self.input.fill_at_least(GROUP_HEADER_MAX_BYTES)?;
        let group_offset = self.input.offset_of_start;
        let mut header = ByteReader::new(self.input.available());
        let txid = header
            .read_array::<TXID_SIZE_BYTES>()
            .map_err(|decode_error| error_at(group_offset, &decode_error))?;
        let announced = header
            .read_size_or_count()
            .map_err(|decode_error| error_at(group_offset, &decode_error))?;
        let header_size_bytes = header.consumed_bytes();
        let announced = u64::try_from(announced).map_err(|_| self.input.accounting_defect())?;
        if announced > self.coins_left {
            return Err(ReadError::GroupLargerThanRemaining {
                offset_bytes: group_offset,
                announced,
                remaining: self.coins_left,
            });
        }
        if announced == 0 {
            let left = self.empty_groups_left.checked_sub(1);
            self.empty_groups_left = left.ok_or(ReadError::TooManyEmptyGroups {
                offset_bytes: group_offset,
                coin_count: self.metadata.coin_count,
            })?;
        }
        self.input.consume(header_size_bytes)?;
        self.group_txid = txid;
        self.group_coins_left = announced;
        Ok(())
    }

    fn read_coin_header(&mut self) -> Result<CoinHeader, ReadError> {
        self.input.fill_at_least(COIN_HEADER_MAX_BYTES)?;
        let coin_offset = self.input.offset_of_start;
        let header = parse_coin_header(self.input.available(), coin_offset)?;
        self.input.consume(header.size_bytes)?;
        Ok(header)
    }

    fn read_coin_body(&mut self, coin: &mut SnapshotCoin) -> Result<(), ReadError> {
        let header = self.read_coin_header()?;
        let script = &mut coin.coin.script_pubkey;
        match classify_size_code(header.script_size_code) {
            StoredScript::Special(form) => {
                let payload = self.input.take(form.payload_size_bytes())?;
                restore_script(form, payload, &mut self.script_buffer);
                script.replace_with(&self.script_buffer);
            }
            StoredScript::Plain { size_bytes } => {
                script.replace_with(self.input.take(size_bytes)?);
            }
            StoredScript::Overlong { skipped_bytes } => {
                self.input.skip(skipped_bytes)?;
                script.replace_with(&SCRIPT_READ_FOR_AN_OVERLONG_ONE);
            }
        }
        let (height, is_coinbase) = split_height_code(header.height_code);
        coin.outpoint.txid = self.group_txid;
        coin.outpoint.output_index = header.output_index;
        coin.coin.height = height;
        coin.coin.is_coinbase = is_coinbase;
        coin.coin.amount_sats = header.amount_sats;
        Ok(())
    }
}

/// Parses the fields before a coin's script from `available`, the buffered bytes that start at file
/// offset `coin_offset`.
fn parse_coin_header(available: &[u8], coin_offset: u64) -> Result<CoinHeader, ReadError> {
    let mut reader = ByteReader::new(available);
    let output_index = reader
        .read_size_or_count()
        .map_err(|decode_error| error_at(coin_offset, &decode_error))?;
    // `read_size_or_count` gives at most 33,554,432: within 32 bits.
    let output_index =
        u32::try_from(output_index).map_err(|_| ReadError::BufferAccountingDefect {
            offset_bytes: coin_offset,
        })?;
    let height_code = read_var_int_32_at(&mut reader, coin_offset)?;
    let amount_sats = read_amount_at(&mut reader, coin_offset)?;
    let script_size_code = read_var_int_32_at(&mut reader, coin_offset)?;
    Ok(CoinHeader {
        output_index,
        height_code,
        amount_sats,
        script_size_code: u64::from(script_size_code),
        size_bytes: reader.consumed_bytes(),
    })
}

/// Reads a compressed amount. Every node writes amounts of at most 21 million coins; a number that
/// stands for more is refused here, before arithmetic on 64 bits could wrap and make it look valid.
fn read_amount_at(reader: &mut ByteReader<'_>, base_offset: u64) -> Result<u64, ReadError> {
    let offset_bytes = offset_of(base_offset, reader.consumed_bytes());
    let compressed = read_var_int_at(reader, u64::MAX, base_offset)?;
    decompress_amount(compressed).map_err(|_| ReadError::AmountOutOfRange {
        offset_bytes,
        compressed,
    })
}

/// File offset of `position` in a buffer that starts at `base_offset`.
fn offset_of(base_offset: u64, position: usize) -> u64 {
    let position_offset = u64::try_from(position).unwrap_or(u64::MAX);
    base_offset.saturating_add(position_offset)
}

fn var_int_error_at(var_int_error: VarIntError, value_offset: u64) -> ReadError {
    match var_int_error {
        VarIntError::Truncated => ReadError::UnexpectedEnd {
            offset_bytes: value_offset,
        },
        VarIntError::AboveLargest { largest } => ReadError::VarIntAboveWidth {
            offset_bytes: value_offset,
            max_value: largest,
        },
    }
}

/// Reads the number at the position of `reader`, whose input starts at file offset `base_offset`.
fn read_var_int_at(
    reader: &mut ByteReader<'_>,
    largest: u64,
    base_offset: u64,
) -> Result<u64, ReadError> {
    let value_offset = offset_of(base_offset, reader.consumed_bytes());
    read_var_int(reader, largest).map_err(|error| var_int_error_at(error, value_offset))
}

fn read_var_int_32_at(reader: &mut ByteReader<'_>, base_offset: u64) -> Result<u32, ReadError> {
    let value_offset = offset_of(base_offset, reader.consumed_bytes());
    let value = read_var_int_at(reader, u64::from(u32::MAX), base_offset)?;
    // `read_var_int` refused anything above 32 bits.
    u32::try_from(value).map_err(|_| ReadError::BufferAccountingDefect {
        offset_bytes: value_offset,
    })
}

/// The snapshot error for a decoding error at `base_offset`.
fn error_at(base_offset: u64, decode_error: &DecodeError) -> ReadError {
    let position = u64::try_from(decode_error.position_bytes).unwrap_or(u64::MAX);
    let offset_bytes = base_offset.saturating_add(position);
    match decode_error.kind {
        DecodeErrorKind::UnexpectedEnd { .. } => ReadError::UnexpectedEnd { offset_bytes },
        DecodeErrorKind::NonCanonicalCompactSize { value } => ReadError::NonCanonicalCompactSize {
            offset_bytes,
            value,
        },
        DecodeErrorKind::SizeOrCountAboveLimit { value, .. } => ReadError::CompactSizeAboveLimit {
            offset_bytes,
            value,
        },
        // `read_array` and `read_size_or_count` give only the three kinds above. Any other is
        // reported as such, never as an early end.
        DecodeErrorKind::SuperfluousWitnessRecord
        | DecodeErrorKind::UnknownTransactionOptionalData { .. }
        | DecodeErrorKind::TrailingBytes { .. }
        | DecodeErrorKind::RangeNotRead { .. } => ReadError::UnexpectedPrimitiveError {
            offset_bytes,
            description: decode_error.to_string(),
        },
    }
}
