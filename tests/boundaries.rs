// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The two sides of every limit, reads cut anywhere, the order of the hash, and what the errors
//! say.

#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::panic,
    reason = "test helpers: a failing unwrap, index or panic is the test failure, with its location"
)]

mod support;

use std::io;

use bitcoin2050_compact_encoding::{compress_amount, encode_var_int};
use bitcoin2050_primitives::Hash256;
use bitcoin2050_snapshot::{
    ContentChecker, ContentError, ExportError, HashHexError, MetadataError, OutPoint, ReadError,
    ReadProgress, SetHashError, SetHasher, SnapshotCoin, SnapshotReader, UtxoSetHash, VerifyError,
    compare_in_database_order, parse_display_hex, verify_snapshot,
};
use support::{FIRST, SnapshotBytes, independent_hash, plain_coin, read_all, wrong_hash};

/// The largest amount of a coin, in satoshis.
const MAX_MONEY_SATS: u64 = 21_000_000 * 100_000_000;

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

/// A source that gives one to seven bytes per call, and `Interrupted` every fifth call.
struct ShortReads<'bytes> {
    bytes: &'bytes [u8],
    call_count: usize,
}

impl io::Read for ShortReads<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.call_count += 1;
        if self.call_count.is_multiple_of(5) {
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        let size = (self.call_count % 7 + 1)
            .min(buffer.len())
            .min(self.bytes.len());
        let (given, rest) = self.bytes.split_at(size);
        buffer[..size].copy_from_slice(given);
        self.bytes = rest;
        Ok(size)
    }
}

/// A source that gives one byte per call, then fails once, then ends.
struct OneByteThenFailure<'bytes> {
    bytes: &'bytes [u8],
    has_failed: bool,
}

impl io::Read for OneByteThenFailure<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let Some((first, rest)) = self.bytes.split_first() else {
            if self.has_failed {
                return Ok(0);
            }
            self.has_failed = true;
            return Err(io::Error::from(io::ErrorKind::TimedOut));
        };
        buffer[0] = *first;
        self.bytes = rest;
        Ok(1)
    }
}

/// The two sides of the largest amount.
#[test]
fn inverse_a_coin_of_exactly_max_money_is_accepted_and_one_satoshi_more_is_refused() {
    let mut checker = ContentChecker::new(1_000);
    assert_eq!(checker.check(&coin_at(0xaa, 0, MAX_MONEY_SATS, 1)), Ok(()));
    let above = coin_at(0xaa, 1, MAX_MONEY_SATS + 1, 1);
    let expected = ContentError::AmountAboveMaxMoney {
        outpoint: above.outpoint,
        amount_sats: MAX_MONEY_SATS + 1,
    };
    assert_eq!(checker.check(&above), Err(expected));
}

/// The scripts of one transaction: exactly a block's base size, then one byte
/// more.
#[test]
fn inverse_scripts_totalling_a_block_base_size_are_accepted_and_one_byte_more_is_refused() {
    let mut checker = ContentChecker::new(1_000);
    for output_index in 0..100 {
        assert_eq!(
            checker.check(&coin_at(0xaa, output_index, 1, 10_000)),
            Ok(()),
            "output {output_index}"
        );
    }
    let one_byte_more = coin_at(0xaa, 100, 1, 1);
    let expected = ContentError::TransactionScriptsAboveBlockSize { txid: [0xaa; 32] };
    assert_eq!(checker.check(&one_byte_more), Err(expected));
}

/// Transactions whose outputs are not in the same order in a snapshot and in the hash.
#[test]
fn derived_streamed_hash_equals_the_hash_of_the_numerically_sorted_set() {
    let cases: [&[u32]; 8] = [
        &[5, 16_600],
        &[200, 16_600],
        &[255, 16_512],
        &[127, 128],
        &[16_512, 100_000],
        &[256, 16_512],
        &[300, 16_600],
        &[16_511, 16_512],
    ];
    for indexes in cases {
        let mut coins: Vec<_> = indexes
            .iter()
            .map(|index| coin_at(0xaa, *index, 1, 1))
            .collect();
        coins.push(coin_at(0xbb, 0, 1, 1));
        coins.sort_by(|first, second| compare_in_database_order(&first.outpoint, &second.outpoint));
        let mut hasher = SetHasher::new();
        for coin in &coins {
            hasher.add(coin).unwrap();
        }
        assert_eq!(
            hasher.finish().unwrap(),
            independent_hash(&coins),
            "outputs {indexes:?}"
        );
    }
}

/// Out of order, the hasher refuses rather than hash wrongly.
#[test]
fn breaking_set_hasher_refuses_a_transaction_seen_twice() {
    let mut hasher = SetHasher::new();
    hasher.add(&coin_at(0xaa, 0, 1, 1)).unwrap();
    hasher.add(&coin_at(0xbb, 0, 1, 1)).unwrap();
    let seen_again = coin_at(0xaa, 1, 1, 1);
    let expected = SetHashError::CoinOutOfDatabaseOrder {
        previous: coin_at(0xbb, 0, 1, 1).outpoint,
        current: seen_again.outpoint,
    };
    assert_eq!(hasher.add(&seen_again), Err(expected));
}

/// Headers that straddle every refill of the buffer, and interruptions, change neither the coins
/// nor the hash.
#[test]
fn neutral_short_reads_and_interruptions_change_neither_the_coins_nor_the_hash() {
    let snapshot = FIRST.bytes();
    let anchor = FIRST.anchor();
    let short_reads = ShortReads {
        bytes: &snapshot,
        call_count: 0,
    };
    let through_short_reads = verify_snapshot(short_reads, &anchor).unwrap();
    let at_once = verify_snapshot(snapshot.as_slice(), &anchor).unwrap();
    assert_eq!(through_short_reads, at_once);
}

/// The longest coin headers a node writes (19 bytes: a five-byte output index, a five-byte height
/// code, an eight-byte amount, a one-byte script size) read through short reads give the coins
/// read at once. With an amount of ten bytes, the longest a number can take, both refuse it
/// alike.
#[test]
fn neutral_short_reads_split_the_longest_coin_headers_without_changing_them() {
    // The largest odd amount: 20,999,999.99999999 bitcoins.
    let longest_written_amount = encode_var_int(compress_amount(2_099_999_999_999_999).unwrap());
    assert_eq!(longest_written_amount.as_bytes().len(), 8);
    let ten_byte_amount = [0x80, 0xfe, 0xfe, 0xfe, 0xfe, 0xfe, 0xfe, 0xfe, 0xfe, 0x7f];
    let file_with = |amount: &[u8]| {
        let mut longest_header_coin = vec![0xfe, 0x70, 0x11, 0x01, 0x00];
        longest_header_coin.extend([0x8e, 0xfe, 0xfe, 0xfe, 0x7f]);
        longest_header_coin.extend(amount);
        longest_header_coin.extend([7, 0x51]);
        let mut file = SnapshotBytes::with_coin_count(40);
        for txid_byte in 0..40 {
            file = file.group(txid_byte, 1).raw(&longest_header_coin);
        }
        file.bytes
    };
    for amount in [longest_written_amount.as_bytes(), &ten_byte_amount] {
        let bytes = file_with(amount);
        let short_reads = ShortReads {
            bytes: &bytes,
            call_count: 0,
        };
        assert_eq!(read_all(short_reads), read_all(bytes.as_slice()));
    }
    let at_once = read_all(file_with(longest_written_amount.as_bytes()).as_slice()).unwrap();
    assert_eq!(at_once.len(), 40);
    assert_eq!(at_once[0].outpoint.output_index, 70_000);
    assert_eq!(at_once[0].coin.amount_sats, 2_099_999_999_999_999);
    let refused = read_all(file_with(&ten_byte_amount).as_slice());
    assert!(
        matches!(refused, Err(ReadError::AmountOutOfRange { .. })),
        "{refused:?}"
    );
}

/// A disk or a connection that fails between two coins: the first one is given, and the failure is
/// said where it happened, not taken for the end of the file. The first coin has the longest header a
/// node writes with the longest script, 20 bytes, and the source gives no byte after it.
#[test]
fn breaking_a_source_that_fails_after_a_coin_is_reported_after_that_coin() {
    let script = [0x51; 10_000];
    let mut longest_coin = vec![0xfe, 0x70, 0x11, 0x01, 0x00];
    longest_coin.extend([0x8e, 0xfe, 0xfe, 0xfe, 0x7f]);
    longest_coin.extend(encode_var_int(compress_amount(2_099_999_999_999_999).unwrap()).as_bytes());
    longest_coin.extend(encode_var_int(10_000 + 6).as_bytes());
    assert_eq!(longest_coin.len(), 20);
    longest_coin.extend(script);
    let file = SnapshotBytes::with_coin_count(2)
        .group(1, 1)
        .raw(&longest_coin);
    let source = OneByteThenFailure {
        bytes: &file.bytes,
        has_failed: false,
    };
    let mut reader = SnapshotReader::open(source).unwrap();
    let mut coin = SnapshotCoin::empty();

    assert_eq!(reader.read_coin(&mut coin), Ok(ReadProgress::CoinRead));
    assert_eq!(coin.outpoint.output_index, 70_000);
    assert_eq!(coin.coin.script_pubkey, script);
    assert_eq!(
        reader.read_coin(&mut coin),
        Err(ReadError::SourceFailed {
            offset_bytes: file.bytes.len() as u64,
            description: io::Error::from(io::ErrorKind::TimedOut).to_string(),
        })
    );
}

/// Inside a value, the place of the failure is that of the first byte not read.
#[test]
fn breaking_a_source_that_fails_inside_a_coin_says_after_which_byte() {
    let file = SnapshotBytes::with_coin_count(1)
        .group(1, 1)
        .coin(0, &plain_coin(&[0x51; 60]));
    let given_bytes = file.bytes.len() - 5;
    let source = OneByteThenFailure {
        bytes: &file.bytes[..given_bytes],
        has_failed: false,
    };

    assert_eq!(
        read_all(source),
        Err(ReadError::SourceFailed {
            offset_bytes: given_bytes as u64,
            description: io::Error::from(io::ErrorKind::TimedOut).to_string(),
        })
    );
}

#[test]
fn derived_metadata_refused_say_why() {
    let cases = [
        (
            MetadataError::Truncated {
                available_bytes: 50,
            },
            "snapshot metadata truncated: 50 of 51 bytes",
        ),
        (
            MetadataError::BadMagic {
                found: [1, 2, 3, 4, 0xff],
            },
            "not a UTXO snapshot: starts with [01, 02, 03, 04, ff]",
        ),
        (
            MetadataError::UnsupportedVersion { found: 1 },
            "snapshot format version 1 is not supported",
        ),
        (
            MetadataError::UnknownNetwork {
                message_start: [0, 0, 0, 1],
            },
            "snapshot written for an unknown network [00, 00, 00, 01]",
        ),
    ];
    for (error, expected_text) in cases {
        assert_eq!(error.to_string(), expected_text);
        assert_eq!(ReadError::Metadata(error).to_string(), expected_text);
    }
}

/// Each error message names what failed, where and why.
#[test]
fn derived_error_messages_name_what_where_and_why() {
    let outpoint = coin_at(0xab, 7, 1, 1).outpoint;
    let txid_text = "ab".repeat(32);
    let content = ContentError::AmountAboveMaxMoney {
        outpoint,
        amount_sats: 5,
    };
    assert_eq!(
        content.to_string(),
        format!("coin {txid_text}:7 holds 5 satoshis, above 21 million coins")
    );
    let hash = VerifyError::HashMismatch {
        expected: wrong_hash(),
        computed: UtxoSetHash::from_hash(Hash256::ZERO),
    };
    assert_eq!(
        hash.to_string(),
        format!(
            "snapshot content hash {}, the anchor pins {}",
            "00".repeat(32),
            "11".repeat(32)
        )
    );
    let order = SetHashError::CoinOutOfDatabaseOrder {
        previous: outpoint,
        current: outpoint,
    };
    assert!(order.to_string().contains(&format!("{txid_text}:7")));
    let export = ExportError::CoinRefused(ContentError::UnspendableCoin { outpoint });
    assert_eq!(
        export.to_string(),
        format!(
            "coin {txid_text}:7 can never be spent: its script starts with OP_RETURN, 0x6a or `j`, or is longer than 10000 bytes"
        )
    );
    assert_eq!(
        parse_display_hex("1"),
        Err(HashHexError::WrongLength { length: 1 })
    );
    let second_digit_upper_case = format!("0A{}", "0".repeat(62));
    assert_eq!(
        parse_display_hex(&second_digit_upper_case),
        Err(HashHexError::NotLowerCaseHexDigit { position: 1 })
    );
    let upper_case = HashHexError::NotLowerCaseHexDigit { position: 3 };
    assert_eq!(
        upper_case.to_string(),
        "character 3 of the hash is not a lower-case hexadecimal digit"
    );
    let amount = ReadError::AmountOutOfRange {
        offset_bytes: 9,
        compressed: 8,
    };
    assert_eq!(
        amount.to_string(),
        "snapshot, byte 9: amount above 21 million coins (compressed: 8)"
    );
}

/// As the other hashes: what a node answers is given to `parse`.
#[test]
fn inverse_the_hash_of_a_set_is_read_from_the_text_it_shows() {
    let text = "8745328347f9286e0ae0267cd38503a34115d2c325d5754bd111a6d3453a84ed";
    let hash: UtxoSetHash = text.parse().unwrap();
    assert_eq!(hash.to_string(), text);
    assert_eq!(UtxoSetHash::from_display_hex(text), Ok(hash));
    assert_eq!(
        "1".parse::<UtxoSetHash>(),
        Err(HashHexError::WrongLength { length: 1 })
    );
}
