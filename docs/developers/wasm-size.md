---
title: Contract wasm size
nav_order: 22
---

# Contract wasm size

Uploading and calling a contract costs more the larger its wasm is. This page
records what splitting the shared crate saved, and how to keep shared code from
growing every contract again.

## What a shared crate costs

Unused **functions** cost nothing. The release profile builds with LTO, so a
helper a contract never calls is dropped.

Shared **events and types** are different. `#[contractevent]` and
`#[contracttype]` write an interface spec, doc comments included, into a custom
wasm section, and the linker keeps it for every contract that links the crate.
The sponsor desk carried the spec for `Upgraded` although it has no `upgrade`
function.

So shared code is split by who needs it:

| Where | Holds | Linked by |
| --- | --- | --- |
| `contracts/common/src/admin.rs` | two-step admin handover and its two events | registry, voucher, receipt, sponsor |
| `contracts/common/src/ttl.rs` | storage lifetimes | registry, voucher, receipt, sponsor |
| `contracts/common/src/paging.rs` | page bounds | whoever calls it |
| `contracts/common-upgrade` | the `Upgraded` event | registry, voucher, receipt |

`Upgraded` has its own crate rather than a cargo feature because the release
builds all contracts in one cargo run. Cargo then merges the features they ask
for, so a feature one contract turns on is turned on for all of them.

## Measured effect of the split

Bytes of the wasm that is deployed (after `wasm-opt -Oz`, binaryen 133),
measured on the same code immediately before and after the split:

| Contract | Before | After | Change |
| --- | --- | --- | --- |
| receipt | 36,810 | 36,470 | −340 (−0.9%) |
| registry | 57,020 | 56,676 | −344 (−0.6%) |
| sponsor | 50,224 | 49,740 | −484 (−1.0%) |
| voucher | 80,253 | 79,917 | −336 (−0.4%) |
| faucet | 17,983 | 17,983 | 0 (does not link the crate) |

The saving is real but small, because LTO had already removed the unused code.
Only interface spec was left to remove. Before `wasm-opt`, sponsor shrinks by
484 bytes and the other three grow by about 30.

## Keeping it small

- Put an event or type in `sci-common` only if every contract that links it
  publishes it. Otherwise give it its own crate.
- A `///` comment on an event or type ships in the wasm. Say what the caller
  needs there, and put notes for maintainers in a `//` comment.
- The `build-wasm` CI job prints every size under "Report contract sizes".
  Compare it with the last run on `main` when a change touches shared code.

To measure locally, run `./scripts/build-wasm.sh dist && ls -l dist`.
