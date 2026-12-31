// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! `bitcoin2050-snapshot` beside `txoutset`, the other reader of these files: the same coins
//! (`tests/`), and the time each takes to read them (`cargo run --release`).

use std::io::Cursor;

use bitcoin2050_primitives::{BlockHash, Hash256, Sha256};
use bitcoin2050_snapshot::{
    Coin, ExportError, Network, OutPoint, ReadError, ReadProgress, SnapshotCoin, SnapshotMetadata,
    SnapshotReader, write_sorted_snapshot,
};
use txoutset::{ComputeAddresses, Dump, TxOut};

/// A snapshot of `coin_count` coins, two per transaction, on scripts of today: half P2WPKH, half
/// P2TR.
///
/// # Errors
///
/// None for these coins; those of the writer are passed on.
pub fn snapshot_of(coin_count: u32) -> Result<Vec<u8>, ExportError> {
    let mut coins: Vec<SnapshotCoin> = (0..coin_count).map(coin_number).collect();
    let metadata = SnapshotMetadata {
        network: Network::Mainnet,
        base_block_hash: BlockHash::from_hash(Hash256::ZERO),
        coin_count: u64::from(coin_count),
    };
    write_sorted_snapshot(Vec::new(), &metadata, &mut coins)
}

fn coin_number(number: u32) -> SnapshotCoin {
    let (opening, program_size) = if number.is_multiple_of(2) {
        ([0x00, 0x14], 20)
    } else {
        ([0x51, 0x20], 32)
    };
    let program = Sha256::digest(&number.to_be_bytes());
    let mut script_pubkey = opening.to_vec();
    script_pubkey.extend(program.iter().take(program_size));
    SnapshotCoin {
        outpoint: OutPoint {
            txid: Sha256::digest(&(number / 2).to_le_bytes()),
            output_index: number % 2,
        },
        coin: Coin {
            height: 700_000 + number % 200_000,
            is_coinbase: false,
            amount_sats: u64::from(number) * 1_000,
            script_pubkey: script_pubkey.into(),
        },
    }
}

/// Reads `snapshot` with this crate, and shows each coin to `take`.
///
/// # Errors
///
/// What [`SnapshotReader`] refuses; the coins before it were shown.
pub fn read_with_ours(
    snapshot: &[u8],
    mut take: impl FnMut(&SnapshotCoin),
) -> Result<(), ReadError> {
    let mut reader = SnapshotReader::open(snapshot)?;
    let mut coin = SnapshotCoin::empty();
    while reader.read_coin(&mut coin)? == ReadProgress::CoinRead {
        take(&coin);
    }
    Ok(())
}

/// Reads `snapshot` with `txoutset`, and shows each coin to `take`. It stops without a word at the
/// first coin it cannot read.
///
/// # Errors
///
/// The start of the file is not one it knows.
pub fn read_with_txoutset(
    snapshot: &[u8],
    mut take: impl FnMut(&TxOut),
) -> Result<(), txoutset::Error> {
    for coin in Dump::from_reader(Cursor::new(snapshot), ComputeAddresses::No)? {
        take(&coin);
    }
    Ok(())
}
