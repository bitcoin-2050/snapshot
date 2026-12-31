// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! A set hashed by parts, as several threads make them ready: the hash is the one of the coins
//! added one by one, wherever the cuts are between two transactions.

#![allow(
    clippy::unwrap_used,
    reason = "helpers of this test file: a failure is the test failure, with its location"
)]

mod support;

use std::slice;

use bitcoin2050_snapshot::{Coin, OutPoint, SetHashError, SetHasher, SetPart, SnapshotCoin};
use support::{FIRST, SECOND, independent_hash, read_all};

/// Outputs on both sides of 253, where the order of a snapshot leaves the order of the numbers.
const OUTPUTS_OF_A_LARGE_TRANSACTION: u32 = 300;

fn coin_at(txid_byte: u8, output_index: u32) -> SnapshotCoin {
    SnapshotCoin {
        outpoint: OutPoint {
            txid: [txid_byte; 32],
            output_index,
        },
        coin: Coin {
            height: 1,
            is_coinbase: false,
            amount_sats: u64::from(output_index),
            script_pubkey: vec![0x51].into(),
        },
    }
}

fn part_of(coins: &[SnapshotCoin]) -> SetPart {
    let mut part = SetPart::new();
    for coin in coins {
        part.add(&coin.outpoint, &coin.coin).unwrap();
    }
    part
}

/// The coins of a snapshot in the order of a store, cut in parts of `transaction_count`
/// transactions.
fn parts_of(coins: &[SnapshotCoin], transaction_count: usize) -> Vec<SetPart> {
    let mut stored = coins.to_vec();
    stored.sort_by_key(|coin| coin.outpoint);
    let same_transaction =
        |first: &SnapshotCoin, second: &SnapshotCoin| first.outpoint.txid == second.outpoint.txid;
    let transactions: Vec<&[SnapshotCoin]> = stored.chunk_by(same_transaction).collect();
    transactions
        .chunks(transaction_count)
        .map(|chunk| part_of(&chunk.concat()))
        .collect()
}

#[test]
fn passing_the_parts_of_a_set_give_its_hash() {
    for snapshot in [FIRST, SECOND] {
        let coins = read_all(snapshot.bytes().as_slice()).unwrap();
        for transaction_count in [1, 7, usize::MAX] {
            let mut hasher = SetHasher::new();
            let mut coin_count = 0;
            for part in parts_of(&coins, transaction_count) {
                hasher.add_part(&part).unwrap();
                coin_count += part.coin_count();
            }
            assert_eq!(hasher.finish().unwrap(), snapshot.set_hash());
            assert_eq!(coin_count, snapshot.coin_count);
        }
    }
}

#[test]
fn breaking_a_transaction_cut_between_two_parts_is_refused() {
    let first = coin_at(3, 0);
    let second = coin_at(3, 1);
    let mut hasher = SetHasher::new();
    hasher.add_part(&part_of(slice::from_ref(&first))).unwrap();
    let refusal = hasher
        .add_part(&part_of(slice::from_ref(&second)))
        .unwrap_err();
    let expected = SetHashError::CoinOutOfDatabaseOrder {
        previous: first.outpoint,
        current: second.outpoint,
    };
    assert_eq!(refusal, expected);
}

#[test]
fn breaking_a_part_refuses_a_coin_twice_and_a_height_above_the_limit() {
    let coin = coin_at(3, 1);
    let mut part = part_of(slice::from_ref(&coin));
    let twice = SetHashError::CoinOutOfDatabaseOrder {
        previous: coin.outpoint,
        current: coin.outpoint,
    };
    assert_eq!(part.add(&coin.outpoint, &coin.coin), Err(twice));
    let mut too_high = coin_at(4, 0);
    too_high.coin.height = 1 << 31;
    let above_limit = SetHashError::HeightAboveLimit {
        outpoint: too_high.outpoint,
        height: too_high.coin.height,
    };
    assert_eq!(
        part.add(&too_high.outpoint, &too_high.coin),
        Err(above_limit)
    );
    assert_eq!(part.coin_count(), 1);
}

#[test]
fn neutral_an_empty_part_changes_nothing() {
    let coins = [coin_at(1, 0), coin_at(2, 0)];
    let mut hasher = SetHasher::new();
    hasher.add_part(&part_of(&coins[..1])).unwrap();
    hasher.add_part(&SetPart::new()).unwrap();
    hasher.add_part(&part_of(&coins[1..])).unwrap();
    assert_eq!(hasher.finish().unwrap(), independent_hash(&coins));
}

#[test]
fn inverse_coins_added_one_by_one_go_on_after_a_part() {
    let coins = [coin_at(1, 0), coin_at(2, 0), coin_at(2, 1), coin_at(3, 0)];
    let mut hasher = SetHasher::new();
    hasher.add(&coins[0]).unwrap();
    hasher.add_part(&part_of(&coins[1..3])).unwrap();
    hasher.add(&coins[3]).unwrap();
    assert_eq!(hasher.finish().unwrap(), independent_hash(&coins));
}

#[test]
fn derived_a_part_takes_the_outputs_in_the_order_of_their_numbers() {
    let mut coins = Vec::new();
    for output_index in 0..OUTPUTS_OF_A_LARGE_TRANSACTION {
        coins.push(coin_at(9, output_index));
    }
    let mut hasher = SetHasher::new();
    hasher.add_part(&part_of(&coins)).unwrap();
    assert_eq!(hasher.finish().unwrap(), independent_hash(&coins));
}
