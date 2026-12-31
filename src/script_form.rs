// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The script of a coin, from its size code: what nodes read, faults included.

use bitcoin2050_compact_encoding::{NODE_SCRIPT_FORM_COUNT, NodeScriptForm, append_node_script};
use bitcoin2050_primitives::constants::MAX_SCRIPT_SIZE_BYTES;

const OP_RETURN: u8 = 0x6a;

/// What a script's size code announces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StoredScript {
    /// A short form, its payload follows.
    Special(NodeScriptForm),
    /// A script stored as is, of this size.
    Plain {
        /// Size of the script, at most `MAX_SCRIPT_SIZE_BYTES`.
        size_bytes: usize,
    },
    /// A script too long to be ever spent: nodes skip its bytes, and read a single `OP_RETURN` in
    /// its place.
    Overlong {
        /// Bytes to skip.
        skipped_bytes: u64,
    },
}

/// Classifies a size code.
pub(crate) fn classify_size_code(size_code: u64) -> StoredScript {
    if let Some(form) = NodeScriptForm::from_size_code(size_code) {
        return StoredScript::Special(form);
    }
    // Every code from here on is at least `NODE_SCRIPT_FORM_COUNT`.
    let script_size_bytes = size_code.saturating_sub(NODE_SCRIPT_FORM_COUNT);
    match usize::try_from(script_size_bytes) {
        Ok(size_bytes) if size_bytes <= MAX_SCRIPT_SIZE_BYTES => StoredScript::Plain { size_bytes },
        _ => StoredScript::Overlong {
            skipped_bytes: script_size_bytes,
        },
    }
}

/// The script nodes read in place of an overlong one.
pub(crate) const SCRIPT_READ_FOR_AN_OVERLONG_ONE: [u8; 1] = [OP_RETURN];

/// The script of a short form, into `script`. An uncompressed key whose x coordinate is on no
/// point of the curve leaves it empty: so do nodes, which read on, and the hash of the set must
/// be theirs.
pub(crate) fn restore_script(form: NodeScriptForm, payload: &[u8], script: &mut Vec<u8>) {
    script.clear();
    let restored = append_node_script(form, payload, script);
    if restored.is_err() {
        script.clear();
    }
}

#[cfg(test)]
mod tests {
    use bitcoin2050_compact_encoding::NodeScriptForm;

    use super::{StoredScript, classify_size_code, restore_script};

    #[test]
    fn breaking_size_code_above_the_script_limit_reads_as_overlong() {
        let beyond_limit = 6 + 10_000 + 1;
        assert_eq!(
            classify_size_code(beyond_limit),
            StoredScript::Overlong {
                skipped_bytes: 10_001
            }
        );
        assert_eq!(
            classify_size_code(6 + 10_000),
            StoredScript::Plain { size_bytes: 10_000 }
        );
    }

    #[test]
    fn passing_size_codes_below_six_are_short_forms() {
        assert_eq!(
            classify_size_code(0),
            StoredScript::Special(NodeScriptForm::KeyHash)
        );
        assert_eq!(classify_size_code(6), StoredScript::Plain { size_bytes: 0 });
    }

    /// 5 is the x coordinate of no point: 5^3 + 7 is not a square.
    #[test]
    fn neutral_a_key_on_no_point_reads_as_an_empty_script() {
        let mut off_the_curve = [0; 32];
        off_the_curve[31] = 5;
        let mut script = vec![0xff];
        restore_script(
            NodeScriptForm::EvenUncompressedKey,
            &off_the_curve,
            &mut script,
        );
        assert_eq!(script, Vec::<u8>::new());
    }
}
