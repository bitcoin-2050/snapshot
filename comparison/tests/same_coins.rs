// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! `txoutset` shares no code with this crate, and no author: both find the same coins in the
//! snapshots of a node, and in the ones this crate writes.

#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "test helpers: a failing unwrap or index is the test failure, with its location"
)]

use std::path::Path;

use bitcoin2050_primitives::{BlockHash, Hash256};
use bitcoin2050_snapshot::{
    Coin, Network, OutPoint, ReadError, SnapshotCoin, SnapshotMetadata, SnapshotReader,
    write_sorted_snapshot,
};
use bitcoin2050_snapshot_comparison::{read_with_ours, read_with_txoutset, snapshot_of};
use txoutset::{ComputeAddresses, Dump};

const NODE_SNAPSHOTS: [&str; 2] = ["regtest-114.dat", "regtest-119.dat"];
const METADATA_SIZE_BYTES: usize = 51;
const MAX_MONEY_SATS: u64 = 21_000_000 * 100_000_000;
/// The generator of the curve, whose y is even, and the y of its opposite.
const GENERATOR_X: &str = "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
const GENERATOR_Y: &str = "483ada7726a3c4655da4fbfc0e1108a8fd17b448a68554199c47d08ffb10d4b8";
const OPPOSITE_Y: &str = "b7c52588d95c3b9aa25b0403f1eef75702e84bb7597aabe663b82f6f04ef2777";

/// A coin as either reader gives it.
#[derive(Debug, PartialEq, Eq)]
struct CoinRead {
    outpoint: String,
    height: u32,
    is_coinbase: bool,
    amount_sats: u64,
    script_pubkey: Vec<u8>,
}

/// The coins this crate reads, and how the reading ended.
fn coins_of_ours(snapshot: &[u8]) -> (Vec<CoinRead>, Result<(), ReadError>) {
    let mut coins = Vec::new();
    let outcome = read_with_ours(snapshot, |coin| {
        coins.push(CoinRead {
            outpoint: coin.outpoint.to_string(),
            height: coin.coin.height,
            is_coinbase: coin.coin.is_coinbase,
            amount_sats: coin.coin.amount_sats,
            script_pubkey: coin.coin.script_pubkey.to_vec(),
        });
    });
    (coins, outcome)
}

fn coins_of_txoutset(snapshot: &[u8]) -> Vec<CoinRead> {
    let mut coins = Vec::new();
    read_with_txoutset(snapshot, |coin| {
        coins.push(CoinRead {
            outpoint: coin.out_point.to_string(),
            height: coin.height,
            is_coinbase: coin.is_coinbase,
            amount_sats: u64::from(coin.amount),
            script_pubkey: coin.script_pubkey.to_bytes(),
        });
    })
    .unwrap();
    coins
}

/// Compares every coin, and says how many there were.
fn assert_same_coins(snapshot: &[u8]) -> usize {
    let (ours, outcome) = coins_of_ours(snapshot);
    assert_eq!(outcome, Ok(()));
    let theirs = coins_of_txoutset(snapshot);
    assert_eq!(ours.len(), theirs.len());
    for (our_coin, their_coin) in ours.iter().zip(&theirs) {
        assert_eq!(our_coin, their_coin);
    }
    ours.len()
}

fn node_snapshot(name: &str) -> Vec<u8> {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/data");
    std::fs::read(directory.join(name)).unwrap()
}

fn from_hex(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|start| u8::from_str_radix(&hex[start..start + 2], 16).unwrap())
        .collect()
}

/// One script of each of the six short forms, and scripts kept whole around them: the shortest, a
/// key on no point of the curve, today's witness programs, the longest.
fn every_form_of_script() -> Vec<Vec<u8>> {
    let hash = [0x33; 20];
    let x_coordinate = from_hex(GENERATOR_X);
    let uncompressed = |y_coordinate: &str| {
        let y_coordinate = from_hex(y_coordinate);
        [&[0x41, 0x04], &x_coordinate[..], &y_coordinate, &[0xac]].concat()
    };
    vec![
        [&[0x76, 0xa9, 0x14], &hash[..], &[0x88, 0xac]].concat(),
        [&[0xa9, 0x14], &hash[..], &[0x87]].concat(),
        [&[0x21, 0x02], &x_coordinate[..], &[0xac]].concat(),
        [&[0x21, 0x03], &x_coordinate[..], &[0xac]].concat(),
        uncompressed(GENERATOR_Y),
        uncompressed(OPPOSITE_Y),
        uncompressed(&"05".repeat(32)),
        Vec::new(),
        [&[0x00, 0x14], &hash[..]].concat(),
        [&[0x51, 0x20], &x_coordinate[..]].concat(),
        vec![0x51; 10_000],
    ]
}

/// Every form of script with the smallest, a usual and the largest values of the other fields.
fn coins_of_every_form() -> Vec<SnapshotCoin> {
    let fields = [
        (0, 0, false, 0),
        (252, 1, true, 1),
        (253, 840_000, false, 312_500_000),
        (100_000, 0x7fff_ffff, true, MAX_MONEY_SATS),
    ];
    let mut coins = Vec::new();
    for (txid_byte, script_pubkey) in (1_u8..).zip(every_form_of_script()) {
        for (output_index, height, is_coinbase, amount_sats) in fields {
            coins.push(SnapshotCoin {
                outpoint: OutPoint {
                    txid: [txid_byte; 32],
                    output_index,
                },
                coin: Coin {
                    height,
                    is_coinbase,
                    amount_sats,
                    script_pubkey: script_pubkey.clone().into(),
                },
            });
        }
    }
    coins
}

#[test]
fn passing_both_find_the_same_coins_in_the_snapshots_of_a_node() {
    let counts = NODE_SNAPSHOTS.map(|name| assert_same_coins(&node_snapshot(name)));
    assert_eq!(counts, [16_732, 16_731]);
}

#[test]
fn neutral_both_read_the_same_block_and_count_before_the_coins() {
    for name in NODE_SNAPSHOTS {
        let snapshot = node_snapshot(name);
        let ours = *SnapshotReader::open(snapshot.as_slice())
            .unwrap()
            .metadata();
        let cursor = std::io::Cursor::new(snapshot.as_slice());
        let theirs = Dump::from_reader(cursor, ComputeAddresses::No).unwrap();
        assert_eq!(
            ours.base_block_hash.to_string(),
            theirs.block_hash.to_string()
        );
        assert_eq!(ours.coin_count, theirs.utxo_set_size);
    }
}

#[test]
fn inverse_the_other_reader_finds_every_coin_this_crate_wrote() {
    let mut coins = coins_of_every_form();
    let metadata = SnapshotMetadata {
        network: Network::Mainnet,
        base_block_hash: BlockHash::from_hash(Hash256::from_bytes([0x42; 32])),
        coin_count: u64::try_from(coins.len()).unwrap(),
    };
    let snapshot = write_sorted_snapshot(Vec::new(), &metadata, &mut coins).unwrap();
    let read_back = coins_of_txoutset(&snapshot);
    assert_eq!(read_back.len(), coins.len());
    for (read_coin, written) in read_back.iter().zip(&coins) {
        assert_eq!(read_coin.outpoint, written.outpoint.to_string());
        assert_eq!(read_coin.height, written.coin.height);
        assert_eq!(read_coin.is_coinbase, written.coin.is_coinbase);
        assert_eq!(read_coin.amount_sats, written.coin.amount_sats);
        assert_eq!(read_coin.script_pubkey, written.coin.script_pubkey);
    }
    assert_eq!(assert_same_coins(&snapshot), coins.len());
}

/// The other reader stops without a word: only the count of its coins shows that some are missing.
#[test]
fn breaking_a_cut_file_ends_both_at_the_same_coin_and_this_crate_says_where() {
    let snapshot = snapshot_of(200).unwrap();
    for cut_size in METADATA_SIZE_BYTES..snapshot.len() {
        let cut = &snapshot[..cut_size];
        let (ours, outcome) = coins_of_ours(cut);
        let Err(ReadError::UnexpectedEnd { offset_bytes }) = outcome else {
            unreachable!("cut at {cut_size}: {outcome:?}");
        };
        assert!(usize::try_from(offset_bytes).unwrap() <= cut_size);
        assert_eq!(ours, coins_of_txoutset(cut), "cut at {cut_size}");
    }
}

#[test]
fn derived_the_snapshot_of_the_benchmark_reads_the_same_on_both_sides() {
    assert_eq!(assert_same_coins(&snapshot_of(1_000).unwrap()), 1_000);
}
