# Verification of #176

The T-A-WORK walk now carries the value mark of a capped column through the
computing opcodes, checks the arguments of `AggStep` for it, and ties the
`Function`/`PureFunc` and `Variable` arms of `step` to `OVER_P3`/`OVER_P2`
(#179) (`doc/requirements/issue-176-requirements.md`,
`doc/design/issue-176-design.md`). Only the test module of
`crates/rrx/src/state/runtime/cockpit.rs` changes. A step not run is reported
as **not run**, never as passed.

- `step` carries a value mark from P1 or P2 to P3 for the opcodes of
  `COMPUTES_P3`, and from P1 to P2 for those of `COMPUTES_P2`. It carries no
  length, size, NULL or cap mark. The walk test checks that each of these
  opcodes overwrites the register it carries into (`OVER_P3`, `OVER_P2`).
- `program_violations` reports `passes the value of {cap} to an aggregate at
  {at}` for an `AggStep` that receives a value mark in `P2 .. P2 + P5`, and,
  for every probe at every address, `cannot count the arguments of an
  aggregate at {at}` for an `AggStep` with a negative `P5`.
- The bytecode test checks with the bundled SQLite that `Concat` computes P3
  from the registers of its operands, and that `AggStep` takes `P5`
  arguments from `P2` on, for zero, one and two arguments.

## Limits

- A comparison result (`ZeroOrNull` and the like) carries no value mark.
- A value stored in a sorter and read back (`SorterData`, `Column` on a
  sorter) carries no value mark.

## Host checks

**Not run yet.**

## Mutations

**Not run yet.**

## scripts/local-ci.sh

**Not run yet.**
