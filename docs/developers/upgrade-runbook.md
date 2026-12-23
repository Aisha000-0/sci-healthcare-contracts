---
title: Upgrade and migration runbook
nav_order: 21
---

# Upgrade and migration runbook

How to replace the code of a live `registry`, `voucher` or `receipt` contract
without losing what it stores. Follow the steps in order. Each one ends with a
check, and a failed check means stop. [Contract upgrades](../UPGRADES.md) is the
reference for the functions used here.

The examples upgrade the voucher contract, because it holds money. The other two
work the same way.

## Before you start

**Can this deployment be upgraded at all?** A contract can only be upgraded if
the code it runs *today* has an `upgrade` function:

```bash
stellar contract info interface --network "$NETWORK" --id "$VOUCHER" | grep 'fn upgrade'
```

If that prints nothing, stop: the contract has to be redeployed instead. That is
the case for everything deployed from `v0.1.0` or `v0.2.0`. `sponsor` and
`faucet` have no `upgrade` function in any version.

You need:

- the Stellar CLI (27 or newer), the Rust toolchain in `rust-toolchain.toml`,
  and `wasm-opt` from binaryen 133
- the admin key, or enough signers if the admin is a
  [multisig account](multisig-admin.md)
- the release tag you are upgrading to, checked out with no local changes

Set these once. Every command below uses them:

```bash
export NETWORK=testnet                  # or mainnet
export ADMIN=sci-admin                  # a stellar CLI identity
export ADMIN_ADDR=$(stellar keys address "$ADMIN")
source "deployments/$NETWORK.env"
export VOUCHER=$VOUCHER_CONTRACT_ID
```

## 1. Decide whether stored data changes

Three version numbers are involved, and they mean different things:

| Number | Read it with | Changes when |
| --- | --- | --- |
| Crate version | `version()` | every release |
| Wasm hash | `stellar contract info hash` | any code change |
| Storage version | `get_storage_version()` | the admin calls `migrate` |

Compare the stored types of the running release with the new one:

```bash
git diff <running-tag> <new-tag> -- contracts/voucher/src/types.rs contracts/voucher/src/storage.rs
```

| What changed | Safe? | What the new code must do |
| --- | --- | --- |
| No stored type | Yes | nothing |
| New `DataKey` variant, added at the end | Yes | read it with a default when it is missing |
| Field added to a tuple struct (`StoredVoucher`) | Only with a decoder | keep the old layout and choose by length |
| Field added to a named struct (`Config`, `Provider`) | **No** | keep the old struct and rewrite the entry in `migrate` |
| Field or enum variant reordered, renamed or retyped | **No** | do not do it; add a new one |

`cargo test --workspace stored_type_fixtures` fails if a stored value from the
last release no longer decodes. Do not refresh the fixtures to make it pass.

**What `migrate` does today.** It only adds one to the storage version. It does
not change any other data, and calling it twice adds two. If the table says an
entry must be rewritten, that code has to be in the release you are installing.

**Check:** you can name every stored type that changed, and point at the code
that reads its old form.

## 2. Build the new wasm

```bash
git checkout <new-tag>
./scripts/build-wasm.sh dist
cat dist/SHA256SUMS
export NEW_HASH=$(grep sci_voucher.wasm dist/SHA256SUMS | cut -d' ' -f1)
```

**Check:** the hash matches the one in the GitHub release, and a second person
gets the same hash from their own checkout.

## 3. Save the version you can go back to

```bash
export OLD_HASH=$(stellar contract info hash --network "$NETWORK" --id "$VOUCHER")
stellar contract fetch --network "$NETWORK" --id "$VOUCHER" --out-file voucher-old.wasm
shasum -a 256 voucher-old.wasm
```

**Check:** the sum equals `$OLD_HASH`. Keep the file and write the hash down.

## 4. Rehearse on a fork

A fork is a copy of the live ledger entries on your machine. The rehearsal
upgrades the copy and compares the settings, every voucher and the escrow
balance before and after. It signs and sends nothing.

Take the snapshot. Include the settlement token so balances are copied too. This
downloads from a history archive, so allow well over ten minutes:

```bash
stellar snapshot create --network "$NETWORK" \
  --address "$VOUCHER" --address "$USDC_CONTRACT_ID" --out fork.json
```

Run the upgrade against it:

```bash
SCI_SNAPSHOT=$PWD/fork.json SCI_WASM=$PWD/dist/sci_voucher.wasm SCI_VOUCHER_ID=$VOUCHER \
  cargo test -p sci-voucher --test upgrade_rehearsal upgrade_rehearsal -- --ignored --nocapture
```

**Check:** the test passes; no voucher is reported as missing from the snapshot;
the amount held by open vouchers equals the recorded escrow, or differs only by
the bonds of open disputes; and there is no `WARNING` line.

For the registry and receipt contracts there is no automated rehearsal. Deploy
the old wasm to testnet, create a few records, and carry out steps 5 to 7 there.

## 5. Announce it and close open disputes

Tell integrators the date, the new hash and any changed function. Then resolve
every open dispute, or wait for it to end. The [worked example](#worked-example-adding-the-dispute-time-to-a-voucher)
shows why this matters.

There is no pause switch, so vouchers keep moving during the upgrade. That is
safe: each transaction runs entirely on the old code or entirely on the new.

**Check:** `statuses` shows no voucher as `Disputed`. It takes up to 50 ids:

```bash
stellar contract invoke --network "$NETWORK" --source-account "$ADMIN" --id "$VOUCHER" \
  -- statuses --ids '[1,2,3]'
```

## 6. Upgrade

Record the values to compare afterwards:

```bash
call() { stellar contract invoke --network "$NETWORK" --source-account "$ADMIN" --id "$VOUCHER" -- "$@"; }
snap() { for f in get_config next_voucher_id escrow_summary get_storage_version version; do echo "$f $(call $f)"; done; }
snap > before.txt; cat before.txt
```

Upload the code. This does not change the contract yet:

```bash
stellar contract upload --network "$NETWORK" --source-account "$ADMIN" --wasm dist/sci_voucher.wasm
```

**Check:** the printed hash equals `$NEW_HASH`. If not, stop.

Switch the contract to it, then migrate. Call `migrate` **once**, and only if
the stored data changed:

```bash
call upgrade --admin "$ADMIN_ADDR" --new_wasm_hash "$NEW_HASH"
call migrate --admin "$ADMIN_ADDR"
```

If `migrate` fails, do not repeat it without looking. Read
`get_storage_version` first: if it went up, the call worked.

## 7. Verify

```bash
stellar contract info hash --network "$NETWORK" --id "$VOUCHER"   # equals $NEW_HASH
snap > after.txt; diff before.txt after.txt
```

**Check:**

- `get_storage_version` is one higher, if you ran `migrate`.
- `version` is the new release.
- `get_config` and `next_voucher_id` are unchanged. A higher id is fine if
  somebody funded a voucher in between.
- The first number of `escrow_summary` is not above the second.
- `call get_voucher --voucher_id <id>` works for the oldest voucher, the newest
  one, and one in each status.
- On testnet, one new voucher goes from funding to settlement.
- The indexer shows an `upgraded` event with the new hash.

Then update `deployments/`, run `./scripts/verify-deployments.sh "$NETWORK"`, and
announce that it is done.

## 8. If something is wrong

Going back is another upgrade, to the old hash:

```bash
call upgrade --admin "$ADMIN_ADDR" --new_wasm_hash "$OLD_HASH"
```

If the network says the old code does not exist, upload `voucher-old.wasm`
again first.

**This is only safe if the old code can read what the new code has written.**
Code does not know layouts newer than itself. If the stored layout changed, every
voucher touched since the upgrade is unreadable to the old code, and its money is
stuck until you go forward again. In that case fix the problem in a new release
and upgrade to it. Decide which applies before step 6, not after.

The storage version does not go back down. Follow the
[incident response runbook](incident-response.md) if funds may be affected.

## Worked example: adding the dispute time to a voucher

This change is in the repository. A voucher used to be stored as 13 values. Five
were added at the end: `disputed_at`, when the dispute was raised;
`response_code`, the clinic's answer to it; `outcome_code`, what the attester
recorded; and `co_funder` with `co_funder_share`, for a second funder.

**Reading the old form.** `StoredVoucher` in `contracts/voucher/src/storage.rs`
is stored as a plain list, so the code can tell the layouts apart by length:

| Length | Type | Missing values read as |
| --- | --- | --- |
| 12 | `StoredVoucherV1` | `updated_ledger` = 0, and as for 13 |
| 13 | `StoredVoucherV2` | `disputed_at` = 0, and as for 14 |
| 14 | `StoredVoucherV3` | `response_code` = 0, and as for 15 |
| 15 | `StoredVoucherV4` | `outcome_code` = 0, and as for 16 |
| 16 | `StoredVoucherV5` | `co_funder` = none, `co_funder_share` = 0 |
| 18 | `StoredVoucher` | none missing |

**Moving the data.** Nothing is rewritten at upgrade time. Each voucher is saved
in the new form the next time something happens to it. Rewriting them all in
`migrate` would not fit in one transaction once there are many, so `migrate` only
records that the layout changed.

**The trap.** A default has to be safe as well as readable. An unresolved dispute
can be refunded 30 days after `disputed_at`. For an old voucher that reads as 0,
which is 1970, so a voucher that is `Disputed` during the upgrade can be refunded
by anyone **at once**, before the admin has decided. Nothing crashes and no test
of the layout fails. That is why step 5 closes open disputes first and why the
rehearsal prints a `WARNING`.

**Going back.** After the upgrade, any voucher that changes is stored as 18
values, which the old code cannot read. So this change can only go forward.

### Try it yourself

No network or keys are needed. The first command writes a small ledger that holds
two vouchers in the 13-value form. The second is the rehearsal from step 4:

```bash
./scripts/build-wasm.sh dist
export SCI_SNAPSHOT=$PWD/practice.json SCI_WASM=$PWD/dist/sci_voucher.wasm
export SCI_VOUCHER_ID=CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABSC4

cargo test -p sci-voucher --test upgrade_rehearsal write_practice_snapshot -- --ignored --nocapture
cargo test -p sci-voucher --test upgrade_rehearsal upgrade_rehearsal -- --ignored --nocapture
```

The last lines should be:

```text
2 vouchers read, 0 not in the snapshot; open vouchers hold 300000000, escrow records 300000000
test upgrade_rehearsal ... ok
```

### The same change to a named struct

`Config` gained `max_amount` in the same period, and that one is **not** safe. A
named struct only decodes if its fields match exactly, so the new code cannot
read an old `Config`, and every call fails, including `upgrade`. The contract
would be stuck for good. Because no release with an `upgrade` function has ever
stored the old `Config`, no live contract can hit this. The next such change must
read the old struct as a fallback, or put the new setting under its own key as
`DisputeBondBps` does.
