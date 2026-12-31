# Changelog

Versions follow [semantic versioning](https://semver.org).

## 1.0.0

First version. Reads, checks and writes a snapshot: the file of every unspent coin of Bitcoin after a block, that a node makes with `dumptxoutset`.

### Read

- Read a snapshot coin by coin, from any source of bytes: `SnapshotReader`, `ReadProgress`, `SnapshotCoin`.
- Read the network, the block and the number of coins that a file announces: `SnapshotReader::metadata`, `SnapshotMetadata`.
- Know how many bytes of the file are read so far: `SnapshotReader::position_bytes`.

### Check

- Check a whole snapshot, its network, its block, each coin and the hash of them all: `verify_snapshot`, `VerifiedSnapshot`.
- Check a file on several threads, with a function of yours called on every coin: `SnapshotFile::verify`.
- Give the parts of a checked file to several threads, in the size you want: `SnapshotFile::in_parts_of`, `SetInParts`.
- Find the snapshots that nodes accept, for mainnet, testnet3, testnet4, signet and regtest: `pinned_anchors`, `pinned_anchor`.
- Name a snapshot by the values that your own node gives: `SnapshotAnchor::from_trusted_values`, `SnapshotAnchor::with_chain_transaction_count`.
- Judge coins one by one, their height, amount, output index, script and order: `ContentChecker`, `MAX_OUTPUTS_PER_TRANSACTION`.

### Write

- Write a snapshot in the form that nodes read, coin by coin: `SnapshotWriter`.
- Write a snapshot from a list of coins in any order: `write_sorted_snapshot`.
- Sort coins in the order of a snapshot: `compare_in_database_order`.

### Hash

- Compute the hash of a set of coins, the one that nodes call `hash_serialized_3`: `SetHasher`, `UtxoSetHash`.
- Prepare parts of a set on several threads, and hash them in order: `SetPart`, `SetHasher::add_part`.
- Read and show a hash as nodes show it: `UtxoSetHash::from_display_hex`, `UtxoSetHash::to_display_hex`.
- Read a hash written in hexadecimal in a constant, for an anchor of your own: `parse_display_hex`.

### Stores

- Check that the coins put in a store of `bitcoin2050-utxo-store` are those of the snapshot: `check_store`.
- Hash and count the coins of a store, or of a walk through them that you may stop: `hash_of_store`, `hash_of_walk`, `StoredSet`.
- Put one of the snapshots of mainnet that nodes accept in a store on your disk, with one command: the example `load_snapshot`.

### Errors and limits

- Know why a file or a coin is refused, and where in the file when it cannot be decoded: `ReadError`, `VerifyError`, `ContentError`.
- A snapshot of a chain of your own is neither read nor written: `MetadataError::UnknownNetwork`, `ExportError::UnknownNetwork`.
- A snapshot that is only read is not checked: call `verify_snapshot` before you trust a file.
- Rust 1.89 or later, on Linux, macOS and Windows. No `unsafe` code in this crate; the curve is a C library, so a C compiler has to be there.
