//! Issue #797: permanently freeze selected config parameters.
//!
//! Integrators that build on a deployment want guarantees that certain
//! parameters (for example the platform fee) can never change again.
//! `freeze_parameter` disables the setter for one parameter for good. A
//! parameter is named by the same `fn_id` the cosigner gate uses (see
//! `set_sensitive_functions`):
//!
//! | `fn_id` | Setter(s) disabled |
//! |---|---|
//! | 1 | `set_platform_fee`, `schedule_platform_fee`, `apply_scheduled_fee` |
//! | 2 | `set_token_allowlist_enabled` |
//! | 3 | `set_referral_discount_bps` |
//! | 4 | `set_arbiter_fee` |
//! | 5 | `set_min_amount` |
//! | 6 | `set_fee_rebate_bps` |
//! | 18 | `set_token_outflow_limit` |
//!
//! A pending co-signed change (issue #473) for a frozen parameter can no
//! longer be accepted, and freezing the platform fee also discards any
//! scheduled fee change (issue #541).
//!
//! There is no unfreeze entry point. The frozen set is append-only, and
//! `migrate` refuses to finish if a migration step removed any entry from it.
//!
//! `freeze_parameter` is admin-only and, when a config cosigner is set, also
//! needs the cosigner's authorization. It panics with `InvalidParameterId`
//! for an id outside the table above and `ParameterAlreadyFrozen` for a
//! repeat, and emits `("parameter_frozen",)` with `fn_id`. A frozen setter
//! panics with `ParameterFrozen`.

use soroban_sdk::{contractimpl, Address, Env, Symbol, Vec};
use crate::*;

#[contractimpl]
impl HireSettleContract {
    /// Permanently disable the setter `fn_id` (issue #797).
    pub fn freeze_parameter(env: Env, admin: Address, fn_id: u32) {
        Self::assert_admin(&env, &admin);
        let cosigner: Option<Address> = env.storage().persistent().get(&DataKey2::ConfigCosigner);
        if let Some(cosigner) = cosigner {
            // The admin's own authorization already covers a cosigner that is
            // the same address.
            if cosigner != admin {
                cosigner.require_auth();
            }
        }
        if !Self::is_freezable_parameter(fn_id) {
            panic!("InvalidParameterId");
        }
        let mut frozen = Self::frozen_parameters_internal(&env);
        if frozen.contains(fn_id) {
            panic!("ParameterAlreadyFrozen");
        }
        frozen.push_back(fn_id);
        env.storage()
            .persistent()
            .set(&DataKey4::FrozenParameters, &frozen);
        env.storage()
            .persistent()
            .extend_ttl(&DataKey4::FrozenParameters, 100_000, 6_300_000);

        // A fee change scheduled before the freeze must never take effect.
        if fn_id == FN_SET_PLATFORM_FEE {
            env.storage()
                .instance()
                .remove(&DataKey3::ScheduledPlatformFee);
        }

        env.events()
            .publish((Symbol::new(&env, "parameter_frozen"),), fn_id);
    }

    /// Frozen setter ids (issue #797).
    pub fn get_frozen_parameters(env: Env) -> Vec<u32> {
        Self::frozen_parameters_internal(&env)
    }

    pub(crate) fn frozen_parameters_internal(env: &Env) -> Vec<u32> {
        env.storage()
            .persistent()
            .get(&DataKey4::FrozenParameters)
            .unwrap_or_else(|| Vec::new(env))
    }

    /// Panic with `ParameterFrozen` if `fn_id` has been frozen.
    pub(crate) fn assert_parameter_not_frozen(env: &Env, fn_id: u32) {
        if Self::frozen_parameters_internal(env).contains(fn_id) {
            panic!("{}", ERR_PARAMETER_FROZEN);
        }
    }

    /// Config parameters `freeze_parameter` accepts. Excludes the no-op
    /// proposal id, `recover_stray_tokens` (an action, not a parameter;
    /// freezing it would strand stray tokens for good) and the per-function
    /// pause ids.
    fn is_freezable_parameter(fn_id: u32) -> bool {
        matches!(
            fn_id,
            FN_SET_PLATFORM_FEE
                | FN_SET_TOKEN_ALLOWLIST_ENABLED
                | FN_SET_REFERRAL_DISCOUNT_BPS
                | FN_SET_ARBITER_FEE
                | FN_SET_MIN_AMOUNT
                | FN_SET_FEE_REBATE_BPS
                | FN_SET_TOKEN_OUTFLOW_LIMIT
        )
    }
}
