// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! A snapshot is data from outside. Every refusal is the exact error, at the exact offset; every
//! file that nodes read is read to the same coins, but for amounts no node writes.

#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::panic,
    reason = "test helpers: a failing unwrap, index or panic is the test failure, with its location"
)]

mod support;

use std::io::Read;

use bitcoin2050_primitives::{BlockHash, Hash256};
use bitcoin2050_snapshot::{
    ContentError, MetadataError, Network, OutPoint, ReadError, SnapshotAnchor, SnapshotReader,
    UtxoSetHash, VerifyError, pinned_anchor, pinned_anchors, verify_snapshot,
    write_sorted_snapshot,
};
use support::second_reader::{read_as_nodes_do, wrapped_amount};
use support::{CRAFTED_BASE_HEIGHT, FIRST, SnapshotBytes, crafted_anchor, plain_coin, read_all};

/// `OP_TRUE`: the smallest spendable script.
const OP_TRUE: u8 = 0x51;
/// Offset of the first group, right after the metadata.
const FIRST_GROUP_OFFSET: u64 = 51;
const TXID_SIZE_BYTES: u64 = 32;
/// Offset of the amount of the first coin, after the count, the output index and a height code of
/// two bytes.
const FIRST_AMOUNT_OFFSET: u64 = FIRST_GROUP_OFFSET + TXID_SIZE_BYTES + 1 + 1 + 2;

/// The variable-length integer of the files of nodes, written again here so that the tests do not
/// trust the crate's.
fn var_int(value: u64) -> Vec<u8> {
    let mut groups = vec![u8::try_from(value & 0x7f).unwrap()];
    let mut remaining = value;
    while remaining > 0x7f {
        remaining = (remaining >> 7) - 1;
        groups.push(u8::try_from(remaining & 0x7f).unwrap() | 0x80);
    }
    groups.reverse();
    groups
}

/// A coin's stored form with the given height code and compressed amount, and the
/// script `OP_TRUE` stored as is.
fn coin_with(height_code: u64, compressed_amount: u64) -> Vec<u8> {
    let mut stored = var_int(height_code);
    stored.extend(var_int(compressed_amount));
    stored.extend([7, OP_TRUE]);
    stored
}

fn any_anchor() -> SnapshotAnchor {
    crafted_anchor(UtxoSetHash::from_hash(Hash256::ZERO))
}

fn content_error_of(bytes: &[u8]) -> ContentError {
    match verify_snapshot(bytes, &any_anchor()) {
        Err(VerifyError::Content(content_error)) => content_error,
        other => panic!("expected a content error, got {other:?}"),
    }
}

fn outpoint(txid_byte: u8, output_index: u32) -> OutPoint {
    OutPoint {
        txid: [txid_byte; 32],
        output_index,
    }
}

#[test]
fn breaking_metadata_is_refused_as_nodes_refuse_it() {
    let valid = SnapshotBytes::with_coin_count(0).bytes;
    let mut bad_magic = valid.clone();
    bad_magic[0] = b'v';
    let expected_magic = MetadataError::BadMagic {
        found: *b"vtxo\xff",
    };
    assert_eq!(
        read_all(bad_magic.as_slice()),
        Err(ReadError::Metadata(expected_magic))
    );
    let mut bad_version = valid.clone();
    bad_version[5] = 3;
    let expected_version = MetadataError::UnsupportedVersion { found: 3 };
    assert_eq!(
        read_all(bad_version.as_slice()),
        Err(ReadError::Metadata(expected_version))
    );
    let mut other_network = valid.clone();
    other_network[7..11].copy_from_slice(&[1, 2, 3, 4]);
    let expected_network = MetadataError::UnknownNetwork {
        message_start: [1, 2, 3, 4],
    };
    assert_eq!(
        read_all(other_network.as_slice()),
        Err(ReadError::Metadata(expected_network))
    );
    assert_eq!(
        read_all(&valid[..20]),
        Err(ReadError::UnexpectedEnd { offset_bytes: 0 })
    );
}

#[test]
fn breaking_malformed_numbers_are_refused_at_their_offset() {
    let non_canonical_count = SnapshotBytes::with_coin_count(1)
        .raw(&[0xaa; 32])
        .raw(&[0xfd, 0x01, 0x00])
        .bytes;
    let expected_count = ReadError::NonCanonicalCompactSize {
        offset_bytes: FIRST_GROUP_OFFSET + TXID_SIZE_BYTES,
        value: 1,
    };
    assert_eq!(
        read_all(non_canonical_count.as_slice()),
        Err(expected_count)
    );
    // Output index 2^25 + 1: above the largest any list may have.
    let oversized_index = SnapshotBytes::with_coin_count(1)
        .group(0xaa, 1)
        .raw(&[0xfe, 0x01, 0x00, 0x00, 0x02])
        .raw(&coin_with(200, 9))
        .bytes;
    let expected_index = ReadError::CompactSizeAboveLimit {
        offset_bytes: FIRST_GROUP_OFFSET + TXID_SIZE_BYTES + 1,
        value: 0x0200_0001,
    };
    assert_eq!(read_all(oversized_index.as_slice()), Err(expected_index));
    let wide_height = SnapshotBytes::with_coin_count(1)
        .group(0xaa, 1)
        .coin(0, &coin_with(1 << 32, 9))
        .bytes;
    let expected_width = ReadError::VarIntAboveWidth {
        offset_bytes: FIRST_GROUP_OFFSET + TXID_SIZE_BYTES + 2,
        max_value: u64::from(u32::MAX),
    };
    assert_eq!(read_all(wide_height.as_slice()), Err(expected_width));
}

#[test]
fn breaking_counts_and_ends_that_disagree_with_the_metadata_are_refused() {
    let too_many = SnapshotBytes::with_coin_count(1)
        .group(0xaa, 2)
        .coin(0, &plain_coin(&[OP_TRUE]))
        .coin(1, &plain_coin(&[OP_TRUE]))
        .bytes;
    let expected_group = ReadError::GroupLargerThanRemaining {
        offset_bytes: FIRST_GROUP_OFFSET,
        announced: 2,
        remaining: 1,
    };
    assert_eq!(read_all(too_many.as_slice()), Err(expected_group));
    let one_coin = SnapshotBytes::with_coin_count(1)
        .group(0xaa, 1)
        .coin(0, &plain_coin(&[OP_TRUE]));
    let one_coin_size = u64::try_from(one_coin.bytes.len()).unwrap();
    let trailing = one_coin.raw(&[0x00]).bytes;
    let expected_trailing = ReadError::TrailingBytes {
        offset_bytes: one_coin_size,
    };
    assert_eq!(read_all(trailing.as_slice()), Err(expected_trailing));
    let truncated = &trailing[..trailing.len() - 3];
    let coin_offset = FIRST_GROUP_OFFSET + TXID_SIZE_BYTES + 1;
    let expected_end = ReadError::UnexpectedEnd {
        offset_bytes: coin_offset + 1 + 3,
    };
    assert_eq!(read_all(truncated), Err(expected_end));
}

/// Zeros without an end, a disk that reads as empty or a friend who has nothing else to send: each 33 of them are a
/// transaction without a coin.
#[test]
fn breaking_zeros_without_an_end_are_refused_at_once() {
    let coin_count = 3;
    let header = SnapshotBytes::with_coin_count(coin_count).bytes;
    let refusal = ReadError::TooManyEmptyGroups {
        offset_bytes: FIRST_GROUP_OFFSET + coin_count * (TXID_SIZE_BYTES + 1),
        coin_count,
    };
    let endless = || header.as_slice().chain(std::io::repeat(0));
    assert_eq!(read_all(endless()), Err(refusal.clone()));
    let checked = verify_snapshot(endless(), &any_anchor());
    assert_eq!(checked, Err(VerifyError::Read(refusal)));
}

/// Nodes go past them, so this reader does: as many as there are coins.
#[test]
fn neutral_as_many_transactions_without_a_coin_as_coins_change_nothing() {
    let with_empty_groups = SnapshotBytes::with_coin_count(1)
        .group(0x99, 0)
        .group(0xaa, 1)
        .coin(0, &plain_coin(&[OP_TRUE]))
        .bytes;
    let coins = read_all(with_empty_groups.as_slice()).unwrap();
    assert_eq!(coins.len(), 1);
    assert_eq!(read_as_nodes_do(&with_empty_groups), Some(coins));
}

#[test]
fn breaking_coins_every_node_refuses_are_refused_with_the_reason() {
    let base_code = u64::from(CRAFTED_BASE_HEIGHT) << 1;
    let above_base = SnapshotBytes::with_coin_count(1)
        .group(0xaa, 1)
        .coin(0, &coin_with(base_code + 2, 9))
        .bytes;
    let expected_height = ContentError::CoinAboveBaseHeight {
        outpoint: outpoint(0xaa, 0),
        height: CRAFTED_BASE_HEIGHT + 1,
        base_height: CRAFTED_BASE_HEIGHT,
    };
    assert_eq!(content_error_of(&above_base), expected_height);
    // 22 million bitcoins: 2,200,000 followed by nine zeros, compressed to 22,000,000. Refused
    // where it is read, before the content checks.
    let above_max_money = SnapshotBytes::with_coin_count(1)
        .group(0xaa, 1)
        .coin(0, &coin_with(200, 22_000_000))
        .bytes;
    let expected_amount = ReadError::AmountOutOfRange {
        offset_bytes: FIRST_AMOUNT_OFFSET,
        compressed: 22_000_000,
    };
    assert_eq!(read_all(above_max_money.as_slice()), Err(expected_amount));
}

/// 18,446,744,074 times 10^9 passes 2^64 by 290,448,384: a reader whose arithmetic wraps, as that
/// of nodes does, takes the coin for one of about three bitcoins. No node writes such a number,
/// and this reader refuses it: it is stricter than nodes here, on purpose.
#[test]
fn breaking_an_amount_that_would_wrap_to_a_valid_one_is_refused() {
    let compressed = 184_467_440_740;
    assert_eq!(wrapped_amount(compressed), 290_448_384);
    let bytes = SnapshotBytes::with_coin_count(1)
        .group(0xaa, 1)
        .coin(0, &coin_with(200, compressed))
        .bytes;
    let read_by_nodes = read_as_nodes_do(&bytes).unwrap();
    assert_eq!(read_by_nodes[0].coin.amount_sats, 290_448_384);
    let expected = ReadError::AmountOutOfRange {
        offset_bytes: FIRST_AMOUNT_OFFSET,
        compressed,
    };
    assert_eq!(read_all(bytes.as_slice()), Err(expected.clone()));
    assert_eq!(
        verify_snapshot(bytes.as_slice(), &any_anchor()),
        Err(VerifyError::Read(expected))
    );
}

/// 21 million bitcoins, the largest amount, is written 21,000,000; ten bitcoins more, 21,000,010.
#[test]
fn inverse_the_largest_amount_reads_back_and_ten_bitcoins_more_are_refused() {
    let file_with = |compressed: u64| {
        SnapshotBytes::with_coin_count(1)
            .group(0xaa, 1)
            .coin(0, &coin_with(200, compressed))
            .bytes
    };
    let largest = read_all(file_with(21_000_000).as_slice()).unwrap();
    assert_eq!(largest[0].coin.amount_sats, 2_100_000_000_000_000);
    let expected = ReadError::AmountOutOfRange {
        offset_bytes: FIRST_AMOUNT_OFFSET,
        compressed: 21_000_010,
    };
    assert_eq!(read_all(file_with(21_000_010).as_slice()), Err(expected));
}

#[test]
fn breaking_coins_no_set_can_hold_are_refused() {
    // Output index 111 111 = 0x1b207, one past the last index a transaction can reach.
    let unreachable_index = SnapshotBytes::with_coin_count(1)
        .group(0xaa, 1)
        .raw(&[0xfe, 0x07, 0xb2, 0x01, 0x00])
        .raw(&plain_coin(&[OP_TRUE]))
        .bytes;
    let expected_index = ContentError::OutputIndexBeyondAnyTransaction {
        outpoint: outpoint(0xaa, 111_111),
    };
    assert_eq!(content_error_of(&unreachable_index), expected_index);
    let op_return = SnapshotBytes::with_coin_count(1)
        .group(0xaa, 1)
        .coin(0, &plain_coin(&[0x6a]))
        .bytes;
    let expected_unspendable = ContentError::UnspendableCoin {
        outpoint: outpoint(0xaa, 0),
    };
    assert_eq!(content_error_of(&op_return), expected_unspendable);
}

#[test]
fn breaking_duplicates_and_reordered_coins_are_refused() {
    let reversed = SnapshotBytes::with_coin_count(2)
        .group(0xaa, 2)
        .coin(1, &plain_coin(&[OP_TRUE]))
        .coin(0, &plain_coin(&[OP_TRUE]))
        .bytes;
    let expected_reversed = ContentError::CoinOutOfDatabaseOrder {
        previous: outpoint(0xaa, 1),
        current: outpoint(0xaa, 0),
    };
    assert_eq!(content_error_of(&reversed), expected_reversed);
    let duplicate = SnapshotBytes::with_coin_count(2)
        .group(0xaa, 1)
        .coin(0, &plain_coin(&[OP_TRUE]))
        .group(0xaa, 1)
        .coin(0, &plain_coin(&[OP_TRUE]))
        .bytes;
    let expected_duplicate = ContentError::CoinOutOfDatabaseOrder {
        previous: outpoint(0xaa, 0),
        current: outpoint(0xaa, 0),
    };
    assert_eq!(content_error_of(&duplicate), expected_duplicate);
}

/// 101 scripts of 10,000 bytes in one transaction: more than a block's base size.
#[test]
fn breaking_one_transactions_scripts_above_a_blocks_size_are_refused() {
    let largest_script = vec![OP_TRUE; 10_000];
    let mut stored = vec![0x80, 0x48, 0x09];
    stored.extend(var_int(10_006));
    stored.extend(&largest_script);
    let mut bytes = SnapshotBytes::with_coin_count(101).group(0xaa, 101);
    for output_index in 0..101 {
        bytes = bytes.coin(output_index, &stored);
    }
    let expected = ContentError::TransactionScriptsAboveBlockSize { txid: [0xaa; 32] };
    assert_eq!(content_error_of(&bytes.bytes), expected);
}

#[test]
fn breaking_snapshot_of_another_network_or_block_is_refused() {
    let snapshot = FIRST.bytes();
    let mainnet_anchor = pinned_anchors(Network::Mainnet)[3];
    let expected_network = VerifyError::NetworkMismatch {
        expected: Network::Mainnet,
        found: Network::Regtest,
    };
    assert_eq!(
        verify_snapshot(snapshot.as_slice(), &mainnet_anchor),
        Err(expected_network)
    );
    let regtest = FIRST.anchor();
    let other_block = SnapshotAnchor::from_trusted_values(
        Network::Regtest,
        regtest.base_height(),
        BlockHash::from_hash(Hash256::from_bytes([9; 32])),
        regtest.hash_serialized(),
    );
    let expected_block = VerifyError::BaseBlockMismatch {
        expected: other_block.base_block_hash(),
        found: regtest.base_block_hash(),
    };
    assert_eq!(
        verify_snapshot(snapshot.as_slice(), &other_block),
        Err(expected_block)
    );
}

/// Nodes read a script longer than 10,000 bytes as a single `OP_RETURN` and skip its bytes: this
/// reader does the same, and the content check then refuses the coin, which no set holds.
#[test]
fn neutral_overlong_script_is_read_as_nodes_read_it() {
    let mut stored = vec![0x80, 0x48, 0x09];
    stored.extend(var_int(10_001 + 6));
    stored.extend(vec![OP_TRUE; 10_001]);
    let bytes = SnapshotBytes::with_coin_count(1)
        .group(0xaa, 1)
        .coin(0, &stored)
        .bytes;
    let coins = read_all(bytes.as_slice()).unwrap();
    assert_eq!(coins[0].coin.script_pubkey, vec![0x6a]);
    assert_eq!(read_as_nodes_do(&bytes), Some(coins));
    let expected = ContentError::UnspendableCoin {
        outpoint: outpoint(0xaa, 0),
    };
    assert_eq!(content_error_of(&bytes), expected);
}

/// Files no node writes, but that nodes read to the same set: a key-hash script stored as is
/// instead of in its short form, an empty group, one transaction split in two groups, and an
/// empty script stored as a key whose x coordinate is on no point of the curve. Each gives the
/// same coins and the same hash as the canonical file, and writing the coins back gives the
/// canonical file.
#[test]
fn neutral_non_canonical_files_hold_the_same_set_and_export_canonically() {
    let mut key_hash_script = vec![0x76, 0xa9, 20];
    key_hash_script.extend([0x33; 20]);
    key_hash_script.extend([0x88, 0xac]);
    let mut key_hash_form = vec![0x80, 0x48, 0x09, 0x00];
    key_hash_form.extend([0x33; 20]);
    let mut off_curve_form = vec![0x80, 0x48, 0x09, 0x04];
    off_curve_form.extend([0; 31]);
    off_curve_form.push(5);
    let canonical = SnapshotBytes::with_coin_count(3)
        .group(0xaa, 2)
        .coin(0, &key_hash_form)
        .coin(1, &plain_coin(&[]))
        .group(0xbb, 1)
        .coin(0, &plain_coin(&[OP_TRUE]))
        .bytes;
    let non_canonical = SnapshotBytes::with_coin_count(3)
        .group(0x99, 0)
        .group(0xaa, 1)
        .coin(0, &plain_coin(&key_hash_script))
        .group(0xaa, 1)
        .coin(1, &off_curve_form)
        .group(0xbb, 1)
        .coin(0, &plain_coin(&[OP_TRUE]))
        .bytes;
    let canonical_coins = read_all(canonical.as_slice()).unwrap();
    let mut non_canonical_coins = read_all(non_canonical.as_slice()).unwrap();
    assert_eq!(non_canonical_coins, canonical_coins);
    assert_eq!(read_as_nodes_do(&non_canonical), Some(canonical_coins));
    let canonical_hash = match verify_snapshot(canonical.as_slice(), &any_anchor()) {
        Err(VerifyError::HashMismatch { computed, .. }) => computed,
        other => panic!("expected the hash, got {other:?}"),
    };
    let anchor = crafted_anchor(canonical_hash);
    assert!(verify_snapshot(non_canonical.as_slice(), &anchor).is_ok());
    let metadata = *SnapshotReader::open(non_canonical.as_slice())
        .unwrap()
        .metadata();
    let written = write_sorted_snapshot(Vec::new(), &metadata, &mut non_canonical_coins).unwrap();
    assert_eq!(written, canonical);
}

/// Each pinned anchor of mainnet, shown as nodes show it.
#[test]
fn derived_pinned_mainnet_anchors_are_shown_as_nodes_show_them() {
    let expected = [
        (
            840_000,
            "a2a5521b1b5ab65f67818e5e8eccabb7171a517f9e2382208f77687310768f96",
            "0000000000000000000320283a032748cef8227873ff4872689bf23f1cda83a5",
        ),
        (
            880_000,
            "dbd190983eaf433ef7c15f78a278ae42c00ef52e0fd2a54953782175fbadcea9",
            "000000000000000000010b17283c3c400507969a9c2afd1dcf2082ec5cca2880",
        ),
        (
            910_000,
            "4daf8a17b4902498c5787966a2b51c613acdab5df5db73f196fa59a4da2f1568",
            "0000000000000000000108970acb9522ffd516eae17acddcb1bd16469194a821",
        ),
        (
            935_000,
            "e4b90ef9eae834f56c4b64d2d50143cee10ad87994c614d7d04125e2a6025050",
            "0000000000000000000147034958af1652b2b91bba607beacc5e72a56f0fb5ee",
        ),
        (
            965_000,
            "4a8d794337118c0c615b574f817c7306c687584a537184b8d233df42bf477ec2",
            "00000000000000000001595977e6000ce56129f5c9b4073e31ccc30b90b97da9",
        ),
    ];
    let anchors = pinned_anchors(Network::Mainnet);
    assert_eq!(anchors.len(), expected.len());
    for (anchor, (height, hash_serialized, block_hash)) in anchors.iter().zip(expected) {
        assert_eq!(anchor.base_height(), height);
        assert_eq!(anchor.hash_serialized().to_display_hex(), hash_serialized);
        assert_eq!(anchor.base_block_hash().to_string(), block_hash);
        let found = pinned_anchor(Network::Mainnet, &anchor.base_block_hash());
        assert_eq!(found, Some(*anchor));
        let on_regtest = pinned_anchor(Network::Regtest, &anchor.base_block_hash());
        assert_eq!(on_regtest, None);
    }
}
