// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! A second reader of the format, plain and slow, that shares no code with the crate: the tests and
//! the fuzzer compare the two. It takes the whole file in memory, and reads it as nodes do, their
//! arithmetic that wraps included.

#![allow(
    clippy::indexing_slicing,
    reason = "every index is inside a slice whose length was just checked"
)]

use bitcoin2050_snapshot::{Coin, OutPoint, SnapshotCoin};

const MAX_LIST_SIZE: u64 = 0x0200_0000;
const MAX_SCRIPT_SIZE: usize = 10_000;

/// Every coin of `file`; `None` when a node refuses it. What the coins hold is not judged.
pub(crate) fn read_as_nodes_do(file: &[u8]) -> Option<Vec<SnapshotCoin>> {
    let mut rest = file.strip_prefix(b"utxo\xff\x02\x00")?;
    let network = take(&mut rest, 4)?;
    let known_networks: [&[u8]; 5] = [
        &[0xf9, 0xbe, 0xb4, 0xd9],
        &[0x0b, 0x11, 0x09, 0x07],
        &[0x1c, 0x16, 0x3f, 0x28],
        &[0x0a, 0x03, 0xcf, 0x40],
        &[0xfa, 0xbf, 0xb5, 0xda],
    ];
    if !known_networks.contains(&network) {
        return None;
    }
    let _base_block = take(&mut rest, 32)?;
    let mut left = u64::from_le_bytes(take(&mut rest, 8)?.try_into().ok()?);
    let mut coins = Vec::new();
    while left > 0 {
        let txid: [u8; 32] = take(&mut rest, 32)?.try_into().ok()?;
        let count = compact_size(&mut rest)?;
        left = left.checked_sub(count)?;
        for _ in 0..count {
            coins.push(coin(&mut rest, txid)?);
        }
    }
    rest.is_empty().then_some(coins)
}

fn take<'file>(rest: &mut &'file [u8], size: usize) -> Option<&'file [u8]> {
    let (taken, after) = rest.split_at_checked(size)?;
    *rest = after;
    Some(taken)
}

fn compact_size(rest: &mut &[u8]) -> Option<u64> {
    let (width, smallest) = match take(rest, 1)?[0] {
        0xfd => (2, 0xfd),
        0xfe => (4, 0x1_0000),
        0xff => (8, 0x1_0000_0000),
        small => return Some(u64::from(small)),
    };
    let mut value = [0; 8];
    value[..width].copy_from_slice(take(rest, width)?);
    let value = u64::from_le_bytes(value);
    (smallest..=MAX_LIST_SIZE).contains(&value).then_some(value)
}

/// The variable-length integer of the files of nodes, in 128 bits to see any overflow.
fn var_int(rest: &mut &[u8], largest: u64) -> Option<u64> {
    let mut value: u128 = 0;
    loop {
        let byte = take(rest, 1)?[0];
        value = value * 128 + u128::from(byte % 128);
        if value > u128::from(largest) {
            return None;
        }
        if byte < 128 {
            return u64::try_from(value).ok();
        }
        value += 1;
    }
}

fn coin(rest: &mut &[u8], txid: [u8; 32]) -> Option<SnapshotCoin> {
    let output_index = u32::try_from(compact_size(rest)?).ok()?;
    let height_code = u32::try_from(var_int(rest, u64::from(u32::MAX))?).ok()?;
    let amount_sats = wrapped_amount(var_int(rest, u64::MAX)?);
    let script_pubkey = script(rest)?;
    Some(SnapshotCoin {
        outpoint: OutPoint { txid, output_index },
        coin: Coin {
            height: height_code / 2,
            is_coinbase: height_code % 2 == 1,
            amount_sats,
            script_pubkey: script_pubkey.into(),
        },
    })
}

/// The amount as nodes compute it: past 64 bits, what is left of it.
pub(crate) fn wrapped_amount(compressed: u64) -> u64 {
    if compressed == 0 {
        return 0;
    }
    let (digits, zeros) = ((compressed - 1) / 10, (compressed - 1) % 10);
    let mantissa = if zeros < 9 {
        (digits / 9).wrapping_mul(10).wrapping_add(digits % 9 + 1)
    } else {
        digits.wrapping_add(1)
    };
    (0..zeros).fold(mantissa, |amount, _| amount.wrapping_mul(10))
}

fn script(rest: &mut &[u8]) -> Option<Vec<u8>> {
    let size_code = var_int(rest, u64::from(u32::MAX))?;
    let script = match size_code {
        0 => [&[0x76, 0xa9, 20][..], take(rest, 20)?, &[0x88, 0xac]].concat(),
        1 => [&[0xa9, 20][..], take(rest, 20)?, &[0x87]].concat(),
        2 | 3 => {
            let prefix = u8::try_from(size_code).ok()?;
            [&[33, prefix][..], take(rest, 32)?, &[0xac]].concat()
        }
        4 | 5 => {
            let prefix = u8::try_from(size_code - 2).ok()?;
            uncompressed_key_script(prefix, take(rest, 32)?)
        }
        _ => {
            let size = usize::try_from(size_code - 6).ok()?;
            let stored = take(rest, size)?;
            if size > MAX_SCRIPT_SIZE {
                vec![0x6a]
            } else {
                stored.to_vec()
            }
        }
    };
    Some(script)
}

/// Empty when no point of the curve has this x coordinate.
fn uncompressed_key_script(prefix: u8, x_coordinate: &[u8]) -> Vec<u8> {
    let compressed_key = [&[prefix][..], x_coordinate].concat();
    match secp256k1::PublicKey::from_slice(&compressed_key) {
        Ok(key) => [&[65][..], &key.serialize_uncompressed(), &[0xac]].concat(),
        Err(_) => Vec::new(),
    }
}
