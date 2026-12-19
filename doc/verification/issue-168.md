# Issue #168 verification

The change adds two unit tests in `crates/rrx/src/cockpit/server/tests.rs`. The product code is unchanged.

## Light checks at fd2980e5 (macOS, M1 Max)

Run with `CARGO_INCREMENTAL=0`, `nice -n 10` and `-j 2`, with the four GitHub token variables removed.

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy --locked -p rrx --all-targets -j 2 -- -D warnings` | PASS, no warnings |
| `cargo test --locked -p rrx --lib -j 2 -- cockpit::server::tests::target_token_` | PASS, 2 passed, 0 failed, 1,858 filtered out |

## Mutations at fd2980e5

Each mutation was applied alone to `crates/rrx/src/cockpit/server/mod.rs`. The same `cargo test` command was then run, and the file was restored. Every run compiled and ran both tests. Both tests passed before the first mutation and after the last one. The restored file's SHA-256 matched the original (`21dbc98f…518647`).

The test cases run in this order: lengths (ascending), then single bytes (each position, each byte value in ascending order), then non-ASCII, then surrounding whitespace. The first failing case is the one named in the table.

| Mutation | `parse` test | `Deserialize` test | First failing case and reason |
| --- | --- | --- | --- |
| Remove the length check | FAILED | FAILED | `length 0` accepted (assertion) |
| Relax the length check to "non-empty and even" | FAILED | FAILED | `length 2` accepted (assertion) |
| Check only the first 63 bytes (`take(63)`) | FAILED | FAILED | `byte 0x00 at 63` panicked (subtract with overflow in decoding) |
| Allow `a`–`g` | FAILED | FAILED | `byte 0x67 at 0` accepted (assertion) |
| Allow any ASCII hex digit (`is_ascii_hexdigit`) | FAILED | FAILED | `byte 0x41 at 0` panicked (subtract with overflow) |
| Remove the character check | FAILED | FAILED | `byte 0x00 at 0` panicked (subtract with overflow) |
| Drop `+ 10` for `a`–`f` | FAILED | FAILED | reference value mismatch (assertion) |
| Reverse the decoded byte order | FAILED | FAILED | reference value mismatch (assertion) |
| `Deserialize` trims before parsing | ok | FAILED | `leading space` accepted (assertion) |
| `Deserialize` maps a parse failure to an all-zero token | ok | FAILED | `length 0` accepted (assertion) |
| `Deserialize` maps a non-string to 64 `0` digits | ok | FAILED | JSON `null` accepted (assertion) |
| `Deserialize` clears the top bit of the first byte | ok | FAILED | `byte 0x38 at 0` value differs from `parse` (assertion) |

## Full local CI

Not run yet. It will run with `scripts/local-ci.sh` on a clean HEAD that contains these tests. The run will be recorded here with its SHA and results.
