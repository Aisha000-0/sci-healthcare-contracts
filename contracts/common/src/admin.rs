//! Admin storage, the two-step handover, and the events it emits.

use soroban_sdk::{contractevent, Address, Env, IntoVal, Val};

use crate::{extend_instance, CommonError};

// Field names and the `#[topic]` annotation below are part of the protocol's
// public interface: indexers decode by name and filter by the current admin's
// address, so renaming either is a breaking change.
//
// This note is a plain comment on purpose. Doc comments on an event are
// compiled into the interface spec of every contract that links it, and paid
// for in wasm size each time.

/// Emitted when an admin nominates a successor. The nominee must call
/// `accept_admin` to complete the handover.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdminProposed {
    #[topic]
    pub admin: Address,
    pub pending_admin: Address,
}

/// Emitted when the nominee accepts and becomes the new admin.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdminChanged {
    pub new_admin: Address,
}

pub fn read_admin<K>(env: &Env, key: &K) -> Option<Address>
where
    K: IntoVal<Env, Val>,
{
    env.storage().instance().get(key)
}

pub fn write_admin<K>(env: &Env, key: &K, admin: &Address)
where
    K: IntoVal<Env, Val>,
{
    env.storage().instance().set(key, admin);
}

pub fn read_pending_admin<K>(env: &Env, key: &K) -> Option<Address>
where
    K: IntoVal<Env, Val>,
{
    env.storage().instance().get(key)
}

/// Records a nominee and keeps the instance alive until they accept.
pub fn propose_admin<K>(env: &Env, pending_key: &K, new_admin: &Address)
where
    K: IntoVal<Env, Val>,
{
    env.storage().instance().set(pending_key, new_admin);
    extend_instance(env);
}

/// Consumes the pending nomination, but only for the nominee who signs.
///
/// Returns the accepted address so each contract can write it wherever it
/// keeps its own admin (an instance entry, or its `Config`).
pub fn take_pending_admin<K>(
    env: &Env,
    pending_key: &K,
    new_admin: &Address,
) -> Result<Address, CommonError>
where
    K: IntoVal<Env, Val>,
{
    let pending: Address =
        read_pending_admin(env, pending_key).ok_or(CommonError::NoPendingAdmin)?;
    if pending != *new_admin {
        return Err(CommonError::NotAuthorized);
    }
    new_admin.require_auth();

    env.storage().instance().remove(pending_key);
    extend_instance(env);
    Ok(pending)
}

/// Checks `admin` against the stored address, then demands its signature.
///
/// The order matters: a wrong `admin` argument fails before any signature is
/// requested, so a caller cannot probe the role with an unsigned address.
pub fn require_admin(stored: &Address, admin: &Address) -> Result<(), CommonError> {
    if stored != admin {
        return Err(CommonError::NotAuthorized);
    }
    admin.require_auth();
    Ok(())
}
