//! Typed contract events.
//!
//! Field names here are part of the protocol's public interface: the
//! indexer decodes these by name. Renaming a field is a breaking change.

pub use sci_common::AdminChanged;
pub use sci_common::AdminProposed;
use soroban_sdk::{contractevent, Address, BytesN, String};

use crate::types::{ProviderCategory, ProviderStatus};

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Initialized {
    pub admin: Address,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderRegistered {
    #[topic]
    pub provider: Address,
    pub name: String,
    pub country: String,
    pub registered_at: u64,
    pub category: ProviderCategory,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderUpdated {
    #[topic]
    pub owner: Address,
    pub name: String,
    pub country: String,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderCategoryChanged {
    #[topic]
    pub provider: Address,
    pub category: ProviderCategory,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderStatusChanged {
    #[topic]
    pub provider: Address,
    pub status: ProviderStatus,
    /// Why the status changed, as documented in `docs/protocol/trust.md`.
    pub reason_code: u32,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VerificationEvidenceSet {
    #[topic]
    pub provider: Address,
    pub evidence_hash: BytesN<32>,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VerificationExpirySet {
    #[topic]
    pub provider: Address,
    /// Zero means the expiry was cleared.
    pub expires_at: u64,
}

/// Fired by `check_verification_expiry` once per `expires_at` cycle, inside
/// the configured warning window before a provider's verification lapses.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VerificationExpiringSoon {
    #[topic]
    pub provider: Address,
    pub expires_at: u64,
    pub now: u64,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ServiceUpserted {
    #[topic]
    pub provider: Address,
    #[topic]
    pub code: u32,
    pub label: String,
    pub price: i128,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ServiceRemoved {
    #[topic]
    pub provider: Address,
    pub code: u32,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ServicePriceScheduled {
    #[topic]
    pub provider: Address,
    #[topic]
    pub code: u32,
    pub price: i128,
    pub effective_at: u64,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ServiceAvailabilityChanged {
    #[topic]
    pub provider: Address,
    #[topic]
    pub code: u32,
    pub available: bool,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AttesterAdded {
    #[topic]
    pub attester: Address,
}

/// A clinic declared how many vouchers it can have outstanding at once.
/// `max_outstanding` is 0 for unlimited.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CapacityChanged {
    #[topic]
    pub provider: Address,
    pub max_outstanding: u32,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AttesterRemoved {
    #[topic]
    pub attester: Address,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VerifierAdded {
    #[topic]
    pub verifier: Address,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VerifierRemoved {
    #[topic]
    pub verifier: Address,
}
