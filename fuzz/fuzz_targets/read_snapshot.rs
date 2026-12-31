// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The snapshot reader on arbitrary bytes:
//!
//! - it never panics, and never reserves memory from a size it read;
//! - it agrees with a second reader, that shares no code with it and reads as nodes do: a file it
//!   accepts gives the same coins to both, and it refuses one that nodes accept only for an amount
//!   above 21 million coins or for more transactions without a coin than coins;
//! - every file it accepts, once its coins pass the content checks, is written back to a file that
//!   reads to the same coins and is written back to itself;
//! - on those coins, the hash computed in one pass equals the hash of the set sorted apart.
//!
//! Most random bytes would never get past the magic bytes: when the first byte is odd, the target
//! writes a valid regtest header itself, announcing the coin count of the next two bytes, and the
//! rest is the body.

#![no_main]
#![expect(
    clippy::panic,
    reason = "a broken promise must stop the fuzzer, which keeps the input"
)]

#[path = "../../tests/support/second_reader.rs"]
mod second_reader;

use bitcoin2050_primitives::{BlockHash, Hash256, write_compact_size};
use bitcoin2050_snapshot::{
    ContentChecker, ReadError, ReadProgress, SetHasher, SnapshotCoin, SnapshotMetadata,
    SnapshotReader, SnapshotWriter, UtxoSetHash,
};
use libfuzzer_sys::fuzz_target;
use second_reader::read_as_nodes_do;

/// The largest amount of a coin, in satoshis.
const MAX_MONEY_SATS: u64 = 21_000_000 * 100_000_000;

/// Base height of the synthesized headers: any coin a 31-bit height allows passes.
const PERMISSIVE_BASE_HEIGHT: u32 = (1 << 31) - 1;
const HEADER_SELECTOR_BIT: u8 = 1;

fuzz_target!(|bytes: &[u8]| {
    let snapshot = snapshot_bytes(bytes);
    let ours = read_all(&snapshot);
    check_against_second_reader(&snapshot, &ours);
    if let Ok(coins) = &ours {
        check_round_trip(&snapshot, coins);
    }
});

/// The input as is, or a synthesized regtest header followed by the input's body.
fn snapshot_bytes(bytes: &[u8]) -> Vec<u8> {
    let Some((selector, rest)) = bytes.split_first() else {
        return Vec::new();
    };
    if selector & HEADER_SELECTOR_BIT == 0 {
        return rest.to_vec();
    }
    let Some((count_bytes, body)) = rest.split_first_chunk::<2>() else {
        return rest.to_vec();
    };
    let mut snapshot = b"utxo\xff\x02\x00\xfa\xbf\xb5\xda".to_vec();
    snapshot.extend_from_slice(BlockHash::default().as_hash().as_bytes());
    snapshot.extend_from_slice(&u64::from(u16::from_le_bytes(*count_bytes)).to_le_bytes());
    snapshot.extend_from_slice(body);
    snapshot
}

fn read_all(snapshot: &[u8]) -> Result<Vec<SnapshotCoin>, ReadError> {
    let mut reader = SnapshotReader::open(snapshot)?;
    let mut coins = Vec::new();
    let mut coin = SnapshotCoin::empty();
    while reader.read_coin(&mut coin)? == ReadProgress::CoinRead {
        coins.push(coin.clone());
    }
    Ok(coins)
}

fn check_against_second_reader(snapshot: &[u8], ours: &Result<Vec<SnapshotCoin>, ReadError>) {
    match (ours, read_as_nodes_do(snapshot)) {
        (Ok(our_coins), Some(their_coins)) => {
            assert!(
                *our_coins == their_coins,
                "the second reader finds other coins"
            );
        }
        (Ok(_), None) => panic!("the second reader refuses a file this one accepts"),
        (Err(ReadError::AmountOutOfRange { compressed, .. }), _) => check_amount(*compressed),
        // Nodes go past them one by one, and write none.
        (Err(_), None) | (Err(ReadError::TooManyEmptyGroups { .. }), Some(_)) => {}
        (Err(our_error), Some(_)) => {
            panic!("a file nodes accept is refused: {our_error}")
        }
    }
}

/// A number is refused only when its amount, in arithmetic that cannot overflow, is above 21
/// million coins.
fn check_amount(compressed: u64) {
    let shifted = u128::from(compressed) - 1;
    let (digits, zeros) = (shifted / 10, shifted % 10);
    let mantissa = if zeros < 9 {
        digits / 9 * 10 + digits % 9 + 1
    } else {
        digits + 1
    };
    let amount_sats = (0..zeros).fold(mantissa, |amount, _| amount * 10);
    assert!(
        amount_sats > u128::from(MAX_MONEY_SATS),
        "the amount of {compressed} is refused, and is {amount_sats}"
    );
}

/// The bytes of one coin in the hash of a set.
fn write_hashed_coin(coin: &SnapshotCoin, output: &mut Vec<u8>) {
    let height_code = (coin.coin.height << 1) | u32::from(coin.coin.is_coinbase);
    output.extend_from_slice(&coin.outpoint.txid);
    output.extend_from_slice(&coin.outpoint.output_index.to_le_bytes());
    output.extend_from_slice(&height_code.to_le_bytes());
    output.extend_from_slice(&coin.coin.amount_sats.to_le_bytes());
    let script_size = u64::try_from(coin.coin.script_pubkey.len()).unwrap_or(u64::MAX);
    write_compact_size(output, script_size);
    output.extend_from_slice(&coin.coin.script_pubkey);
}

/// Coins that pass the content checks write back canonically, and the canonical file is
/// a fixed point.
fn check_round_trip(snapshot: &[u8], coins: &[SnapshotCoin]) {
    let mut checker = ContentChecker::new(PERMISSIVE_BASE_HEIGHT);
    for coin in coins {
        if checker.check(coin).is_err() {
            return;
        }
    }
    let Ok(reader) = SnapshotReader::open(snapshot) else {
        panic!("a file read once cannot be opened again");
    };
    let metadata = *reader.metadata();
    let canonical = write_all(&metadata, coins);
    let Ok(canonical_coins) = read_all(&canonical) else {
        panic!("a written file cannot be read back");
    };
    assert!(
        canonical_coins == coins,
        "a written file reads to other coins"
    );
    let rewritten = write_all(&metadata, &canonical_coins);
    assert!(
        rewritten == canonical,
        "the canonical file is not a fixed point"
    );
    check_streamed_hash(coins);
}

/// The hash of coins given in the order of the file equals that of the set sorted by txid, then by
/// the number of the output.
fn check_streamed_hash(coins: &[SnapshotCoin]) {
    let mut hasher = SetHasher::new();
    for coin in coins {
        let added = hasher.add(coin);
        assert!(
            added.is_ok(),
            "coins the content checks accepted are refused by the hasher: {added:?}"
        );
    }
    let Ok(streamed) = hasher.finish() else {
        panic!("the hasher failed on accepted coins");
    };
    let mut sorted = coins.to_vec();
    sorted.sort_by_key(|coin| (coin.outpoint.txid, coin.outpoint.output_index));
    let mut serialized = Vec::new();
    for coin in &sorted {
        write_hashed_coin(coin, &mut serialized);
    }
    let independent = UtxoSetHash::from_hash(Hash256::double_sha256(&serialized));
    assert!(
        streamed == independent,
        "the streamed hash differs from the sorted set's"
    );
}

fn write_all(metadata: &SnapshotMetadata, coins: &[SnapshotCoin]) -> Vec<u8> {
    let Ok(mut writer) = SnapshotWriter::new(Vec::new(), metadata) else {
        panic!("writing to memory failed");
    };
    for coin in coins {
        if let Err(export_error) = writer.write_coin(&coin.outpoint, &coin.coin) {
            panic!("a checked coin cannot be written: {export_error}");
        }
    }
    match writer.finish() {
        Ok(written) => written,
        Err(export_error) => panic!("a checked file cannot be finished: {export_error}"),
    }
}
