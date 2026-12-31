// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Writes a snapshot, byte for byte as `dumptxoutset` writes it: nodes load it.

use std::fmt;
use std::io::{self, BufWriter, Write};

use bitcoin2050_consensus::Network;
use bitcoin2050_primitives::write_compact_size;
use bitcoin2050_utxo_store::{Coin, OutPoint};

use crate::content::{ContentChecker, ContentError};
use crate::metadata::{SnapshotMetadata, encode_metadata};
use crate::reader::COMPACT_SIZE_MAX_BYTES;
use crate::snapshot_coin::{
    MAX_HEIGHT, SnapshotCoin, compare_in_database_order, write_stored_form,
};

/// Why a snapshot cannot be written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportError {
    /// No snapshot can name this network.
    UnknownNetwork {
        /// The network of the metadata.
        network: Network,
    },
    /// The output failed.
    OutputFailed {
        /// What kind of error it is: a full disk is one, a pipe that nobody reads another.
        kind: io::ErrorKind,
        /// The error of the output.
        description: String,
    },
    /// A coin that no reader takes: out of order, above 21 million coins, that nobody can spend, or
    /// that no transaction can create.
    CoinRefused(ContentError),
    /// A height that does not fit in 31 bits.
    HeightAboveLimit {
        /// The coin.
        outpoint: OutPoint,
        /// Its height.
        height: u32,
    },
    /// The number of coins written is not the one the metadata announced.
    CoinCountMismatch {
        /// Coins announced.
        announced: u64,
        /// Coins written.
        written: u64,
    },
}

impl fmt::Display for ExportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExportError::UnknownNetwork { network } => {
                write!(formatter, "no snapshot can name the network {network:?}")
            }
            ExportError::OutputFailed { description, .. } => {
                write!(formatter, "snapshot output: {description}")
            }
            ExportError::CoinRefused(error) => write!(formatter, "{error}"),
            ExportError::HeightAboveLimit { outpoint, height } => write!(
                formatter,
                "coin {outpoint} is at height {height}, which does not fit in 31 bits"
            ),
            ExportError::CoinCountMismatch { announced, written } => {
                write!(formatter, "{written} coins written, {announced} announced")
            }
        }
    }
}

impl std::error::Error for ExportError {}

fn io_failure(io_error: &io::Error) -> ExportError {
    ExportError::OutputFailed {
        kind: io_error.kind(),
        description: io_error.to_string(),
    }
}

/// The coins of one transaction, waiting for the next one: their count is written first.
struct OpenGroup {
    txid: [u8; 32],
    coin_count: u64,
    stored_coins: Vec<u8>,
}

/// Bytes kept before they go to the output: a transaction takes some fifty of them, and a write to a file for each
/// would take most of the time.
const BUFFER_BYTES: usize = 1 << 20;

/// Writes a snapshot coin by coin, in the order [`compare_in_database_order`] gives.
///
/// It writes by pieces of 1 MiB: give it a file as it is. Until [`SnapshotWriter::finish`], the file is not whole.
///
/// [`compare_in_database_order`]: crate::compare_in_database_order
pub struct SnapshotWriter<Sink: Write> {
    sink: BufWriter<Sink>,
    announced_coin_count: u64,
    written_coin_count: u64,
    /// The judge of the coins read: what is written reads back.
    checker: ContentChecker,
    group: Option<OpenGroup>,
}

impl<Sink: Write> fmt::Debug for SnapshotWriter<Sink> {
    /// Without its buffer: it holds a megabyte of the file.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SnapshotWriter")
            .field("announced_coin_count", &self.announced_coin_count)
            .field("written_coin_count", &self.written_coin_count)
            .finish_non_exhaustive()
    }
}

impl<Sink: Write> SnapshotWriter<Sink> {
    /// Writes the metadata; the coins follow with [`SnapshotWriter::write_coin`].
    ///
    /// # Errors
    /// The output fails.
    pub fn new(
        sink: Sink,
        metadata: &SnapshotMetadata,
    ) -> Result<SnapshotWriter<Sink>, ExportError> {
        let encoded_metadata = encode_metadata(metadata).ok_or(ExportError::UnknownNetwork {
            network: metadata.network,
        })?;
        let mut sink = BufWriter::with_capacity(BUFFER_BYTES, sink);
        sink.write_all(&encoded_metadata)
            .map_err(|io_error| io_failure(&io_error))?;
        Ok(SnapshotWriter {
            sink,
            announced_coin_count: metadata.coin_count,
            written_coin_count: 0,
            // The metadata does not give the height of the base block: no height is above it.
            checker: ContentChecker::new(MAX_HEIGHT),
            group: None,
        })
    }

    /// Writes the next coin. A refused coin leaves the writer as it was.
    ///
    /// # Errors
    /// A coin no reader takes, a coin out of order, or the output fails.
    pub fn write_coin(&mut self, outpoint: &OutPoint, coin: &Coin) -> Result<(), ExportError> {
        if coin.height > MAX_HEIGHT {
            return Err(ExportError::HeightAboveLimit {
                outpoint: *outpoint,
                height: coin.height,
            });
        }
        self.checker
            .check_coin(*outpoint, coin)
            .map_err(ExportError::CoinRefused)?;
        let is_new_transaction = self
            .group
            .as_ref()
            .is_some_and(|group| group.txid != outpoint.txid);
        if is_new_transaction {
            self.flush_group()?;
        }
        // After a flush there is no group: the transaction's own starts here.
        let group = self.group.get_or_insert_with(|| OpenGroup {
            txid: outpoint.txid,
            coin_count: 0,
            stored_coins: Vec::new(),
        });
        write_compact_size(&mut group.stored_coins, u64::from(outpoint.output_index));
        write_stored_form(coin, &mut group.stored_coins).map_err(|_| {
            ExportError::CoinRefused(ContentError::AmountAboveMaxMoney {
                outpoint: *outpoint,
                amount_sats: coin.amount_sats,
            })
        })?;
        group.coin_count = group.coin_count.saturating_add(1);
        self.written_coin_count = self.written_coin_count.saturating_add(1);
        Ok(())
    }

    fn flush_group(&mut self) -> Result<(), ExportError> {
        let Some(group) = self.group.take() else {
            return Ok(());
        };
        let mut header = Vec::with_capacity(group.txid.len() + COMPACT_SIZE_MAX_BYTES);
        header.extend_from_slice(&group.txid);
        write_compact_size(&mut header, group.coin_count);
        self.sink
            .write_all(&header)
            .and_then(|()| self.sink.write_all(&group.stored_coins))
            .map_err(|io_error| io_failure(&io_error))
    }

    /// Writes the last transaction, checks the count, and gives the output back.
    ///
    /// # Errors
    /// Fewer or more coins than announced, or the output fails.
    pub fn finish(mut self) -> Result<Sink, ExportError> {
        self.flush_group()?;
        if self.written_coin_count != self.announced_coin_count {
            return Err(ExportError::CoinCountMismatch {
                announced: self.announced_coin_count,
                written: self.written_coin_count,
            });
        }
        let mut sink = self
            .sink
            .into_inner()
            .map_err(|unwritten| io_failure(unwritten.error()))?;
        sink.flush().map_err(|io_error| io_failure(&io_error))?;
        Ok(sink)
    }
}

/// Writes `coins` as a snapshot, after sorting them.
///
/// # Errors
/// Two coins with the same outpoint, a coin no node can hold, a count that differs from
/// the metadata, or the output fails.
pub fn write_sorted_snapshot<Sink: Write>(
    sink: Sink,
    metadata: &SnapshotMetadata,
    coins: &mut [SnapshotCoin],
) -> Result<Sink, ExportError> {
    coins.sort_unstable_by(|first, second| {
        compare_in_database_order(&first.outpoint, &second.outpoint)
    });
    let mut writer = SnapshotWriter::new(sink, metadata)?;
    for snapshot_coin in coins.iter() {
        writer.write_coin(&snapshot_coin.outpoint, &snapshot_coin.coin)?;
    }
    writer.finish()
}
