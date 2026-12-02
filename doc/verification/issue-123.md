# Issue 123 verification

Real-machine acceptance of the local development cockpit (§18.3, §18.4 of
`doc/design/issue-117-cockpit-design.md`). A condition not run is reported as
**not proven**, never as passed.

## tmux qualification at the integration commit

The proven-version entry needs records taken with the limits digest of the
build that carries it (B4). #120 and #122 added constants to the digest, so the
earlier #118 and #120 runs no longer count and both tmux entries were run again
at `195b2e99eeab739e69a11eee79e443bebd0bf342`.

Common fields: macOS `Darwin 27.2.0`, `tmux 3.8`, tmux binary SHA-256
`dfbb8c547d6df2aafdf3d106bff3480b7e9a751753f9e77da0257897c629998b`.

### `scripts/test-outside.sh cockpit-tmux-qualify`

UTC 2026-12-02T02:56:48Z, harness SHA-256
`2596a422ba163110540eb054a77523717c678db966e175270988da39b364eae8`.

| Condition | Result |
| --- | --- |
| B1 | Valid run: all 205 positive controls wrote their markers; product-argv marker counts recorded (aliases fire, the accepted Q7 residual) |
| P-T1 | pass |
| P-T5 (7 cohorts × 10,000 deliveries) | pass in every cohort; `wrong_proofs` 0 and `invalid_bytes` 0 everywhere |
| B2-view | pass |
| P-T6 (10,000 panes created and killed) | pass |
| P-T13 (template, pane and client loss, 1,000 runs each) | pass; the handed-then-lost revocation part needs the product path (#123 §18.4) |
| P-T2 | **not proven**: tmux 3.8 cannot produce the effective-only state `0:1`; the window, pane, both and `pane_synchronized` configurations are refused and the sync-off control reaches only the target. The owner accepted this residual on 2026-11-29 |
| B2 | fail only because it includes P-T2 |

### `scripts/test-outside.sh cockpit-tmux-adapter`

UTC 2026-12-02T03:37:26Z, harness SHA-256
`3b24e311e0488047471fd464e7d1a869690e211ff2f74abf7e979d8b3d5c8b55`.

| Condition | Result |
| --- | --- |
| P-T4 | pass |
| P-T7 (bytes 0x00–0xFF) | pass, 256 of 256 bytes; P-T7 restricted set pass |
| P-T9 | pass |
| P-T14 | pass (decimal value that advances) |
| P-T8 adapter part | pass |
| P-T8 Ghostty visual comparison | **not run**: needs the operator's Ghostty session (sent to the operator with the B3 run) |

### Not yet proven for the proven-version entries

- P-T8 Ghostty comparison and B3, P-G1–P-G7: the operator run at
  `195b2e99` (procedure in `doc/verification/issue-118.md` and
  `doc/verification/issue-120.md`).
- The product-path acceptance (§18.4 steps 1–14, P-T10–P-T12, P-C1–P-C2):
  after the entries exist.

`TMUX_PROVEN_VERSIONS` and `GHOSTTY_PROVEN_VERSIONS` stay empty until those
records exist.
