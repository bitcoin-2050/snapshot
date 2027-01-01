# bitcoin2050-snapshot

[![tests](https://github.com/bitcoin-2050/snapshot/actions/workflows/tests.yml/badge.svg?branch=main)](https://github.com/bitcoin-2050/snapshot/actions/workflows/tests.yml) [![crates.io](https://img.shields.io/crates/v/bitcoin2050-snapshot)](https://crates.io/crates/bitcoin2050-snapshot) [![docs.rs](https://img.shields.io/docsrs/bitcoin2050-snapshot)](https://docs.rs/bitcoin2050-snapshot) [![license](https://img.shields.io/badge/license-AGPL--3.0--or--later-blue)](https://github.com/bitcoin-2050/snapshot/blob/main/LICENSE)

![bitcoin2050-snapshot reads the file where a Bitcoin node wrote all its unspent coins, 164 million at block 935,000, and checks that it is true.](https://bitcoin2050.org/pictures/snapshot/cover.svg)

A Bitcoin node can write all the coins that nobody has spent yet into one file: a snapshot. With it you know the state of the whole network at one block, without reading every block since 2009. This crate reads these files, checks that they are true, and writes them.

```sh
cargo add bitcoin2050-snapshot bitcoin2050-primitives
```

Its license is the GNU AGPL, version 3 or later: when others get a program built with this crate, or use it over a network, you offer them its whole source under the same license ([License](#license)).

You need a C compiler, for the curve of Bitcoin's keys, and a snapshot named `utxo.dat`: `dumptxoutset utxo.dat latest` [asks your node for one](#ask-your-node-for-a-snapshot). Put it in the folder of a new project, paste this in `src/main.rs`, then `cargo run --release`:

```rust,no_run
use std::fs::File;

use bitcoin2050_snapshot::{ReadProgress, SnapshotCoin, SnapshotReader};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut reader = SnapshotReader::open(File::open("utxo.dat")?)?;
    println!("{} coins", reader.metadata().coin_count);

    let mut total_sats = 0_u128; // a false file can say more than a u64 holds
    let mut entry = SnapshotCoin::empty();
    while reader.read_coin(&mut entry)? == ReadProgress::CoinRead {
        total_sats += u128::from(entry.coin.amount_sats);
    }
    println!("{total_sats} satoshis exist");
    Ok(())
}
```

```text
164241311 coins
1998414803206779 satoshis exist
```

Those are the coins of the main network at block 935,000. The memory used does not grow with the file. This reads the file, and believes it: anyone can write one, so [check it](#check-a-snapshot-before-you-trust-it) before you trust it.

| You want to | Look at |
| --- | --- |
| get a snapshot from your node | [one command](#ask-your-node-for-a-snapshot) |
| know that a file is true | [check it](#check-a-snapshot-before-you-trust-it) |
| list the coins and who has them | [with their addresses](#list-the-coins-with-their-addresses) |
| know what some addresses hold | [find their coins](#find-the-coins-of-your-addresses) |
| write a snapshot, for a test for example | [write one](#write-a-snapshot) |
| start a program of yours from the coins of a block | [put them in a store](#put-the-coins-in-a-store) |
| know that two people hold the same table, coins or not | [seal it](#a-table-of-your-own) |

**Want a whole program?** The [cookbook](https://bitcoin2050.org/cookbook/snapshot/) has whole programs made with this crate, to run as they are and to take in your project: [recipes](#recipes).

| | **This crate** | `txoutset` | |
| --- | ---: | ---: | ---: |
| Read 1,000,000 coins | **18.1 ms** | 33.6 ms | 1.9× faster |
| Read them and compute their hash | **55.4 ms** | not offered | |

One thread of a 64-bit ARM processor, `txoutset` 0.4.0. Measure it again: `cargo run --release --manifest-path comparison/Cargo.toml`. Built with `lto = "fat"` and `codegen-units = 1`: put both in the `[profile.release]` of your program to get these times.

<!-- x86-64 -->
The same on an x86-64 processor:

| | **This crate** | `txoutset` | |
| --- | ---: | ---: | ---: |
| Read 1,000,000 coins | **41.4 ms** | 44.8 ms | 1.08× faster |
| Read them and compute their hash | **316 ms** | not offered | |

<!-- end of x86-64 -->

## Ask your node for a snapshot

`dumptxoutset utxo.dat latest` writes the file, and answers:

```json
{
  "coins_written": 164241311,
  "base_hash": "0000000000000000000147034958af1652b2b91bba607beacc5e72a56f0fb5ee",
  "base_height": 935000,
  "path": "/home/me/.bitcoin/utxo.dat",
  "txoutset_hash": "e4b90ef9eae834f56c4b64d2d50143cee10ad87994c614d7d04125e2a6025050",
  "nchaintx": 1305397408
}
```

Those are the numbers of the main network at block 935,000: 164 million coins, in a file of 9.4 GB. Keep the answer: its two hashes are what the file is checked against.

## Check a snapshot before you trust it

![The hash of the coins of a file is compared with the one of a node that you trust.](https://bitcoin2050.org/pictures/snapshot/check.svg)

Anyone can write a file. A snapshot is true when the hash of its coins is the one that a node you trust gives for its block. For the file you just made, take the height and both hashes from the answer above, and never from the file: it says of which block it is, and the hash of the coins does not cover that:

```rust,no_run
use std::fs::File;

use bitcoin2050_snapshot::{Network, SnapshotAnchor, verify_snapshot};

fn check(
    path: &str,
    base_height: u32,
    base_hash: &str,
    txoutset_hash: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let anchor = SnapshotAnchor::from_trusted_values(
        Network::Mainnet, // yours: a file of another network, or of another block, is refused
        base_height,
        base_hash.parse()?,
        txoutset_hash.parse()?,
    );
    let verified = verify_snapshot(File::open(path)?, &anchor)?;
    println!("{} coins, all true", verified.metadata().coin_count);
    Ok(())
}
```

For a file that somebody gave you, `pinned_anchor` knows the five snapshots of the main network that nodes accept, and those of the test networks. It gives nothing for another block, so nothing for a file that you made with `latest`:

```rust
use bitcoin2050_snapshot::{Network, pinned_anchor};

fn main() {
    let block_hash = "0000000000000000000147034958af1652b2b91bba607beacc5e72a56f0fb5ee";
    let anchor = pinned_anchor(Network::Mainnet, &block_hash.parse().unwrap()).unwrap();
    assert_eq!(anchor.base_height(), 935_000);
}
```

`verify_snapshot` reads the whole file, and speaks of the bytes that it read. Open the file again to read the coins, in a folder where nobody else writes: somebody could change it in between.

## List the coins, with their addresses

This writes a line for each coin of 10 bitcoins or more: the transaction, the output, the amount, the address.

```rust,no_run
use std::fs::File;

use bitcoin2050_primitives::address::{AddressPrefixes, Destination, encode_destination};
use bitcoin2050_primitives::{Hash256, Txid};
use bitcoin2050_snapshot::{ReadProgress, SnapshotCoin, SnapshotReader};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut reader = SnapshotReader::open(File::open("utxo.dat")?)?;
    let mut entry = SnapshotCoin::empty();
    while reader.read_coin(&mut entry)? == ReadProgress::CoinRead {
        if entry.coin.amount_sats < 1_000_000_000 {
            continue;
        }
        // The file holds the bytes of the transaction identifier in the other order than explorers show.
        let txid = Txid::from_hash(Hash256::from_bytes(entry.outpoint.txid));
        let address = Destination::of_script(&entry.coin.script_pubkey)
            .map(|destination| encode_destination(&destination, &AddressPrefixes::MAINNET));
        println!(
            "{txid},{},{},{}",
            entry.outpoint.output_index,
            entry.coin.amount_sats,
            address.unwrap_or_else(|| "none".to_owned())
        );
    }
    Ok(())
}
```

Some coins have no address: those of the first years pay a public key, the rewards of 50 bitcoins among them. A file of testnet3, testnet4 or signet wants `AddressPrefixes::TEST_CHAINS` here and below, and one of regtest `AddressPrefixes::REGTEST`: the coins are the same bytes on every network, and nothing tells that an address is written for another one.

## Find the coins of your addresses

![Your addresses become scripts once, and are looked for among all the coins.](https://bitcoin2050.org/pictures/snapshot/addresses.svg)

An address is a script in short form. Turn yours into scripts once, then look for them:

```rust,no_run
use std::collections::HashMap;
use std::error::Error;
use std::fs::File;

use bitcoin2050_primitives::address::{AddressPrefixes, decode_destination};
use bitcoin2050_snapshot::{ReadProgress, SnapshotCoin, SnapshotReader};

/// How many satoshis each address holds.
fn balances(path: &str, addresses: &[&str]) -> Result<HashMap<String, u128>, Box<dyn Error>> {
    let mut address_of_script = HashMap::new();
    for address in addresses {
        let script = decode_destination(address, &AddressPrefixes::MAINNET)?.script_pubkey();
        address_of_script.insert(script, (*address).to_owned());
    }

    let mut balances = HashMap::new();
    let mut reader = SnapshotReader::open(File::open(path)?)?;
    let mut entry = SnapshotCoin::empty();
    while reader.read_coin(&mut entry)? == ReadProgress::CoinRead {
        if let Some(address) = address_of_script.get(&entry.coin.script_pubkey[..]) {
            *balances.entry(address.clone()).or_insert(0) += u128::from(entry.coin.amount_sats);
        }
    }
    Ok(balances)
}
```

## Write a snapshot

This writes a file in the form that nodes read, for a test or for a program of yours. A node reads it, and loads it only when it knows the hash of its coins beforehand. The coins can be in any order:

```rust
use bitcoin2050_primitives::BlockHash;
use bitcoin2050_snapshot::{
    Coin, ExportError, Network, OutPoint, SnapshotCoin, SnapshotMetadata, write_sorted_snapshot,
};

fn main() -> Result<(), ExportError> {
    let mut coins = vec![SnapshotCoin {
        outpoint: OutPoint { txid: [7; 32], output_index: 0 },
        coin: Coin {
            height: 1,
            is_coinbase: true,
            amount_sats: 5_000_000_000,
            script_pubkey: vec![0x51].into(),
        },
    }];
    let metadata = SnapshotMetadata {
        network: Network::Regtest,
        base_block_hash: BlockHash::default(),
        coin_count: 1,
    };
    let file = write_sorted_snapshot(Vec::new(), &metadata, &mut coins)?;
    assert!(file.starts_with(b"utxo"));
    Ok(())
}
```

In place of the `Vec`, give it a `File`: it writes by large pieces. For more coins than your memory holds, give them one by one to `SnapshotWriter`.

## A table of your own

![Two people whose rows are the same, in any order, find the same 32 bytes.](https://bitcoin2050.org/pictures/snapshot/seal.svg)

The hash that seals a snapshot seals any table: two people who hold the same rows find the same 32 bytes, whatever the order, and one changed character gives others. A row goes in the script of a coin, and what names it, in the 32 bytes of the transaction:

```sh
cargo add bitcoin2050-snapshot bitcoin2050-primitives
```

```rust
use bitcoin2050_primitives::Sha256;
use bitcoin2050_snapshot::{
    Coin, OutPoint, SetHashError, SetHasher, SnapshotCoin, UtxoSetHash, compare_in_database_order,
};

/// In front of each text, so that it may start with any letter in a file too.
const MARK: &[u8] = &[0];

/// Each row has a name of its own, and what goes with it.
fn seal(rows: &[(&str, &str)]) -> Result<UtxoSetHash, SetHashError> {
    let mut entries = Vec::new();
    for (name, content) in rows {
        entries.push(SnapshotCoin {
            outpoint: OutPoint { txid: Sha256::digest(name.as_bytes()), output_index: 0 },
            coin: Coin {
                height: 1,
                is_coinbase: false,
                amount_sats: 0,
                script_pubkey: [MARK, content.as_bytes()].concat().into(),
            },
        });
    }
    // In one order, whatever the one of the table. A name that comes twice is refused.
    entries.sort_by(|one, other| compare_in_database_order(&one.outpoint, &other.outpoint));
    let mut hasher = SetHasher::new();
    for entry in &entries {
        hasher.add(entry)?;
    }
    hasher.finish()
}

fn main() {
    let ours = seal(&[("ann", "Paris"), ("bob", "Lyon")]).unwrap();
    let theirs = seal(&[("bob", "Lyon"), ("ann", "Paris")]).unwrap();
    assert_eq!(ours, theirs);
    assert_ne!(ours, seal(&[("ann", "Paris"), ("bob", "Nice")]).unwrap());
}
```

To keep the table in a file too, with `write_sorted_snapshot`, follow what the file takes: 10,000 bytes in a script, and none that starts with the letter `j`, which can never be spent in Bitcoin. That is why a byte stands in front here. Cut a longer text in several coins, with another `output_index` for each, 0, 1, 2 and so on: those of one row hold a million bytes together at most. The recipe [sealed-table](https://bitcoin2050.org/cookbook/snapshot/sealed-table/) does it, and refuses a file where a byte has changed.

`Coin` has fields that a table does not need: `height: 1`, `is_coinbase: false` and `amount_sats: 0` do for every row. The seal covers the rows and nothing else: not the network, nor the block, nor the day. If the day counts, put it in a row, or sign the seal with it.

## Put the coins in a store

`examples/load_snapshot.rs` checks a snapshot, puts its coins in a [`bitcoin2050-utxo-store`](https://github.com/bitcoin-2050/utxo-store) on your disk, and checks the store too. From there you can follow the chain, block after block. It takes the five snapshots of the main network that nodes accept, and refuses one made with `latest`:

```sh
git clone https://github.com/bitcoin-2050/snapshot && cd snapshot
cargo run --release --example load_snapshot -- utxo.dat coins/
```

That program uses one thread. In your own, with `SnapshotFile`, several threads read each a part of the file, and `anchor` is the one that you trust:

```sh
cargo add bitcoin2050-utxo-store
```

```rust,no_run
use std::path::Path;
use std::thread;

use bitcoin2050_snapshot::{SnapshotAnchor, SnapshotCoin, SnapshotFile, check_store};
use bitcoin2050_utxo_store::{BlockTag, BulkLoad, PageStore, PageStoreOptions, SharedCensus};

fn load(
    snapshot: &Path,
    anchor: &SnapshotAnchor,
    directory: &Path,
) -> Result<PageStore, Box<dyn std::error::Error>> {
    let threads = thread::available_parallelism()?;

    // Check the file, and count the scripts that many coins share on the way.
    let census = SharedCensus::spilling_into(Path::new("scripts-counted"), 1 << 20);
    let count_scripts = || {
        let mut counted = census.borrow();
        move |coin: &SnapshotCoin| counted.add(&coin.coin.script_pubkey)
    };
    let file = SnapshotFile::verify(snapshot, anchor, threads, &count_scripts)?;
    let mut ranking = census.into_ranking(threads)?;
    ranking.offer_in_parts(&file, threads)?;

    let base = BlockTag {
        height: anchor.base_height(),
        block_hash: *anchor.base_block_hash().as_hash().as_bytes(),
    };
    let options = PageStoreOptions::default();
    let parts = file.in_parts_of(options.segment_target_bytes);
    let mut load = BulkLoad::create(directory, ranking.into_table()?, base, options)?;
    load.push_in_parts(&parts, threads)?;
    let (store, _) = load.finish()?;
    // The file may have changed since its check: the coins are read back from the store.
    check_store(&store, anchor, threads)?;
    Ok(store)
}
```

Once loaded, open the folder with `PageStore::open`: `load` refuses one that holds a store. Killed on the way, it starts again.

## When the file is wrong

You get the place in the file, and the reason:

```rust
use bitcoin2050_snapshot::SnapshotReader;

fn main() {
    let error = SnapshotReader::open(&b"this is not a snapshot, but it is long enough to be one"[..])
        .err()
        .unwrap();
    println!("{error}");
}
```

It prints:

```text
not a UTXO snapshot: starts with [74, 68, 69, 73, 20]
```

It refuses what nodes refuse, and two things more: an amount above 21 million coins, however it is written, and an endless line of transactions without a coin, which nodes go past one by one. No node writes either.

## Recipes

Whole programs made with this crate, to run as they are and to take in your project: `cookbook play balances` shows the first one at work, once you have [the command](https://bitcoin2050.org/cookbook/#play-one).

| You want to | Take |
| --- | --- |
| find what addresses own | [balances](https://bitcoin2050.org/cookbook/snapshot/balances/) |
| check a snapshot before you trust it | [check-snapshot](https://bitcoin2050.org/cookbook/snapshot/check-snapshot/) |
| know what has not moved for years | [coins-by-age](https://bitcoin2050.org/cookbook/snapshot/coins-by-age/) |
| open the coins in a spreadsheet | [coins-to-csv](https://bitcoin2050.org/cookbook/snapshot/coins-to-csv/) |
| start from a snapshot, and not from the first block | [load-snapshot](https://bitcoin2050.org/cookbook/snapshot/load-snapshot/) |
| take a snapshot from anybody | [receive-snapshot](https://bitcoin2050.org/cookbook/snapshot/receive-snapshot/) |
| see who owns the most | [richest-scripts](https://bitcoin2050.org/cookbook/snapshot/richest-scripts/) |
| seal a table of your own | [sealed-table](https://bitcoin2050.org/cookbook/snapshot/sealed-table/) |
| see what moved between two days | [what-moved](https://bitcoin2050.org/cookbook/snapshot/what-moved/) |

It is also in [sealed-readings](https://bitcoin2050.org/cookbook/trades/sealed-readings/). [Every recipe](https://bitcoin2050.org/cookbook/all/), by trade or by a word.

## Check it yourself

`cargo test` takes a minute. The next line compares this crate with another reader. The last one looks for bytes that break it, until you stop it: it needs the nightly compiler and `cargo-fuzz`.

```sh
git clone https://github.com/bitcoin-2050/snapshot && cd snapshot
cargo test
cargo test --manifest-path comparison/Cargo.toml
(cd fuzz && cargo +nightly fuzz run --fuzz-dir . read_snapshot)
```

- Two snapshots written by a node: same coins, same hash, and written back to the same bytes.
- `txoutset`, which has no code nor author in common with this crate, finds the same coins.
- A byte changed, a file cut short, anywhere: refused, by several threads as by one, with the same error. Transactions without a coin, which nodes go past, are gone past too: they change nothing in the set.

To read the code, start with `src/reader.rs`: everything a file says goes through it.

## Limits

It does not ask a node for the file, and does not know the blocks: a snapshot says which coins exist, not how they came to exist.

Rust 1.89 or later, on Linux, macOS and Windows.

## License

Copyright 2026 Mounir R'Quiba. GNU Affero General Public License, version 3 or later. If you give others a program built with this code, or let them use it over a network, you owe them its source under the same license.

To report a bug or send a change, read [CONTRIBUTING.md](CONTRIBUTING.md) first. Part of [Bitcoin 2050](https://bitcoin2050.org).
