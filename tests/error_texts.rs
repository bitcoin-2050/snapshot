// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Every error says what went wrong, where and with which values, and is a standard error, so that it
//! goes through `Box<dyn Error>`.

use std::error::Error;

use bitcoin2050_primitives::{BlockHash, Hash256};
use bitcoin2050_snapshot::{
    ContentError, ExportError, HashHexError, Network, OutPoint, ReadError, SetHashError,
    SnapshotFileError, StoredSetError, UtxoSetHash, VerifyError,
};
use bitcoin2050_utxo_store::EngineError;

const COIN: OutPoint = OutPoint {
    txid: [0xab; 32],
    output_index: 7,
};
const COIN_BEFORE: OutPoint = OutPoint {
    txid: [0xaa; 32],
    output_index: 9,
};
/// A height of 32 bits.
const HEIGHT: u32 = 1 << 31;

/// `text`, with the two coins and the two transactions in the place of their names.
fn with_the_coins(text: &str) -> String {
    text.replace("COIN_BEFORE", &format!("{}:9", "aa".repeat(32)))
        .replace("COIN", &format!("{}:7", "ab".repeat(32)))
        .replace("TXID", &"ab".repeat(32))
}

fn assert_texts(cases: &[(&dyn Error, &str)]) {
    for (error, expected_text) in cases {
        assert_eq!(error.to_string(), with_the_coins(expected_text));
    }
}

#[test]
fn derived_a_file_that_does_not_decode_says_where() {
    let offset_bytes = 51;
    assert_texts(&[
        (
            &ReadError::SourceFailed {
                offset_bytes,
                description: "the disk is gone".to_owned(),
            },
            "snapshot, byte 51: the disk is gone",
        ),
        (
            &ReadError::UnexpectedEnd { offset_bytes },
            "snapshot, byte 51: it ends inside a value",
        ),
        (
            &ReadError::NonCanonicalCompactSize {
                offset_bytes,
                value: 1,
            },
            "snapshot, byte 51: non-canonical CompactSize for 1",
        ),
        (
            &ReadError::CompactSizeAboveLimit {
                offset_bytes,
                value: 33_554_433,
            },
            "snapshot, byte 51: count or output index 33554433 too large",
        ),
        (
            &ReadError::VarIntAboveWidth {
                offset_bytes,
                max_value: 4_294_967_295,
            },
            "snapshot, byte 51: number above 4294967295",
        ),
        (
            &ReadError::GroupLargerThanRemaining {
                offset_bytes,
                announced: 3,
                remaining: 2,
            },
            "snapshot, byte 51: a transaction announces 3 coins, 2 remain",
        ),
        (
            &ReadError::TrailingBytes { offset_bytes },
            "snapshot, byte 51: bytes after the last coin",
        ),
        (
            &ReadError::UnexpectedPrimitiveError {
                offset_bytes,
                description: "a range".to_owned(),
            },
            "snapshot, byte 51: unexpected decoding error: a range",
        ),
        (
            &ReadError::BufferAccountingDefect { offset_bytes },
            "snapshot, byte 51: the reader lost count of its buffer",
        ),
    ]);
}

#[test]
fn derived_a_file_of_zeros_is_told_in_words() {
    assert_texts(&[(
        &ReadError::TooManyEmptyGroups {
            offset_bytes: 51,
            coin_count: 126,
        },
        "snapshot, byte 51: more transactions without a coin than the 126 coins announced",
    )]);
}

#[test]
fn derived_a_coin_refused_says_which_and_why() {
    assert_texts(&[
        (
            &ContentError::CoinAboveBaseHeight {
                outpoint: COIN,
                height: 101,
                base_height: 100,
            },
            "coin COIN created at height 101, above the base height 100",
        ),
        (
            &ContentError::OutputIndexBeyondAnyTransaction { outpoint: COIN },
            "coin COIN has an output index no transaction can reach",
        ),
        (
            &ContentError::CoinOutOfDatabaseOrder {
                previous: COIN_BEFORE,
                current: COIN,
            },
            "coin COIN does not come after COIN_BEFORE in the order of a snapshot",
        ),
        (
            &ContentError::CoinOutOfDatabaseOrder {
                previous: COIN,
                current: COIN,
            },
            "coin COIN is there twice",
        ),
        (
            &SetHashError::CoinOutOfDatabaseOrder {
                previous: COIN,
                current: COIN,
            },
            "coin COIN is there twice",
        ),
        (
            &ContentError::TransactionScriptsAboveBlockSize { txid: COIN.txid },
            "outputs of transaction TXID exceed a block's base size",
        ),
        (
            &SetHashError::CoinOutOfDatabaseOrder {
                previous: COIN_BEFORE,
                current: COIN,
            },
            "coin COIN does not come after COIN_BEFORE in the order of a snapshot",
        ),
        (
            &SetHashError::HeightAboveLimit {
                outpoint: COIN,
                height: HEIGHT,
            },
            "coin COIN is at height 2147483648, which does not fit in 31 bits",
        ),
        (
            &SetHashError::StagedOffsetsInconsistent,
            "the hasher's staged offsets are inconsistent",
        ),
    ]);
}

#[test]
fn derived_a_snapshot_that_is_not_the_one_of_the_anchor_says_how() {
    let other_block = format!(
        "snapshot based on block {}, the anchor pins block {}",
        "22".repeat(32),
        "11".repeat(32)
    );
    let block = |byte| BlockHash::from_hash(Hash256::from_bytes([byte; 32]));
    assert_texts(&[
        (
            &VerifyError::Read(ReadError::TrailingBytes { offset_bytes: 51 }),
            "snapshot, byte 51: bytes after the last coin",
        ),
        (
            &VerifyError::Content(ContentError::UnspendableCoin { outpoint: COIN }),
            "coin COIN can never be spent: its script starts with OP_RETURN, 0x6a or `j`, or is longer than 10000 bytes",
        ),
        (
            &VerifyError::Content(ContentError::ScriptTooLong {
                outpoint: COIN,
                script_bytes: 20_000,
            }),
            "coin COIN has a script of 20000 bytes, above the 10000 that a snapshot holds",
        ),
        (
            &VerifyError::from(SetHashError::StagedOffsetsInconsistent),
            "the hasher's staged offsets are inconsistent",
        ),
        (
            &VerifyError::NetworkMismatch {
                expected: Network::Mainnet,
                found: Network::Regtest,
            },
            "snapshot written on Regtest, the anchor is on Mainnet",
        ),
        (
            &VerifyError::BaseBlockMismatch {
                expected: block(0x11),
                found: block(0x22),
            },
            &other_block,
        ),
    ]);
}

#[test]
fn derived_a_snapshot_not_written_says_why() {
    assert_texts(&[
        (
            &ExportError::UnknownNetwork {
                network: Network::Regtest,
            },
            "no snapshot can name the network Regtest",
        ),
        (
            &ExportError::OutputFailed {
                kind: std::io::ErrorKind::StorageFull,
                description: "the disk is full".to_owned(),
            },
            "snapshot output: the disk is full",
        ),
        (
            &ExportError::HeightAboveLimit {
                outpoint: COIN,
                height: HEIGHT,
            },
            "coin COIN is at height 2147483648, which does not fit in 31 bits",
        ),
        (
            &ExportError::CoinCountMismatch {
                announced: 3,
                written: 2,
            },
            "2 coins written, 3 announced",
        ),
    ]);
}

#[test]
fn derived_a_store_or_a_file_that_fails_says_why() {
    let store_failure = || EngineError::WalkStopped {
        reason: "the disk is gone".to_owned(),
    };
    let store_text = store_failure().to_string();
    assert_texts(&[
        (&SnapshotFileError::from(store_failure()), &store_text),
        (
            &SnapshotFileError::from(ReadError::TrailingBytes { offset_bytes: 51 }),
            "snapshot, byte 51: bytes after the last coin",
        ),
        (
            &StoredSetError::from(SetHashError::StagedOffsetsInconsistent),
            "the hasher's staged offsets are inconsistent",
        ),
        (
            &HashHexError::WrongLength { length: 63 },
            "a hash is 64 hexadecimal digits, not 63",
        ),
    ]);
}

/// A hash in a message of a failed test is the one that nodes show.
#[test]
fn derived_the_hash_of_a_set_prints_as_nodes_show_it() {
    let shown = format!("{}01", "00".repeat(31));
    let hash = UtxoSetHash::from_display_hex(&shown).unwrap();
    assert_eq!(hash.to_string(), shown);
    assert_eq!(format!("{hash:?}"), shown);
}
