---
title: Economics
nav_order: 3
language: en
translations:
  fr: /fr/protocol/economics.html
  sw: /sw/protocol/economics.html
---

# Economics

## Funding overpayments

`create_voucher` accepts an amount from the listed service price up to **20% above it** (`MAX_OVERPAY_BPS = 2,000`). This allows small quote or rounding differences while preventing a mistyped amount from sending an arbitrarily large extra payment to the clinic. An amount exactly at the cap is accepted; one smallest token unit above it is rejected with `AmountAboveMaxPrice` (#44). The cap is calculated with checked integer arithmetic; an overflow returns `MathOverflow`.

For example, a service listed at 30,000,000 stroops can be funded for at most 36,000,000 stroops. If a funder does overpay within that limit, `reduce_amount` can still return the difference before the clinic claims the voucher.

## The fee

The protocol takes a fee in basis points on settlement only. The production configuration is **100 basis points — 1%**. The contract caps it at 1000 bps (10%) and this ceiling is enforced at initialisation, so a misconfigured deployment cannot charge more.

```
fee = amount * fee_bps / 10_000
net = amount - fee
```

All integer arithmetic. There are no floating point numbers anywhere in this protocol. Division truncates, and truncation always favours the clinic rather than the protocol.

### The attester share

Attesters do the work that makes the protocol trustworthy, so settlement pays them a configurable part of the fee. `attester_share_bps` is set once at initialisation alongside `fee_bps`, and the contract rejects any value above `fee_bps`: the share is carved out of the fee, never charged on top of it.

```
attester_share = amount * attester_share_bps / 10_000
fee_account    = fee - attester_share
```

The clinic's `net` does not change. The three payouts always sum to the voucher amount exactly:

```
net + attester_share + fee_account = amount
```

The production deployment sets `fee_bps = 100` and `attester_share_bps = 50`, so half the fee goes to the attester who confirmed delivery and half to the fee account. `attester_share_bps = 0` pays the fee account in full, exactly as the contract behaved before the attester share existed. A disputed claim that the admin resolves for the clinic without an attestation has no attester of record, so that settlement also pays the whole fee to the fee account.

### Worked numbers at 1%

| Voucher | Fee | Clinic receives |
| --- | --- | --- |
| $1.00 (malaria rapid test) | $0.01 | $0.99 |
| $3.00 (outpatient consult) | $0.03 | $2.97 |
| $5.00 (antenatal visit) | $0.05 | $4.95 |
| $25.00 (minor procedure) | $0.25 | $24.75 |

Before the attester share was introduced, a $3.00 voucher settled to exactly `29700000` stroops for the clinic and `300000` for the fee account. With the production split above, that `300000` fee becomes `150000` for the attester and `150000` for the fee account; the clinic still receives `29700000`.

### Settlement examples in stroops

What `quote` returns, and what a settlement pays, at the production fee of 100 bps. USDC on Stellar has 7 decimals, so 1 USDC is `10,000,000` stroops; the contract works in stroops throughout.

| Voucher | Amount (stroops) | Fee (stroops) | Clinic receives (stroops) |
| --- | --- | --- | --- |
| 1 USDC | 10,000,000 | 100,000 | 9,900,000 |
| 3 USDC | 30,000,000 | 300,000 | 29,700,000 |
| 10 USDC | 100,000,000 | 1,000,000 | 99,000,000 |
| 100 USDC | 1,000,000,000 | 10,000,000 | 990,000,000 |
| 1.2345678 USDC | 12,345,678 | 123,456 | 12,222,222 |
| 0.0000099 USDC | 99 | 0 | 99 |

The last two rows show the truncation: `12,345,678 × 100 / 10,000` is `123,456.78`, and the `.78` stays with the clinic; on a 99-stroop voucher the fee rounds down to nothing. A funder who pays more than the listed price is quoted on what they actually pay.

### Attester share at 50 bps

How the production fee splits at settlement: the clinic still receives `amount - fee`, the attester receives its share of the amount, and the fee account receives the rest. The attester share is part of the fee, not an extra deduction.

| Voucher | Amount (stroops) | Attester receives (stroops) | Fee account receives (stroops) |
| --- | --- | --- | --- |
| 1 USDC | 10,000,000 | 50,000 | 50,000 |
| 3 USDC | 30,000,000 | 150,000 | 150,000 |
| 10 USDC | 100,000,000 | 500,000 | 500,000 |
| 100 USDC | 1,000,000,000 | 5,000,000 | 5,000,000 |
| 1.2345678 USDC | 12,345,678 | 61,728 | 61,728 |
| 0.0000099 USDC | 99 | 0 | 0 |

The last row is the same truncation in miniature: a 99-stroop voucher has no fee to split, so neither the attester nor the fee account receives anything.

All three tables on this page are checked against the contract: `settlement_examples_table_matches_quote`, `worked_numbers_table_matches_quote` and `attester_share_table_matches_the_settlement_split` in `contracts/voucher/src/economics_test.rs` recompute every row and fail if a number here is wrong. To check one by hand on a deployment:

```bash
stellar contract invoke --id "$VOUCHER_CONTRACT_ID" --source-account sci-admin \
  --network testnet --send=no -- quote --amount 30000000
# ["300000","29700000"]
```

### What is not charged

- **Refunds are free.** An expired or successfully disputed voucher returns the full amount. No fee is taken on care that did not happen.
- **Reducing an overpayment is free.** `reduce_amount` returns the difference between what was escrowed and the clinic's listed price to the funder. No fee is taken on money that never became care.
- **Funding is free.** The fee is taken once, at settlement.
- **The attester share is part of the fee.** It comes out of the protocol fee, not out of the clinic's net, so configuring it never reduces what the clinic receives.
- **No spread.** The protocol does not convert currency and takes no exchange margin.

## The dispute bond

A dispute freezes a clinic's money for up to 30 days and costs the funder nothing, so a funder with no case can still make the clinic wait. The admin can require a small refundable bond to discourage that. **It is off by default.**

`set_dispute_bond_bps(admin, bps)` sets it in basis points of the voucher amount, up to 1,000 (10%). `dispute` then moves the bond from the funder into the contract next to the escrowed amount. How the dispute ends decides who gets it:

| Outcome | Funder gets back | Clinic receives |
| --- | --- | --- |
| Upheld: `resolve_dispute(.., true)` | all of it | nothing |
| Rejected: `resolve_dispute(.., false)` | nothing | all of it |
| Split: `resolve_split(.., to_provider)` | the rest | `bond * to_provider / amount`, rounded down |
| Not resolved in 30 days: `refund` | all of it | nothing |

On a 15 USDC voucher with a 5% bond, the funder posts 0.75 USDC. If the dispute is upheld they get 15.75 USDC back. If it is rejected the clinic receives 14.85 USDC for the care (after the 1% fee) plus the 0.75 USDC bond. If the admin awards the clinic a third, 0.25 USDC of the bond goes to the clinic and 0.50 USDC returns.

- **A forfeited bond goes to the clinic, never to the protocol.** The clinic is the one who waited, and the admin who decides the dispute must not earn anything by rejecting it. No fee is taken on a bond.
- **The bond is fixed when the dispute is raised.** Changing the setting later affects new disputes only.
- **The funder needs the bond in their wallet.** If they do not have it, `dispute` fails and the voucher is unchanged, so an app should show the bond before the funder signs.

## Network costs

Stellar transaction fees are paid in XLM and are a fraction of a cent. At the time of writing the base fee is 100 stroops — 0.00001 XLM — per operation.

This matters more than it sounds. A voucher's whole lifecycle is four transactions: create, claim, attest, settle. On a chain where a transaction costs $0.50, that is $2.00 of overhead on a $3.00 consultation, and the product does not exist. Here it is a rounding error.

The other running cost is storage rent: every voucher, provider, service and receipt is a ledger entry that rents space for its TTL. [Storage and rent costs](costs.md) lists the measured size and rent of each object and shows how to reproduce the numbers.

## Who pays what

| Action | Who submits | Who pays the network fee |
| --- | --- | --- |
| `create_voucher` | Funder | Funder |
| `reduce_amount` | Funder | Funder |
| `claim` | Clinic | Clinic |
| `attest` | Attester | Attester |
| `settle` | Anyone | Whoever submits |
| `refund` | Anyone | Whoever submits |

Because `settle` and `refund` are permissionless, an operator can run a keeper that settles eligible vouchers on everyone's behalf and absorbs those fees, including the rent for the receipt that `settle` mints ([Running a settlement keeper](../developers/keepers.md#what-it-costs)). Nothing in the protocol depends on that keeper existing — it is a convenience, not a dependency.

## Assumption: the token moves exact amounts

Every number on this page assumes that a transfer of `x` moves exactly `x`: the sender loses `x` and the recipient gains `x`. USDC's Stellar asset contract behaves this way. A token with transfer fees, burn-on-transfer or balance-changing hooks does not, and an escrow built on it would record more than it holds.

The voucher contract does not trust this assumption blindly. It checks balances around every transfer and fails closed with `TokenAmountMismatch` (#34) if the amounts differ, so such a token cannot be used. It does not support one either. Deploy only against a standard Stellar asset contract; item 3.11 of the [mainnet checklist](../developers/mainnet-checklist.md#3-parameters) makes this a launch gate.

## Why there is no float

The contract holds no balances and has no deposit function. Money enters only as a voucher already bound to a clinic, a service and an expiry, and it can only leave to that clinic or back to the funder.

This is a deliberate design constraint rather than an oversight, and it is the difference between a prepaid voucher and stored value. A general reloadable balance is e-money in most jurisdictions and brings licensing with it. A prepaid voucher for an identified provider and an identified service generally falls under limited-network carve-outs.

The protocol also **bears no risk**. It does not pool premiums, does not underwrite, and does not pay out on a health event. The moment a system takes money in and promises to pay for a future uncertain medical need, it is insurance and needs a licence. This protocol only ever moves money a funder has already committed to a specific purchase.
