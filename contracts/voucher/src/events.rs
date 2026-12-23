//! Typed contract events.
//!
//! Field names here are part of the protocol's public interface: the
//! indexer decodes these by name. Renaming a field is a breaking change.

pub use sci_common::AdminChanged;
pub use sci_common::AdminProposed;
pub use sci_common_upgrade::Upgraded;
use soroban_sdk::{contractevent, Address, BytesN};

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Initialized {
    pub admin: Address,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VoucherCreated {
    #[topic]
    pub funder: Address,
    #[topic]
    pub provider: Address,
    /// Indexed so a patient can find every voucher funded for them,
    /// including ones not yet settled.
    #[topic]
    pub beneficiary_ref: BytesN<32>,
    pub voucher_id: u64,
    pub service_code: u32,
    pub amount: i128,
    pub created_at: u64,
    pub expires_at: u64,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VoucherClaimed {
    #[topic]
    pub provider: Address,
    pub voucher_id: u64,
    pub claimed_at: u64,
    /// Appended, after the original fields: what was claimed, in the
    /// voucher's own event, so a single event needs no storage lookup.
    pub service_code: u32,
    pub amount: i128,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VoucherDeclined {
    #[topic]
    pub provider: Address,
    pub voucher_id: u64,
    pub reason_code: u32,
    pub service_code: u32,
    pub amount: i128,
}

/// A provider gave up a claim on a voucher whose patient never attended,
/// returning it to `Funded` so it can be reclaimed or refunded.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClaimReleased {
    #[topic]
    pub provider: Address,
    pub voucher_id: u64,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VoucherAttested {
    #[topic]
    pub attester: Address,
    pub voucher_id: u64,
    pub attested_at: u64,
    pub dispute_deadline: u64,
    /// Appended, after the original fields; see `VoucherClaimed`.
    pub service_code: u32,
    pub amount: i128,
    /// Appended: attestations this attester has left today (UTC), so a
    /// burst from one key is visible to the indexer as it happens.
    pub remaining_today: u32,
    /// Appended: bounded clinical outcome code from `attest_with_outcome`
    /// (`OUTCOME_UNSPECIFIED` when attested with plain `attest`).
    pub outcome_code: u32,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VoucherDisputed {
    #[topic]
    pub funder: Address,
    pub voucher_id: u64,
    pub reason_code: u32,
    /// Appended, after the original fields; see `VoucherClaimed`.
    pub service_code: u32,
    pub amount: i128,
}

/// The admin changed the bond a funder posts to dispute. `bps` is 0 when
/// disputing is free.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DisputeBondChanged {
    #[topic]
    pub admin: Address,
    pub bps: u32,
}

/// A funder posted a bond with their dispute.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DisputeBondPosted {
    #[topic]
    pub funder: Address,
    pub voucher_id: u64,
    pub amount: i128,
}

/// A dispute ended and its bond was paid out: `returned` to the funder and
/// `forfeited` to the clinic. The two sum to the bond posted.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DisputeBondReleased {
    #[topic]
    pub funder: Address,
    #[topic]
    pub provider: Address,
    pub voucher_id: u64,
    pub returned: i128,
    pub forfeited: i128,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DisputeResponded {
    #[topic]
    pub provider: Address,
    pub voucher_id: u64,
    pub response_code: u32,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VoucherSettled {
    #[topic]
    pub provider: Address,
    pub voucher_id: u64,
    pub net: i128,
    pub fee: i128,
    /// Appended, after the original fields: the gross amount escrowed,
    /// beside the `net` and `fee` that were paid out.
    pub service_code: u32,
    pub amount: i128,
    /// Appended: the part of `fee` routed to the attester. The fee account
    /// received `fee - attester_share`, so `net + fee == amount`.
    pub attester_share: i128,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VoucherRedeemed {
    #[topic]
    pub provider: Address,
    pub voucher_id: u64,
    pub amount: i128,
    pub net: i128,
    pub fee: i128,
    pub remaining: i128,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VoucherRefunded {
    #[topic]
    pub funder: Address,
    pub voucher_id: u64,
    /// The amount paid back to `funder`: the whole voucher amount, or
    /// `amount - co_funder_share` once a co-funder has topped it up.
    pub amount: i128,
    /// Appended, after the original fields; see `VoucherClaimed`.
    pub service_code: u32,
}

/// Fired alongside `VoucherRefunded` when a voucher has a co-funder: its
/// share of the refund going back to it.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CoFunderRefunded {
    #[topic]
    pub co_funder: Address,
    pub voucher_id: u64,
    pub amount: i128,
}

/// Fired by `add_co_funder` when a second funder tops up an unclaimed
/// voucher.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VoucherCoFunded {
    #[topic]
    pub co_funder: Address,
    pub voucher_id: u64,
    pub amount: i128,
    /// The voucher's total amount after this contribution.
    pub total_amount: i128,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VoucherAmountReduced {
    #[topic]
    pub funder: Address,
    pub voucher_id: u64,
    /// Appended, after the original fields; see `VoucherClaimed`.
    pub service_code: u32,
    /// The amount escrowed before this call.
    pub previous_amount: i128,
    /// The amount escrowed now.
    pub amount: i128,
    /// What went back to the funder: `previous_amount - amount`.
    pub refunded: i128,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VoucherRedirected {
    #[topic]
    pub funder: Address,
    #[topic]
    pub new_provider: Address,
    pub voucher_id: u64,
    pub previous_provider: Address,
    pub service_code: u32,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VoucherReassigned {
    #[topic]
    pub funder: Address,
    pub voucher_id: u64,
    pub old_ref: BytesN<32>,
    pub new_ref: BytesN<32>,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DisputeResolved {
    #[topic]
    pub admin: Address,
    pub voucher_id: u64,
    /// `true` only when the funder received the whole voucher back.
    pub refunded_funder: bool,
    /// Appended: the gross amount awarded to the clinic, before the fee.
    /// Zero on a full refund, the whole voucher on a full payout, and
    /// anything between for `resolve_split`.
    pub to_provider: i128,
    /// Appended: the protocol fee deducted from `to_provider`.
    pub fee: i128,
    /// Appended: the remainder returned to the funder.
    pub to_funder: i128,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AttestationCapChanged {
    #[topic]
    pub admin: Address,
    pub cap: u32,
}

/// The admin changed the range a funder's per-voucher dispute window must
/// fall in.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DisputeWindowBoundsChanged {
    #[topic]
    pub admin: Address,
    pub min: u64,
    pub max: u64,
}

/// The admin changed the most value one clinic may hold in escrow. `max` is
/// 0 for unlimited.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EscrowCapChanged {
    #[topic]
    pub admin: Address,
    pub max: i128,
}

/// The admin changed the value above which a voucher must carry a presence
/// commitment. `threshold` is 0 when no protocol-level requirement applies.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PresenceThresholdChanged {
    #[topic]
    pub admin: Address,
    pub threshold: i128,
}
