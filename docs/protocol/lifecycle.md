---
title: How a voucher works
nav_order: 2
language: en
translations:
  fr: /fr/protocol/lifecycle.html
  sw: /sw/protocol/lifecycle.html
---

# How a voucher works

A voucher is one commitment to pay one clinic for one service. It moves through a fixed set of states, and every transition is a contract call that someone specific is authorised to make.

```
                 claim              attest             settle
  Funded ──────────────> Claimed ───────────> Attested ────────> Settled
    │                       │                     │
    │ refund                │ dispute             │ dispute
    │ (expired or           ▼                     ▼
    │  clinic inactive)  Disputed <───────────────┘
    ▼                       │
 Refunded  <──── resolve ────┴──── resolve ────> Settled
    ▲                       ▲
    ├── refund (Claimed, never attested, 7 days past expiry)
    └── refund (Disputed, 30 days after dispute)
```

`Settled` and `Refunded` are terminal. Nothing leaves them.

## The states

### Funded

The funder has called `create_voucher`. USDC has moved from their account into the contract. The voucher records the clinic, the service code, the amount, an expiry, and an opaque beneficiary reference.

Before accepting the money the contract checks three things: the clinic is `Active` in the registry, the clinic actually offers that service, and the amount is at least the listed price. If any fails, nothing moves.

**Who can act:** the clinic can `claim`. After expiry, anyone can `refund`; if the clinic is no longer active in the registry, anyone can refund at once, before expiry.

### Claimed

The patient turned up and the clinic called `claim`. This is the clinic saying "this person is in front of me", not "I have been paid".

A voucher cannot be claimed after it expires, and a clinic that has been suspended since the voucher was funded cannot claim it at all.

**Who can act:** an attester can `attest`. The funder can `dispute`. If no attestation arrives, anyone can `refund` once the voucher is seven days past its expiry — the claim grace period. A suspension does not shorten this path, because care may already have been given.

The grace period exists so that a claim on its own can never hold the funder's money hostage. Seven days gives a slow attester time to confirm care that happened just before expiry; after that, the money goes home.

### Attested

An attester has confirmed the care was delivered. This starts the dispute window — 72 hours in the production configuration. The voucher records that attester, because settlement pays them a share of the protocol fee.

The contract refuses this call from the clinic that is going to be paid.

**Who can act:** the funder can `dispute` until the window closes. After it closes, anyone can `settle`.

### Settled

The dispute window closed and `settle` ran. The clinic received the amount less the protocol fee, the attester received its configured share of the fee, the rest of the fee went to the fee account, and a care receipt was minted. The clinic's net is the same whether or not an attester share is configured, and the three payouts sum exactly to the voucher amount.

`settle` takes no authorisation. This is deliberate: a clinic that has delivered care and been attested should never have to chase the funder, or us, to be paid.

### Disputed

The funder contested the claim. Funds stay in escrow until the admin resolves it in favour of one party or the other. The admin cannot send the money anywhere else. The voucher records when it was disputed; if it remains unresolved for 30 days (`DISPUTE_RESOLUTION_SECS`), anyone may call `refund` to return the full amount to the funder.

A dispute carries a `reason_code`. The contract stores and emits it without interpreting it; the app, the indexer and whoever resolves disputes share this convention:

| Code | Meaning |
| --- | --- |
| 1 | The patient was not seen |
| 2 | Care was not delivered as described |
| 3 | A different service was provided |
| 4 | Something else |

New codes may be added. Existing codes are never renumbered.

The clinic may respond once with `respond_to_dispute(provider, voucher_id, response_code)`. The contract stores the nonzero code on the voucher and emits `dispute_responded`; the admin can consider both codes when resolving the case. Codes are categories, not free text:

| Code | Meaning |
| --- | --- |
| 1 | The clinic states the patient was seen |
| 2 | The clinic states care was delivered as described |
| 3 | The clinic states the service listed on the voucher was provided |
| 4 | Another response |

Zero means no response. New codes may be added, but existing codes are never renumbered. The contract stores these codes without validating their meaning.

The deployment may ask the funder for a refundable **dispute bond**. It comes back when the dispute is upheld or never resolved, and goes to the clinic when it is rejected. It is off by default; see [economics](economics.md#the-dispute-bond).

### Refunded

The voucher expired unclaimed, the clinic was no longer active before it could be claimed, it was claimed but never attested within the grace period, a dispute was resolved in the funder's favour, or anyone refunded an unresolved dispute after 30 days. The **full** amount goes back — no fee is taken on care that did not happen.

## The dispute sequence

Everyone in a dispute has a fixed part to play: the admin can resolve it, and if the admin does not act within 30 days anyone can refund it to the funder:

```mermaid
sequenceDiagram
    autonumber
    actor Funder
    participant Clinic
    actor Attester
    participant Voucher as Voucher contract
    actor Admin

    Funder->>Voucher: create_voucher(funder, beneficiary_ref, provider, service_code, amount, expires_at)
    Voucher-->>Funder: voucher_id (Funded)

    Clinic->>Voucher: claim(provider, voucher_id)
    Voucher-->>Clinic: Claimed

    Attester->>Voucher: attest(attester, voucher_id)
    Voucher-->>Funder: VoucherAttested (72-hour dispute window opens)

    alt Funder disputes in time
        Funder->>Voucher: dispute(funder, voucher_id, reason_code)
        Voucher-->>Funder: Disputed (funds stay in escrow)
        alt Admin resolves before a refund
            Note over Voucher: Admin can route funds only<br/>to the funder or the clinic.
            Admin->>Voucher: resolve_dispute(admin, voucher_id, refund_funder)
            alt refund_funder = true
                Voucher-->>Funder: VoucherRefunded (full amount, no fee)
            else refund_funder = false
                Voucher-->>Clinic: VoucherSettled (amount less fee)
                Voucher->>Voucher: mint care receipt
            end
        else Dispute remains unresolved for 30 days
            Note over Funder,Voucher: refund is permissionless
            Funder->>Voucher: refund(voucher_id)
            Voucher-->>Funder: VoucherRefunded (full amount, no fee)
        end
    else Window closes with no dispute
        Note over Funder,Voucher: settle is permissionless
        Voucher-->>Clinic: VoucherSettled (amount less fee)
        Voucher->>Voucher: mint care receipt
    end
```

A funder may also open a dispute straight after `claim`, before any attestation: `dispute` accepts a voucher in `Claimed`. The same sequence then applies, with the admin resolving it.

If the admin does not resolve a dispute within 30 days, anyone may call `refund` and the full amount returns to the funder. A refund and an admin resolution compete for the same disputed voucher: whichever succeeds first closes it.

If the clinic claims but no attester ever confirms delivery, the dispute window never opens. Instead, `refund` lets anyone return the full amount to the funder once the voucher is seven days past its expiry (`CLAIM_GRACE_SECS`). The clinic cannot keep the money by staying silent.

## A worked example

Amina, working in London, wants to cover her mother's antenatal visit at a clinic in Lagos.

1. She opens the app, finds the clinic, and picks "Antenatal visit — $5.00".
2. She enters her mother's clinic card number and a secret key. Her browser turns these into an opaque 32-byte reference. Neither the card number nor the key ever leaves her device.
3. She signs one transaction. $5.00 USDC moves into the contract, bound to that clinic, that service, and an expiry 30 days out.
4. Her mother attends. The clinic calls `claim`.
5. A community health worker registered as an attester confirms the visit happened.
6. 72 hours pass with no dispute.
7. Anyone calls `settle`. The clinic receives $4.95. The protocol keeps $0.05.
8. A care receipt is minted against the beneficiary reference. Amina's mother now has verifiable proof that this care was paid for, with no clinical information attached to it.

If her mother never attends, after 30 days Amina calls `refund` and gets the full $5.00 back.
