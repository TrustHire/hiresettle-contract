use crate::*;
use soroban_sdk::{contractimpl, Address, BytesN, Env, Map, String, Symbol, Vec};

#[contractimpl]
impl HireSettleContract {
    // ----------------------------------------------------------
    // INIT
    // ----------------------------------------------------------

    /// Initializes the HireSettle contract.
    ///
    /// # Caller
    /// Called by the contract deployer or initial administrator (`admin`). Requires authentication from `admin`.
    ///
    /// # Initialized State
    /// Sets up default contract storage values:
    /// - `DataKey::Admin`: Set to `admin`
    /// - `DataKey::Paused`: Set to `false`
    /// - `DataKey::PlatformFee`: Set to 0 bps with treasury `admin`
    /// - `DataKey::Version`: Set to `DEFAULT_VERSION` ("0.2.0")
    /// - `DataKey::Config(ConfigKey::MinEngagementAmount)`: Set to `DEFAULT_MIN_ENGAGEMENT_AMOUNT` (100,000 stroops)
    ///
    /// # One-Time-Only / Calling Twice
    /// Note: No already-initialized guard is currently present. If invoked again, it will overwrite
    /// all initialized storage fields provided `admin.require_auth()` succeeds.
    ///
    /// # Panics
    /// Panics if authentication from `admin` (`admin.require_auth()`) fails.
    pub fn init(env: Env, admin: Address) {
        admin.require_auth();
        env.storage().instance().set(&DataKey::Admin, &admin);
        env.storage().persistent().set(&DataKey::Paused, &false);
        env.storage().persistent().set(
            &DataKey::PlatformFee,
            &PlatformFee {
                bps: 0,
                treasury: admin,
            },
        );

        // Issue #16: Initialize contract version
        env.storage()
            .persistent()
            .set(&DataKey::Version, &String::from_str(&env, DEFAULT_VERSION));

        // Issue #17: Initialize minimum engagement amount
        env.storage().persistent().set(
            &DataKey::Config(ConfigKey::MinEngagementAmount),
            &DEFAULT_MIN_ENGAGEMENT_AMOUNT,
        );

        // Issue #693: fresh deployments start at the current schema version so
        // they never need a migration; upgraded contracts keep their old value.
        env.storage().persistent().set(
            &DataKey::StorageSchemaVersion,
            &EXPECTED_STORAGE_SCHEMA_VERSION,
        );
    }

    // ----------------------------------------------------------
    // ADMIN CONFIGURATION
    // ----------------------------------------------------------

    /// Set the platform fee in basis points and the treasury that receives it.
    /// `bps` is capped at 500 (5%).
    /// When a config cosigner is set and this setter is marked sensitive
    /// (issue #473), stores a pending change instead of applying immediately.
    /// When a non-zero fee-change delay is configured (issue #541), the change
    /// is scheduled exactly as by [`Self::schedule_platform_fee`] instead of
    /// applied; with the default delay of 0 it applies immediately.
    /// Can be called by the dedicated fee manager role or main admin.
    pub fn set_platform_fee(env: Env, caller: Address, bps: u32, treasury: Address) {
        Self::assert_not_paused(&env);
        Self::assert_fee_manager(&env, &caller);
        Self::assert_parameter_not_frozen(&env, FN_SET_PLATFORM_FEE);

        if bps > MAX_PLATFORM_FEE_BPS {
            panic!("FeeTooHigh");
        }

        if Self::defer_if_sensitive(
            &env,
            FN_SET_PLATFORM_FEE,
            bps,
            0,
            false,
            Some(treasury.clone()),
            None,
        ) {
            return;
        }

        Self::set_or_schedule_platform_fee(&env, bps, treasury);
    }

    /// Return the current platform fee configuration.
    pub fn get_platform_fee(env: Env) -> (u32, Address) {
        let fee = Self::get_platform_fee_internal(&env);
        (fee.bps, fee.treasury)
    }

    // ----------------------------------------------------------
    // ISSUE #541 — SCHEDULED PLATFORM FEE CHANGES
    // ----------------------------------------------------------

    /// Admin schedules a platform-fee change that takes effect only after the
    /// fee-change delay, so parties funding an engagement can see a new rate
    /// coming before it is charged. Mirrors the upgrade time-lock (issue #69):
    /// scheduling again while a change is pending **overwrites** it and
    /// restarts the countdown from the current ledger.
    ///
    /// Not subject to the config-cosigner gate (issue #473); the delay is the
    /// safeguard here.
    ///
    /// # Panics
    /// - `"ContractPaused"` — the contract is paused.
    /// - `"unauthorized"` — caller is not the admin.
    /// - `"FeeTooHigh"` — `bps` exceeds 500.
    ///
    /// # Events
    /// `("fee_change_scheduled",)` with `(bps, treasury, effective_after_ledger)`.
    pub fn schedule_platform_fee(env: Env, caller: Address, bps: u32, treasury: Address) {
        Self::assert_not_paused(&env);
        Self::assert_fee_manager(&env, &caller);
        Self::assert_parameter_not_frozen(&env, FN_SET_PLATFORM_FEE);

        if bps > MAX_PLATFORM_FEE_BPS {
            panic!("FeeTooHigh");
        }

        Self::schedule_platform_fee_internal(&env, bps, treasury);
    }

    /// Apply the scheduled platform-fee change once its delay has elapsed.
    /// Permissionless — anyone may call this once `effective_after_ledger` is
    /// reached, like `execute_upgrade`.
    ///
    /// # Panics
    /// - `"NoScheduledFee"` — no change is scheduled.
    /// - `"FeeChangeDelayNotElapsed"` — the current ledger is before
    ///   `effective_after_ledger`.
    ///
    /// # Events
    /// `("fee_change_applied",)` with `(bps, treasury)`, followed by the usual
    /// `("platform_fee_set",)` with `(bps, treasury)`.
    pub fn apply_scheduled_fee(env: Env) {
        Self::assert_parameter_not_frozen(&env, FN_SET_PLATFORM_FEE);
        let scheduled: ScheduledPlatformFee = env
            .storage()
            .instance()
            .get(&DataKey3::ScheduledPlatformFee)
            .unwrap_or_else(|| panic!("NoScheduledFee"));

        if env.ledger().sequence() < scheduled.effective_after_ledger {
            panic!("FeeChangeDelayNotElapsed");
        }

        env.storage()
            .instance()
            .remove(&DataKey3::ScheduledPlatformFee);

        env.events().publish(
            (Symbol::new(&env, "fee_change_applied"),),
            (scheduled.bps, scheduled.treasury.clone()),
        );
        Self::write_platform_fee(&env, scheduled.bps, scheduled.treasury);
    }

    /// Admin cancels the scheduled platform-fee change; the current fee stays
    /// in effect.
    ///
    /// # Panics
    /// - `"unauthorized"` — caller is not the fee manager or admin.
    /// - `"NoScheduledFee"` — no change is scheduled.
    ///
    /// # Events
    /// `("fee_change_cancelled",)` with `(bps, treasury)` of the cancelled change.
    pub fn cancel_scheduled_fee(env: Env, caller: Address) {
        Self::assert_fee_manager(&env, &caller);

        let scheduled: ScheduledPlatformFee = env
            .storage()
            .instance()
            .get(&DataKey3::ScheduledPlatformFee)
            .unwrap_or_else(|| panic!("NoScheduledFee"));

        env.storage()
            .instance()
            .remove(&DataKey3::ScheduledPlatformFee);

        env.events().publish(
            (Symbol::new(&env, "fee_change_cancelled"),),
            (scheduled.bps, scheduled.treasury),
        );
    }

    /// Return the scheduled platform-fee change as
    /// `(bps, treasury, effective_after_ledger)`, or `None` if none is pending.
    pub fn get_scheduled_fee(env: Env) -> Option<(u32, Address, u32)> {
        env.storage()
            .instance()
            .get::<DataKey3, ScheduledPlatformFee>(&DataKey3::ScheduledPlatformFee)
            .map(|s| (s.bps, s.treasury, s.effective_after_ledger))
    }

    /// Admin sets how many ledgers a scheduled platform-fee change must wait
    /// before it can be applied. `0` (the default) keeps `set_platform_fee`
    /// immediate. Changing the delay does not move the `effective_after_ledger`
    /// of a change that is already scheduled.
    ///
    /// # Events
    /// `("fee_change_delay_set",)` with `ledgers`.
    pub fn set_fee_change_delay(env: Env, admin: Address, ledgers: u32) {
        Self::assert_admin(&env, &admin);
        env.storage()
            .instance()
            .set(&DataKey::Config(ConfigKey::FeeChangeDelay), &ledgers);
        env.events()
            .publish((Symbol::new(&env, "fee_change_delay_set"),), ledgers);
    }

    /// Return the fee-change delay in ledgers (default `0`).
    pub fn get_fee_change_delay(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::FeeChangeDelay))
            .unwrap_or(0u32)
    }

    /// Apply a validated platform-fee change now when the fee-change delay is
    /// `0`, otherwise schedule it (issue #541). Shared by `set_platform_fee`
    /// and a cosigner-accepted `FN_SET_PLATFORM_FEE` change (issue #473).
    pub(crate) fn set_or_schedule_platform_fee(env: &Env, bps: u32, treasury: Address) {
        if Self::get_fee_change_delay(env.clone()) == 0 {
            Self::write_platform_fee(env, bps, treasury);
        } else {
            Self::schedule_platform_fee_internal(env, bps, treasury);
        }
    }

    fn schedule_platform_fee_internal(env: &Env, bps: u32, treasury: Address) {
        let effective_after_ledger = env
            .ledger()
            .sequence()
            .saturating_add(Self::get_fee_change_delay(env.clone()));
        env.storage().instance().set(
            &DataKey3::ScheduledPlatformFee,
            &ScheduledPlatformFee {
                bps,
                treasury: treasury.clone(),
                effective_after_ledger,
            },
        );
        env.events().publish(
            (Symbol::new(env, "fee_change_scheduled"),),
            (bps, treasury, effective_after_ledger),
        );
    }

    fn write_platform_fee(env: &Env, bps: u32, treasury: Address) {
        env.storage().persistent().set(
            &DataKey::PlatformFee,
            &PlatformFee {
                bps,
                treasury: treasury.clone(),
            },
        );
        env.events()
            .publish((Symbol::new(env, "platform_fee_set"),), (bps, treasury));
    }

    /// Set the minimum absolute platform fee charged per fee-bearing payout
    /// (issue #478). 0 (the default) disables the floor. The floor never
    /// raises a fee above the payout itself and does not apply to waived
    /// engagements.
    pub fn set_platform_fee_floor(env: Env, admin: Address, floor_amount: i128) {
        Self::assert_not_paused(&env);
        Self::assert_admin(&env, &admin);
        if floor_amount < 0 {
            panic!("InvalidFeeFloor");
        }
        env.storage()
            .persistent()
            .set(&DataKey2::PlatformFeeFloor, &floor_amount);
        env.events()
            .publish((Symbol::new(&env, "platform_fee_floor_set"),), floor_amount);
    }

    /// Return the platform fee floor (0 when unset).
    pub fn get_platform_fee_floor(env: Env) -> i128 {
        env.storage()
            .persistent()
            .get(&DataKey2::PlatformFeeFloor)
            .unwrap_or(0)
    }

    /// Override the base platform-fee bps for engagements in `token`
    /// (issue #479). Tiers and referral discounts apply on top of this base.
    /// Capped at 500 bps like `set_platform_fee`.
    pub fn set_token_platform_fee(env: Env, admin: Address, token: Address, bps: u32) {
        Self::assert_not_paused(&env);
        Self::assert_admin(&env, &admin);
        if bps > MAX_PLATFORM_FEE_BPS {
            panic!("FeeTooHigh");
        }
        env.storage()
            .persistent()
            .set(&DataKey2::TokenPlatformFee(token.clone()), &bps);
        env.events()
            .publish((Symbol::new(&env, "token_platform_fee_set"),), (token, bps));
    }

    /// Remove a per-token fee override; the token falls back to the global rate.
    pub fn remove_token_platform_fee(env: Env, admin: Address, token: Address) {
        Self::assert_not_paused(&env);
        Self::assert_admin(&env, &admin);
        env.storage()
            .persistent()
            .remove(&DataKey2::TokenPlatformFee(token.clone()));
        env.events()
            .publish((Symbol::new(&env, "token_platform_fee_removed"),), token);
    }

    /// Return the per-token base bps override, if any.
    pub fn get_token_platform_fee(env: Env, token: Address) -> Option<u32> {
        env.storage()
            .persistent()
            .get(&DataKey2::TokenPlatformFee(token))
    }

    // ----------------------------------------------------------
    // ISSUE #539 — PER-COMPANY PLATFORM FEE OVERRIDE
    // ----------------------------------------------------------

    /// Override the base platform-fee bps for every engagement whose company
    /// is `company`, on every payout path. Takes precedence over the per-token
    /// override, fee tiers (live or snapshotted) and the global rate; an
    /// engagement fee waiver still wins over it, and the referral discount,
    /// fee floor and rebate still apply on top. Capped at 500 bps like
    /// `set_platform_fee`.
    ///
    /// # Panics
    /// - `"FeeTooHigh"` — `bps` exceeds 500.
    pub fn set_company_platform_fee(env: Env, admin: Address, company: Address, bps: u32) {
        Self::assert_not_paused(&env);
        Self::assert_admin(&env, &admin);
        if bps > MAX_PLATFORM_FEE_BPS {
            panic!("FeeTooHigh");
        }
        let key = DataKey2::CompanyPlatformFee(company.clone());
        env.storage().persistent().set(&key, &bps);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
        env.events().publish(
            (Symbol::new(&env, "company_platform_fee_set"),),
            (company, bps),
        );
    }

    /// Remove a company's fee override; its engagements fall back to the
    /// token / tier / global resolution.
    pub fn remove_company_platform_fee(env: Env, admin: Address, company: Address) {
        Self::assert_not_paused(&env);
        Self::assert_admin(&env, &admin);
        env.storage()
            .persistent()
            .remove(&DataKey2::CompanyPlatformFee(company.clone()));
        env.events().publish(
            (Symbol::new(&env, "company_platform_fee_removed"),),
            company,
        );
    }

    /// Return the company's base bps override, if any.
    pub fn get_company_platform_fee(env: Env, company: Address) -> Option<u32> {
        env.storage()
            .persistent()
            .get(&DataKey2::CompanyPlatformFee(company))
    }

    // ----------------------------------------------------------
    // ISSUE #540 — MULTI-TREASURY FEE ROUTING
    // ----------------------------------------------------------

    /// Split every collected platform fee across weighted treasuries. Each
    /// entry is `(treasury, weight_bps)`; weights must sum to exactly 10 000.
    /// Rounding dust goes to the first treasury, so the full fee is always
    /// transferred. Replaces any existing list; while a list is set,
    /// `PlatformFee.treasury` receives nothing (unless it is in the list).
    ///
    /// # Panics
    /// - `"EmptyTreasuryList"` — `treasuries` is empty (use
    ///   [`Self::clear_fee_treasuries`] to go back to the single treasury).
    /// - `"TooManyTreasuries"` — more than 10 entries.
    /// - `"InvalidTreasuryWeight"` — a weight is zero.
    /// - `"DuplicateTreasury"` — an address appears twice.
    /// - `"TreasuryWeightsMustSumTo10000"` — weights do not sum to 10 000.
    pub fn set_fee_treasuries(env: Env, admin: Address, treasuries: Vec<(Address, u32)>) {
        Self::assert_not_paused(&env);
        Self::assert_admin(&env, &admin);
        if treasuries.is_empty() {
            panic!("EmptyTreasuryList");
        }
        if treasuries.len() > MAX_FEE_TREASURIES {
            panic!("TooManyTreasuries");
        }
        let mut total: u64 = 0;
        for i in 0..treasuries.len() {
            let (treasury, weight) = treasuries.get(i).unwrap();
            if weight == 0 {
                panic!("InvalidTreasuryWeight");
            }
            for j in 0..i {
                if treasuries.get(j).unwrap().0 == treasury {
                    panic!("DuplicateTreasury");
                }
            }
            total += weight as u64;
        }
        if total != FULL_SPLIT_BPS as u64 {
            panic!("TreasuryWeightsMustSumTo10000");
        }
        env.storage()
            .persistent()
            .set(&DataKey2::FeeTreasuries, &treasuries);
        env.storage()
            .persistent()
            .extend_ttl(&DataKey2::FeeTreasuries, 100_000, 6_300_000);
        env.events()
            .publish((Symbol::new(&env, "fee_treasuries_set"),), treasuries);
    }

    /// Remove the weighted treasury list; fees go to `PlatformFee.treasury`
    /// again.
    pub fn clear_fee_treasuries(env: Env, admin: Address) {
        Self::assert_not_paused(&env);
        Self::assert_admin(&env, &admin);
        env.storage().persistent().remove(&DataKey2::FeeTreasuries);
        env.events()
            .publish((Symbol::new(&env, "fee_treasuries_cleared"),), ());
    }

    /// Return the weighted treasury list, or an empty vector when fees go to
    /// the single `PlatformFee.treasury`.
    pub fn get_fee_treasuries(env: Env) -> Vec<(Address, u32)> {
        env.storage()
            .persistent()
            .get(&DataKey2::FeeTreasuries)
            .unwrap_or_else(|| Vec::new(&env))
    }

    /// Set the weights used by `get_engagement_risk_score` (issue #480).
    pub fn set_risk_score_weights(
        env: Env,
        admin: Address,
        dispute_weight: u32,
        replacement_weight: u32,
        extension_weight: u32,
    ) {
        Self::assert_admin(&env, &admin);
        env.storage().persistent().set(
            &DataKey2::RiskScoreWeights,
            &RiskScoreWeights {
                dispute_weight,
                replacement_weight,
                extension_weight,
            },
        );
        env.events().publish(
            (Symbol::new(&env, "risk_score_weights_set"),),
            (dispute_weight, replacement_weight, extension_weight),
        );
    }

    /// Return the risk score weights as `(dispute, replacement, extension)`.
    /// Defaults to `(DEFAULT_RISK_DISPUTE_WEIGHT, DEFAULT_RISK_REPLACEMENT_WEIGHT,
    /// DEFAULT_RISK_EXTENSION_WEIGHT)`.
    pub fn get_risk_score_weights(env: Env) -> (u32, u32, u32) {
        let w = Self::risk_score_weights_internal(&env);
        (w.dispute_weight, w.replacement_weight, w.extension_weight)
    }

    /// Admin waives the platform fee for a single engagement (issue #335),
    /// zeroing it for every future milestone payout on that engagement
    /// regardless of the contract-wide fee, fee tiers, or referral discount.
    /// Idempotent — waiving an already-waived engagement is a no-op.
    ///
    /// Does not retroactively refund fees already collected before the
    /// waiver was granted.
    ///
    /// # Panics
    /// - `"NoAdmin"` — the admin role has been permanently renounced.
    /// - `"unauthorized"` — caller is not the current admin.
    /// - `"engagement not found"` — no engagement with this ID.
    ///
    /// # Events
    /// Emits `("platform_fee_waived", engagement_id)` with `(admin,)`.
    pub fn waive_platform_fee(env: Env, admin: Address, engagement_id: String) {
        Self::assert_admin(&env, &admin);
        // Confirms the engagement exists before recording the waiver.
        Self::get_engagement_internal(&env, &engagement_id);

        let key = DataKey::FeeWaived(engagement_id.clone());
        env.storage().persistent().set(&key, &true);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);

        env.events().publish(
            (Symbol::new(&env, "platform_fee_waived"), engagement_id),
            (admin,),
        );
    }

    /// Return whether the platform fee has been waived for `engagement_id`
    /// (issue #335).
    pub fn is_fee_waived(env: Env, engagement_id: String) -> bool {
        Self::is_fee_waived_internal(&env, &engagement_id)
    }

    /// Admin adds a referrer address to the recognised referral list (issue #251).
    pub fn add_referrer(env: Env, admin: Address, referrer: Address) {
        Self::assert_not_paused(&env);
        Self::assert_admin(&env, &admin);

        let mut list: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey::Referrers)
            .unwrap_or_else(|| Vec::new(&env));

        // Prevent duplicates.
        for i in 0..list.len() {
            if list.get(i).unwrap() == referrer {
                panic!("referrer already exists");
            }
        }
        list.push_back(referrer.clone());
        env.storage().persistent().set(&DataKey::Referrers, &list);
        env.events()
            .publish((Symbol::new(&env, "referrer_added"),), referrer);
    }

    /// Admin removes a referrer address from the recognised referral list.
    pub fn remove_referrer(env: Env, admin: Address, referrer: Address) {
        Self::assert_not_paused(&env);
        Self::assert_admin(&env, &admin);

        let list: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey::Referrers)
            .unwrap_or_else(|| Vec::new(&env));

        let mut new_list: Vec<Address> = Vec::new(&env);
        let mut found = false;
        for i in 0..list.len() {
            let addr = list.get(i).unwrap();
            if addr == referrer {
                found = true;
            } else {
                new_list.push_back(addr);
            }
        }
        if !found {
            panic!("referrer not found");
        }
        env.storage()
            .persistent()
            .set(&DataKey::Referrers, &new_list);
        env.events()
            .publish((Symbol::new(&env, "referrer_removed"),), referrer);
    }

    /// Return the list of recognised referrer addresses.
    pub fn get_referrers(env: Env) -> Vec<Address> {
        env.storage()
            .persistent()
            .get(&DataKey::Referrers)
            .unwrap_or_else(|| Vec::new(&env))
    }

    /// Admin sets the referral discount in basis points (issue #251).
    /// When a recognised referrer is attached to an engagement, the platform
    /// fee is reduced by this amount (but never below 0).
    /// Maximum 500 bps (same as max platform fee).
    pub fn set_referral_discount_bps(env: Env, admin: Address, bps: u32) {
        Self::assert_not_paused(&env);
        Self::assert_admin(&env, &admin);
        Self::assert_parameter_not_frozen(&env, FN_SET_REFERRAL_DISCOUNT_BPS);
        if bps > MAX_PLATFORM_FEE_BPS {
            panic!("discount too high");
        }
        if Self::defer_if_sensitive(
            &env,
            FN_SET_REFERRAL_DISCOUNT_BPS,
            bps,
            0,
            false,
            None,
            None,
        ) {
            return;
        }
        env.storage()
            .persistent()
            .set(&DataKey::Config(ConfigKey::ReferralDiscountBps), &bps);
        env.events()
            .publish((Symbol::new(&env, "referral_discount_set"),), bps);
    }

    /// Return the current referral discount in basis points (default 0).
    pub fn get_referral_discount_bps(env: Env) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey::Config(ConfigKey::ReferralDiscountBps))
            .unwrap_or(0u32)
    }

    /// Admin sets the share of each collected platform fee, in basis points,
    /// paid to the engagement's referrer instead of the treasury (issue #543).
    /// `0` (the default) sends the whole fee to the treasury.
    ///
    /// The share is only paid while the referrer is still on the recognised
    /// referral list at payout time.
    ///
    /// # Panics
    /// - `"InvalidReferrerFeeShareBps"` — `bps` exceeds 10 000.
    ///
    /// # Events
    /// `("referrer_fee_share_set",)` with `bps`.
    pub fn set_referrer_fee_share_bps(env: Env, admin: Address, bps: u32) {
        Self::assert_not_paused(&env);
        Self::assert_admin(&env, &admin);
        if bps > FULL_SPLIT_BPS {
            panic!("InvalidReferrerFeeShareBps");
        }
        env.storage()
            .persistent()
            .set(&DataKey::Config(ConfigKey::ReferrerFeeShareBps), &bps);
        env.events()
            .publish((Symbol::new(&env, "referrer_fee_share_set"),), bps);
    }

    /// Return the referrer fee share in basis points (default 0).
    pub fn get_referrer_fee_share_bps(env: Env) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey::Config(ConfigKey::ReferrerFeeShareBps))
            .unwrap_or(0u32)
    }

    /// Admin caps the candidate referrer share, in basis points, that an
    /// engagement may grant at creation (issue #752). `0` (the default)
    /// disables candidate referrers.
    ///
    /// # Panics
    /// - `"InvalidCandidateReferralBps"` — `bps` exceeds 10 000.
    ///
    /// # Events
    /// `("max_candidate_referral_set",)` with `bps`.
    pub fn set_max_candidate_referral_bps(env: Env, admin: Address, bps: u32) {
        Self::assert_not_paused(&env);
        Self::assert_admin(&env, &admin);
        if bps > FULL_SPLIT_BPS {
            panic!("InvalidCandidateReferralBps");
        }
        env.storage()
            .persistent()
            .set(&DataKey::Config(ConfigKey::MaxCandidateReferralBps), &bps);
        env.events()
            .publish((Symbol::new(&env, "max_candidate_referral_set"),), bps);
    }

    /// Return the maximum candidate referral share in basis points (default 0).
    pub fn get_max_candidate_referral_bps(env: Env) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey::Config(ConfigKey::MaxCandidateReferralBps))
            .unwrap_or(0u32)
    }

    /// Return the discount, in basis points, currently applied for a given
    /// referrer (issue #312): the admin-configured discount if `referrer` is
    /// on the recognised referral list, or 0 if it is not (or the list is
    /// empty). Companion query to `get_referral_discount_bps`, which returns
    /// the configured rate without regard to any specific referrer.
    pub fn get_referrer_discount_bps(env: Env, referrer: Address) -> u32 {
        if !Self::is_recognised_referrer(&env, &referrer) {
            return 0;
        }
        env.storage()
            .persistent()
            .get(&DataKey::Config(ConfigKey::ReferralDiscountBps))
            .unwrap_or(0u32)
    }

    /// Admin registers a promo code (issue #759) by its `sha256` hash, so the
    /// plaintext code is never stored. `discount_bps` is the platform-fee
    /// discount it grants, `max_uses` caps redemptions and `expiry_ledger` is
    /// the first ledger at which it stops working (`0` never expires).
    /// Codes cannot be re-registered, so a redemption count cannot be reset.
    ///
    /// # Panics
    /// - `"discount too high"` — `discount_bps` exceeds 500.
    /// - `"InvalidPromoMaxUses"` — `max_uses` is 0.
    /// - `"PromoCodeExists"` — `code_hash` is already registered.
    pub fn register_promo_code(
        env: Env,
        admin: Address,
        code_hash: BytesN<32>,
        discount_bps: u32,
        max_uses: u32,
        expiry_ledger: u32,
    ) {
        Self::assert_not_paused(&env);
        Self::assert_admin(&env, &admin);
        if discount_bps > MAX_PLATFORM_FEE_BPS {
            panic!("discount too high");
        }
        if max_uses == 0 {
            panic!("InvalidPromoMaxUses");
        }
        let key = DataKey4::PromoCode(code_hash.clone());
        if env.storage().persistent().has(&key) {
            panic!("PromoCodeExists");
        }
        let promo = PromoCode {
            discount_bps,
            max_uses,
            uses: 0,
            expiry_ledger,
        };
        env.storage().persistent().set(&key, &promo);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
        env.events().publish(
            (Symbol::new(&env, "promo_code_registered"),),
            (code_hash, discount_bps, max_uses, expiry_ledger),
        );
    }

    /// Admin sets the cap, in basis points, on the referral and promo
    /// discounts combined (issue #759). Defaults to 500, the max platform fee.
    ///
    /// # Panics
    /// - `"discount too high"` — `bps` exceeds 500.
    pub fn set_max_stacked_discount_bps(env: Env, admin: Address, bps: u32) {
        Self::assert_not_paused(&env);
        Self::assert_admin(&env, &admin);
        if bps > MAX_PLATFORM_FEE_BPS {
            panic!("discount too high");
        }
        env.storage()
            .persistent()
            .set(&DataKey4::MaxStackedDiscountBps, &bps);
        env.events()
            .publish((Symbol::new(&env, "max_stacked_discount_set"),), bps);
    }

    /// Return the cap on referral and promo discounts combined, in basis points.
    pub fn get_max_stacked_discount_bps(env: Env) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey4::MaxStackedDiscountBps)
            .unwrap_or(DEFAULT_MAX_STACKED_DISCOUNT_BPS)
    }

    /// Admin schedules a time-boxed platform-fee promotion (issue #758). During
    /// `[start_ledger, end_ledger)` every payout uses `min(effective_bps, bps)`,
    /// so `get_fee_quote` reflects it too. Fee-tier snapshots are not changed.
    ///
    /// Only one promotion may exist at a time: a new one can be scheduled only
    /// once the previous one has ended (or was never set).
    ///
    /// # Panics
    /// - `"FeeTooHigh"` — `bps` exceeds 500.
    /// - `"InvalidFeePromotionWindow"` — `start_ledger` is not before
    ///   `end_ledger`, or `end_ledger` is not after the current ledger.
    /// - `"FeePromotionActive"` — a previous promotion has not yet ended.
    ///
    /// Emits `("fee_promotion_set",)` with `(bps, start_ledger, end_ledger)`.
    pub fn set_fee_promotion(
        env: Env,
        admin: Address,
        bps: u32,
        start_ledger: u32,
        end_ledger: u32,
    ) {
        Self::assert_not_paused(&env);
        Self::assert_admin(&env, &admin);
        if bps > MAX_PLATFORM_FEE_BPS {
            panic!("FeeTooHigh");
        }
        let current_ledger = env.ledger().sequence();
        if start_ledger >= end_ledger || end_ledger <= current_ledger {
            panic!("InvalidFeePromotionWindow");
        }
        if let Some(existing) = env
            .storage()
            .persistent()
            .get::<DataKey4, FeePromotion>(&DataKey4::FeePromotion)
        {
            if current_ledger < existing.end_ledger {
                panic!("FeePromotionActive");
            }
        }
        let promo = FeePromotion {
            bps,
            start_ledger,
            end_ledger,
        };
        env.storage()
            .persistent()
            .set(&DataKey4::FeePromotion, &promo);
        env.storage()
            .persistent()
            .extend_ttl(&DataKey4::FeePromotion, 100_000, 6_300_000);
        env.events().publish(
            (Symbol::new(&env, "fee_promotion_set"),),
            (bps, start_ledger, end_ledger),
        );
    }

    /// Return the most recently scheduled fee promotion as
    /// `(bps, start_ledger, end_ledger)`, or `None` if none was ever set.
    pub fn get_fee_promotion(env: Env) -> Option<(u32, u32, u32)> {
        env.storage()
            .persistent()
            .get::<DataKey4, FeePromotion>(&DataKey4::FeePromotion)
            .map(|p| (p.bps, p.start_ledger, p.end_ledger))
    }

    /// Admin sets fee tiers that scale the platform fee down for larger
    /// engagements (issue #250). Each tier specifies a `threshold`
    /// (minimum `total_amount`) and the `bps` rate that applies. Tiers
    /// must be sorted by ascending threshold, each `bps` must be ≤ the
    /// base platform fee, and at most 10 tiers are allowed.
    ///
    /// At fee-calculation time the contract walks the tiers from highest
    /// threshold to lowest and uses the first matching tier's `bps`.
    /// If no tier matches, the base `platform_fee.bps` applies.
    ///
    /// Pass an empty vector to clear all tiers (flat fee for every size).
    pub fn set_fee_tiers(env: Env, admin: Address, tiers: Vec<FeeTier>) {
        Self::assert_not_paused(&env);
        Self::assert_admin(&env, &admin);

        if tiers.len() > 10 {
            panic!("too many fee tiers");
        }

        let base_bps = Self::get_platform_fee_internal(&env).bps;
        for i in 0..tiers.len() {
            let t = tiers.get(i).unwrap();
            if t.bps > base_bps {
                panic!("tier bps exceeds base platform fee");
            }
            if t.threshold <= 0 {
                panic!("tier threshold must be positive");
            }
            if i > 0 {
                let prev = tiers.get(i - 1).unwrap();
                if t.threshold <= prev.threshold {
                    panic!("tiers must be sorted by ascending threshold");
                }
            }
        }

        env.storage().persistent().set(&DataKey::FeeTiers, &tiers);
        env.events()
            .publish((Symbol::new(&env, "fee_tiers_set"),), tiers.len());
    }

    /// Return the current fee tiers. Empty vector means no tiering (flat fee).
    pub fn get_fee_tiers(env: Env) -> Vec<FeeTier> {
        env.storage()
            .persistent()
            .get(&DataKey::FeeTiers)
            .unwrap_or_else(|| Vec::new(&env))
    }

    /// Return the platform-fee bps snapshotted for an engagement created with
    /// `snapshot_fee_tier` (issue #505), or `None` if it tracks the live fee
    /// tiers. The snapshot is the base rate as tiered at creation, before any
    /// referral discount or fee waiver, and is not re-resolved when
    /// `top_up_escrow` grows `total_amount`.
    pub fn get_fee_tier_snapshot(env: Env, engagement_id: String) -> Option<u32> {
        env.storage()
            .persistent()
            .get(&DataKey2::FeeTierSnapshot(engagement_id))
    }

    /// Admin removes a single fee tier by its `threshold` without replacing
    /// the whole list. Panics if no tier with the given threshold exists.
    /// Remaining tiers keep their relative order; the invariant that thresholds
    /// are strictly ascending is preserved automatically.
    pub fn remove_fee_tier(env: Env, admin: Address, threshold: i128) {
        Self::assert_not_paused(&env);
        Self::assert_admin(&env, &admin);

        let tiers: Vec<FeeTier> = env
            .storage()
            .persistent()
            .get(&DataKey::FeeTiers)
            .unwrap_or_else(|| Vec::new(&env));

        let pos = tiers.iter().position(|t| t.threshold == threshold);
        match pos {
            Some(index) => {
                let mut new_tiers = Vec::new(&env);
                for (i, tier) in tiers.iter().enumerate() {
                    if i != index {
                        new_tiers.push_back(tier.clone());
                    }
                }
                env.storage()
                    .persistent()
                    .set(&DataKey::FeeTiers, &new_tiers);
                env.events()
                    .publish((Symbol::new(&env, "fee_tier_removed"),), threshold);
            }
            None => panic!("fee tier not found"),
        }
    }

    /// Admin sets the contract version string (issue #16).
    /// `version` must be ≤ 32 characters.
    /// Panics with "VersionTooLong" if version exceeds 32 chars.
    /// Panics with "unauthorized" if caller is not admin.
    pub fn set_version(env: Env, admin: Address, version: String) {
        Self::assert_storage_schema_current(&env);
        Self::assert_admin(&env, &admin);

        if version.len() > MAX_VERSION_LENGTH {
            panic!("VersionTooLong");
        }

        env.storage().persistent().set(&DataKey::Version, &version);
        env.events()
            .publish((Symbol::new(&env, "version_set"),), version);
    }

    /// Admin sets the minimum engagement amount, in the raw smallest unit of
    /// whichever token a given `create_engagement` call uses (issue #17). This
    /// single global floor applies to every allowlisted token regardless of its
    /// `decimals()` — the contract is token-decimals-agnostic (see issue #175).
    /// If the allowlist mixes tokens of very different precision (e.g. a
    /// 7-decimal token alongside an 18-decimal token), the admin is responsible
    /// for picking a value that is a sane floor for all of them, or for keeping
    /// the allowlist restricted to tokens of comparable precision.
    /// Panics with "unauthorized" if caller is not admin.
    pub fn set_min_amount(env: Env, admin: Address, amount: i128) {
        Self::assert_admin(&env, &admin);
        Self::assert_parameter_not_frozen(&env, FN_SET_MIN_AMOUNT);

        if Self::defer_if_sensitive(&env, FN_SET_MIN_AMOUNT, 0, amount, false, None, None) {
            return;
        }

        env.storage()
            .persistent()
            .set(&DataKey::Config(ConfigKey::MinEngagementAmount), &amount);
        env.events()
            .publish((Symbol::new(&env, "min_amount_set"),), amount);
    }

    /// Admin sets the minimum quorum-to-panel-size ratio, in basis points,
    /// that `create_engagement` enforces (issue #502). A panel of total
    /// weight `N` (arbiter count when unweighted) must then use a quorum of
    /// at least `ceil(N * bps / 10_000)`, so a large panel cannot be reduced
    /// to a single rubber-stamp arbiter. `0` (the default) disables the
    /// check. Only affects engagements created after the change.
    ///
    /// # Panics
    /// - `"unauthorized"` — caller is not the admin.
    /// - `"InvalidQuorumRatio"` — `bps` exceeds 10 000.
    pub fn set_min_quorum_ratio_bps(env: Env, admin: Address, bps: u32) {
        Self::assert_admin(&env, &admin);
        if bps > MAX_MIN_QUORUM_RATIO_BPS {
            panic!("InvalidQuorumRatio");
        }
        env.storage()
            .persistent()
            .set(&DataKey::Config(ConfigKey::MinQuorumRatioBps), &bps);
        env.events()
            .publish((Symbol::new(&env, "min_quorum_ratio_set"),), bps);
    }

    /// Return the minimum quorum-to-panel-size ratio in basis points
    /// (issue #502). `0` means no minimum.
    pub fn get_min_quorum_ratio_bps(env: Env) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey::Config(ConfigKey::MinQuorumRatioBps))
            .unwrap_or(0u32)
    }

    /// Admin sets a per-token minimum engagement amount override, in that
    /// token's own smallest unit (issue #366). Takes precedence over the
    /// admin-wide `MinEngagementAmount` for `token` specifically, so an
    /// allowlist mixing tokens of different `decimals()` can give each one a
    /// sane floor instead of sharing one global value (see the gap noted on
    /// `add_allowed_token`, issue #175). Panics with "unauthorized" if caller
    /// is not admin, or `"InvalidMinAmount"` if `amount` is not positive.
    pub fn set_token_min_amount(env: Env, admin: Address, token: Address, amount: i128) {
        Self::assert_admin(&env, &admin);
        if amount <= 0 {
            panic!("InvalidMinAmount");
        }

        let mut overrides: Map<Address, i128> = env
            .storage()
            .persistent()
            .get(&DataKey::Config(ConfigKey::TokenMinAmounts))
            .unwrap_or_else(|| Map::new(&env));
        overrides.set(token.clone(), amount);
        env.storage()
            .persistent()
            .set(&DataKey::Config(ConfigKey::TokenMinAmounts), &overrides);
        env.events().publish(
            (Symbol::new(&env, "token_min_amount_set"),),
            (token, amount),
        );
    }

    /// Admin removes a token's minimum-amount override (issue #366), so it
    /// falls back to the admin-wide `MinEngagementAmount`. No-op if `token`
    /// had no override set.
    pub fn remove_token_min_amount(env: Env, admin: Address, token: Address) {
        Self::assert_admin(&env, &admin);

        let mut overrides: Map<Address, i128> = env
            .storage()
            .persistent()
            .get(&DataKey::Config(ConfigKey::TokenMinAmounts))
            .unwrap_or_else(|| Map::new(&env));
        overrides.remove(token.clone());
        env.storage()
            .persistent()
            .set(&DataKey::Config(ConfigKey::TokenMinAmounts), &overrides);
        env.events()
            .publish((Symbol::new(&env, "token_min_amount_removed"),), token);
    }

    // ----------------------------------------------------------
    // ISSUE #680 — MAXIMUM ENGAGEMENT AMOUNT
    // ----------------------------------------------------------

    /// Admin sets the maximum engagement amount, in the raw smallest unit of
    /// whichever token a given `create_engagement` call uses (issue #680).
    /// `0` disables the cap (unlimited). The maximum must be greater than or
    /// equal to the effective minimum when set.
    ///
    /// # Panics
    /// - `"unauthorized"` — caller is not the admin.
    /// - `"InvalidMaxAmount"` — `amount` is below the effective minimum.
    pub fn set_max_amount(env: Env, admin: Address, amount: i128) {
        Self::assert_admin(&env, &admin);

        if amount > 0 && amount < Self::get_min_amount(env.clone()) {
            panic!("InvalidMaxAmount");
        }

        env.storage()
            .persistent()
            .set(&DataKey::Config(ConfigKey::MaxEngagementAmount), &amount);
        env.events()
            .publish((Symbol::new(&env, "max_amount_set"),), amount);
    }

    /// Admin sets a per-token maximum engagement amount override (issue #680).
    /// Takes precedence over the admin-wide `MaxEngagementAmount` for `token`
    /// specifically; the getter returns `None` when no override is set, in
    /// which case the admin-wide value applies.
    ///
    /// # Panics
    /// - `"unauthorized"` — caller is not the admin.
    /// - `"InvalidMaxAmount"` — `amount` is not positive or is below the
    ///   token's effective minimum.
    pub fn set_token_max_amount(env: Env, admin: Address, token: Address, amount: i128) {
        Self::assert_admin(&env, &admin);
        if amount <= 0 {
            panic!("InvalidMaxAmount");
        }
        if amount < Self::get_effective_min_amount(env.clone(), token.clone()) {
            panic!("InvalidMaxAmount");
        }

        let mut overrides: Map<Address, i128> = env
            .storage()
            .persistent()
            .get(&DataKey::Config(ConfigKey::TokenMaxAmounts))
            .unwrap_or_else(|| Map::new(&env));
        overrides.set(token.clone(), amount);
        env.storage()
            .persistent()
            .set(&DataKey::Config(ConfigKey::TokenMaxAmounts), &overrides);
        env.events().publish(
            (Symbol::new(&env, "token_max_amount_set"),),
            (token, amount),
        );
    }

    /// Admin removes a token's maximum-amount override (issue #680), so it
    /// falls back to the admin-wide `MaxEngagementAmount`. No-op if the token
    /// had no override set.
    pub fn remove_token_max_amount(env: Env, admin: Address, token: Address) {
        Self::assert_admin(&env, &admin);

        let mut overrides: Map<Address, i128> = env
            .storage()
            .persistent()
            .get(&DataKey::Config(ConfigKey::TokenMaxAmounts))
            .unwrap_or_else(|| Map::new(&env));
        overrides.remove(token.clone());
        env.storage()
            .persistent()
            .set(&DataKey::Config(ConfigKey::TokenMaxAmounts), &overrides);
        env.events()
            .publish((Symbol::new(&env, "token_max_amount_removed"),), token);
    }

    // ----------------------------------------------------------
    // ISSUE #679 — PER-TOKEN TVL CAP
    // ----------------------------------------------------------

    /// Admin sets a per-token TVL cap in stroops (issue #679). Funding
    /// operations that would push `get_token_tvl(token)` above the cap panic.
    /// No cap means unlimited (the entry is simply absent).
    ///
    /// # Panics
    /// - `"unauthorized"` — caller is not the admin.
    /// - `"InvalidTvlCap"` — `cap` is not positive.
    pub fn set_token_tvl_cap(env: Env, admin: Address, token: Address, cap: i128) {
        Self::assert_admin(&env, &admin);
        if cap <= 0 {
            panic!("InvalidTvlCap");
        }

        let mut caps: Map<Address, i128> = env
            .storage()
            .persistent()
            .get(&DataKey::Config(ConfigKey::TokenTvlCaps))
            .unwrap_or_else(|| Map::new(&env));
        caps.set(token.clone(), cap);
        env.storage()
            .persistent()
            .set(&DataKey::Config(ConfigKey::TokenTvlCaps), &caps);
        env.events()
            .publish((Symbol::new(&env, "token_tvl_cap_set"),), (token, cap));
    }

    // ----------------------------------------------------------
    // ISSUE #690 — PER-TOKEN OUTFLOW CIRCUIT BREAKER
    // ----------------------------------------------------------

    /// Admin configures the per-token maximum outflow limit in stroops
    /// (issue #690). The limit is enforced over a rolling ledger window; once
    /// hit, further transfers out of escrow panic with reason
    /// `CircuitBreaker` and the token auto-pauses. Because the limit can only
    /// be raised by a co-signed config change, callers defer to the
    /// proposal/accept flow when the setter is cosigner-gated.
    ///
    /// # Panics
    /// - `"unauthorized"` — caller is not the admin.
    /// - `"InvalidOutflowLimit"` — `limit` is not positive.
    pub fn set_token_outflow_limit(env: Env, admin: Address, token: Address, limit: i128) {
        Self::assert_admin(&env, &admin);
        Self::assert_parameter_not_frozen(&env, FN_SET_TOKEN_OUTFLOW_LIMIT);
        if limit <= 0 {
            panic!("InvalidOutflowLimit");
        }

        if Self::defer_if_sensitive_with(
            &env,
            FN_SET_TOKEN_OUTFLOW_LIMIT,
            0,
            limit,
            false,
            Some(token.clone()),
            None,
            None,
        ) {
            return;
        }

        let mut limits: Map<Address, i128> = env
            .storage()
            .persistent()
            .get(&DataKey::Config(ConfigKey::TokenOutflowLimits))
            .unwrap_or_else(|| Map::new(&env));
        limits.set(token.clone(), limit);
        env.storage()
            .persistent()
            .set(&DataKey::Config(ConfigKey::TokenOutflowLimits), &limits);
        env.events().publish(
            (Symbol::new(&env, "token_outflow_limit_set"),),
            (token, limit),
        );
    }

    // ----------------------------------------------------------
    // ISSUE #681 — TOKEN DELISTING WITH GRACE PERIOD
    // ----------------------------------------------------------

    /// Deprecate a token from the allowlist with a grace period (issue #681):
    /// new engagements are blocked immediately and top-ups against existing
    /// engagements are blocked after the `sunset_ledger`. Existing engagements
    /// continue to settle normally.
    ///
    /// # Panics
    /// - `"unauthorized"` — caller is not the admin.
    pub fn deprecate_token(env: Env, admin: Address, token: Address, sunset_ledger: u32) {
        Self::assert_admin(&env, &admin);

        Self::set_token_status_internal(&env, &token, &TokenStatus::Deprecated(sunset_ledger));
        env.events().publish(
            (Symbol::new(&env, "token_deprecated"),),
            (token, sunset_ledger),
        );
    }

    /// Pause state-changing contract operations.
    /// Can be called by the dedicated pauser role or main admin.
    pub fn pause(env: Env, caller: Address) {
        Self::assert_pauser(&env, &caller);
        env.storage().persistent().set(&DataKey::Paused, &true);
        env.events().publish((Symbol::new(&env, "paused"),), caller);
    }

    /// Resume state-changing contract operations.
    /// Can be called by the dedicated pauser role or main admin.
    pub fn unpause(env: Env, caller: Address) {
        Self::assert_pauser(&env, &caller);
        env.storage().persistent().set(&DataKey::Paused, &false);
        env.events()
            .publish((Symbol::new(&env, "unpaused"),), caller);
    }

    /// Return true if the contract is currently paused.
    pub fn is_paused(env: Env) -> bool {
        Self::is_paused_internal(&env)
    }

    // ----------------------------------------------------------
    // ISSUE #589 — PER-FUNCTION PAUSE
    // ----------------------------------------------------------

    /// Pause or unpause a single state-changing entry point identified by
    /// `fn_id` (same `u32` id scheme as the sensitive setters, e.g.
    /// `FN_CREATE_ENGAGEMENT`), without halting the rest of the contract.
    /// Each guarded entry point checks its id in addition to the global and
    /// per-engagement pauses; read-only queries are never pausable. The
    /// global pause still overrides everything.
    ///
    /// # Events
    /// `("function_pause_set",)` with `(fn_id, paused)`.
    pub fn set_function_paused(env: Env, admin: Address, fn_id: u32, paused: bool) {
        Self::assert_admin(&env, &admin);
        let key = DataKey::Config(ConfigKey::FunctionPaused(fn_id));
        if paused {
            env.storage().persistent().set(&key, &true);
            env.storage()
                .persistent()
                .extend_ttl(&key, 100_000, 6_300_000);
        } else {
            env.storage().persistent().remove(&key);
        }
        env.events()
            .publish((Symbol::new(&env, "function_pause_set"),), (fn_id, paused));
    }

    /// Return `true` if the entry point `fn_id` is currently paused.
    pub fn is_function_paused(env: Env, fn_id: u32) -> bool {
        Self::is_function_paused_internal(&env, fn_id)
    }

    // ----------------------------------------------------------
    // ISSUE #239 — PER-ENGAGEMENT PAUSE (QUARANTINE)
    // ----------------------------------------------------------

    /// Quarantine a single engagement, blocking its state-changing operations
    /// without halting the rest of the contract (issue #239).
    ///
    /// # Caller
    /// `admin` — must be the current contract admin.
    ///
    /// # Scope
    /// While quarantined, every engagement-lifecycle call for this ID is
    /// rejected with `"EngagementPaused"`: milestone unlock / proof submission /
    /// confirmation (including batch and force-confirm), disputes and arbiter
    /// voting, escalation, replacements, amendments, milestone extensions,
    /// role transfers, escrow top-ups, early exit, cancellation, and expiry.
    ///
    /// Deliberately still permitted:
    /// - **Read-only queries** — quarantine must not blind indexers or the
    ///   parties to the engagement's state.
    /// - **`admin_replace_arbiter`** — quarantine is frequently *because* the
    ///   arbiter panel is the problem; the admin keeps the tool to fix it.
    /// - **`pause_engagement` / `unpause_engagement`** themselves, so the admin
    ///   can always lift the freeze.
    ///
    /// This is orthogonal to the global [`Self::pause`]: an engagement can be
    /// quarantined while the contract runs normally, and unpausing the contract
    /// does not lift a per-engagement quarantine. Both guards must pass for a
    /// call to proceed.
    ///
    /// Pausing an already-paused engagement is a no-op that still emits the
    /// event, so the admin can re-assert quarantine idempotently.
    ///
    /// Re-pausing an already-paused engagement overwrites the stored reason
    /// with the new one.
    ///
    /// # Panics
    /// - `"unauthorized"` — caller is not the contract admin.
    /// - `"engagement not found"` — no engagement exists with this ID.
    /// - `"EmptyPauseReason"` — `reason` is an empty string.
    /// - `"PauseReasonTooLong"` — `reason` exceeds `MAX_PAUSE_REASON_LEN` characters.
    ///
    /// # Events
    /// Emits `("engagement_paused", engagement_id)` with the acting admin
    /// and the reason.
    pub fn pause_engagement(env: Env, caller: Address, engagement_id: String, reason: String) {
        Self::assert_pauser(&env, &caller);

        // Reject unknown IDs so a typo cannot silently create a quarantine
        // record that later blocks a legitimately created engagement.
        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        Self::pause_retainer_clocks(&env, &engagement);

        if reason.is_empty() {
            panic!("EmptyPauseReason");
        }
        if reason.len() > MAX_PAUSE_REASON_LEN {
            panic!("PauseReasonTooLong");
        }

        env.storage()
            .persistent()
            .set(&DataKey::EngagementPaused(engagement_id.clone()), &true);
        env.storage().persistent().extend_ttl(
            &DataKey::EngagementPaused(engagement_id.clone()),
            100_000,
            6_300_000,
        );

        env.storage().persistent().set(
            &DataKey::EngagementPauseReason(engagement_id.clone()),
            &reason,
        );
        env.storage().persistent().extend_ttl(
            &DataKey::EngagementPauseReason(engagement_id.clone()),
            100_000,
            6_300_000,
        );

        // Issue #590: (re-)pausing starts the escape-hatch quarantine timer.
        let started_at_key = DataKey::Config(ConfigKey::QuarantineStartedAt(engagement_id.clone()));
        env.storage()
            .persistent()
            .set(&started_at_key, &env.ledger().sequence());
        env.storage()
            .persistent()
            .extend_ttl(&started_at_key, 100_000, 6_300_000);

        env.events().publish(
            (
                Symbol::new(&env, "engagement_paused"),
                engagement_id.clone(),
            ),
            (caller, reason),
        );
    }

    /// Lift the quarantine on a single engagement (issue #239), returning it to
    /// normal operation. Unpausing an engagement that is not paused is a no-op
    /// that still emits the event.
    ///
    /// Note this has no bearing on the global pause — if the contract itself is
    /// paused, the engagement stays blocked by `"ContractPaused"`.
    ///
    /// # Panics
    /// - `"unauthorized"` — caller is not the contract admin or pauser.
    /// - `"engagement not found"` — no engagement exists with this ID.
    ///
    /// # Events
    /// Emits `("engagement_unpaused", engagement_id)` with the acting caller.
    pub fn unpause_engagement(env: Env, caller: Address, engagement_id: String) {
        Self::assert_pauser(&env, &caller);

        let engagement = Self::get_engagement_internal(&env, &engagement_id);

        env.storage()
            .persistent()
            .remove(&DataKey::EngagementPaused(engagement_id.clone()));
        Self::unpause_retainer_clocks(&env, engagement);

        // Issue #590: unpausing resets the escape-hatch timer.
        env.storage()
            .persistent()
            .remove(&DataKey::Config(ConfigKey::QuarantineStartedAt(
                engagement_id.clone(),
            )));

        env.events().publish(
            (
                Symbol::new(&env, "engagement_unpaused"),
                engagement_id.clone(),
            ),
            caller,
        );
    }

    // ----------------------------------------------------------
    // ISSUE #590 — PAUSED-ENGAGEMENT ESCAPE HATCH
    // ----------------------------------------------------------

    /// Admin sets the quarantine escape delay in ledgers (e.g. ~180 days of
    /// ledgers). After an engagement has been continuously paused longer than
    /// this, either party may call `emergency_exit`. `0` (the default)
    /// disables the escape hatch.
    ///
    /// # Events
    /// `("pause_escape_ledgers_set",)` with `ledgers`.
    pub fn set_pause_escape_ledgers(env: Env, admin: Address, ledgers: u32) {
        Self::assert_admin(&env, &admin);
        env.storage()
            .persistent()
            .set(&DataKey::Config(ConfigKey::PauseEscapeDelay), &ledgers);
        env.events()
            .publish((Symbol::new(&env, "pause_escape_ledgers_set"),), ledgers);
    }

    /// Return the quarantine escape delay in ledgers (`0` when disabled).
    pub fn get_pause_escape_ledgers(env: Env) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey::Config(ConfigKey::PauseEscapeDelay))
            .unwrap_or(0u32)
    }

    /// Refund path for an engagement frozen by `pause_engagement` when the
    /// admin key is lost. Either the company or the recruiter (or their
    /// co-signers) may call once the engagement has been continuously paused
    /// longer than `get_pause_escape_ledgers`. Refunds all unreleased escrow
    /// to the company, clears the quarantine markers and sets status
    /// `Cancelled`.
    ///
    /// # Panics
    /// - `"ContractPaused"` — the global pause is active.
    /// - `"engagement is not active"` — the engagement is not `Active`.
    /// - `"unauthorized"` — caller is neither party (nor a co-signer).
    /// - `"EngagementNotPaused"` — the engagement is not quarantined.
    /// - `"EscapeDisabled"` — no escape delay is configured.
    /// - `"EscapeNotReady"` — the quarantine has not lasted long enough.
    ///
    /// # Events
    /// `("emergency_exit", engagement_id)` with the caller, plus the
    /// `Active → Cancelled` status-change event.
    pub fn emergency_exit(env: Env, caller: Address, engagement_id: String) {
        // Not available while the global pause is active.
        Self::assert_not_paused(&env);
        caller.require_auth();

        let mut engagement = Self::get_engagement_internal(&env, &engagement_id);

        if engagement.status != EngagementStatus::Active {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }

        if !Self::is_authorized_company(&env, &caller, &engagement.company)
            && !Self::is_authorized_recruiter(&env, &caller, &engagement.recruiter)
        {
            panic!("{}", ERR_UNAUTHORIZED);
        }

        if !Self::is_engagement_paused_internal(&env, &engagement_id) {
            panic!("EngagementNotPaused");
        }
        let escape = Self::get_pause_escape_ledgers(env.clone());
        if escape == 0 {
            panic!("EscapeDisabled");
        }
        let started_at_key = DataKey::Config(ConfigKey::QuarantineStartedAt(engagement_id.clone()));
        let paused_at: u32 = env
            .storage()
            .persistent()
            .get(&started_at_key)
            .unwrap_or_else(|| panic!("EngagementNotPaused"));
        if env.ledger().sequence() < paused_at.saturating_add(escape) {
            panic!("EscapeNotReady");
        }

        // Issue #755: an offer still awaiting its `fund_on_accept` escrow has
        // nothing to refund.
        let refund = if Self::is_pending_funding(&env, &engagement_id) {
            0
        } else {
            engagement.total_amount - engagement.released_amount
        };
        // Issue #472: pool-funded engagements refund to the pool by default.
        Self::refund_company_escrow(&env, &engagement, &engagement_id, refund);

        let old_engagement_status = engagement.status.clone();
        engagement.status = EngagementStatus::Cancelled;
        Self::clear_candidate_ownership(&env, &engagement);
        engagement.last_activity_ledger = env.ledger().sequence();

        env.storage()
            .persistent()
            .set(&DataKey::Engagement(engagement_id.clone()), &engagement);
        Self::bump_engagement_ttl(&env, &engagement_id);
        Self::emit_engagement_status_changed(
            &env,
            &engagement_id,
            old_engagement_status,
            engagement.status.clone(),
            Some(caller.clone()),
        );

        Self::decrement_company_active_count(&env, &engagement.company);
        Self::settle_bonds(&env, &engagement);
        Self::release_exclusive_mandate(&env, &engagement, &engagement_id);

        env.storage()
            .persistent()
            .remove(&DataKey::EngagementPaused(engagement_id.clone()));
        env.storage().persistent().remove(&started_at_key);

        env.events().publish(
            (Symbol::new(&env, "emergency_exit"), engagement_id.clone()),
            caller,
        );
    }

    /// Return `true` if this specific engagement is quarantined (issue #239).
    ///
    /// Independent of [`Self::is_paused`] — check both to know whether a
    /// state-changing call will be accepted. Read-only and permissionless;
    /// unknown engagement IDs return `false` rather than panicking, so callers
    /// can probe without a prior existence check.
    pub fn is_engagement_paused(env: Env, engagement_id: String) -> bool {
        Self::is_engagement_paused_internal(&env, &engagement_id)
    }

    // ----------------------------------------------------------
    // ISSUE #492 — MILESTONE COMPLIANCE HOLD
    // ----------------------------------------------------------

    /// Freeze a single milestone pending an off-chain compliance or legal
    /// review, leaving the rest of the engagement fully operational.
    ///
    /// # Caller
    /// `admin` — must be the current contract admin.
    ///
    /// # Scope
    /// While held, every call that acts on *this* milestone is rejected with
    /// `"MilestoneOnHold"`: unlock, proof submission, confirmation (including
    /// batch — the whole batch is rejected if any listed index is held — and
    /// force-confirm), no-show triggering, streamed-payout claims, raising a
    /// dispute, arbiter voting / split voting / recusal, escalation, and
    /// super-arbiter or timeout resolution. Sibling milestones are unaffected.
    ///
    /// Engagement-wide operations (cancellation, expiry, top-ups, transfers,
    /// amendments, replacement requests) are not milestone-targeted and are
    /// not blocked; use [`Self::pause_engagement`] to freeze the whole engagement.
    ///
    /// Orthogonal to both [`Self::pause`] and [`Self::pause_engagement`], the
    /// same way those two are orthogonal to each other: all three guards are
    /// checked independently (global → engagement → milestone), and lifting
    /// one never lifts another.
    ///
    /// Holding an already-held milestone overwrites the stored reason and
    /// re-emits the event, so the admin can re-assert a hold idempotently.
    ///
    /// # Panics
    /// - `"unauthorized"` — caller is not the contract admin.
    /// - `"engagement not found"` — no engagement exists with this ID.
    /// - `"invalid milestone index"` — `milestone_index` is out of range.
    /// - `"EmptyHoldReason"` — `reason` is an empty string.
    /// - `"HoldReasonTooLong"` — `reason` exceeds `MAX_HOLD_REASON_LEN` characters.
    ///
    /// # Events
    /// Emits `("milestone_held", engagement_id)` with
    /// `(milestone_index, admin, reason)`.
    pub fn hold_milestone(
        env: Env,
        admin: Address,
        engagement_id: String,
        milestone_index: u32,
        reason: String,
    ) {
        Self::assert_admin(&env, &admin);

        // Reject unknown IDs / indices so a typo cannot leave a stray hold
        // record that later blocks a legitimately created milestone.
        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        let _ = Self::get_milestone_or_panic(&engagement, milestone_index);

        if reason.is_empty() {
            panic!("EmptyHoldReason");
        }
        if reason.len() > MAX_HOLD_REASON_LEN {
            panic!("HoldReasonTooLong");
        }

        let key = DataKey2::MilestoneHold(engagement_id.clone(), milestone_index);
        env.storage().persistent().set(&key, &reason);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);

        env.events().publish(
            (Symbol::new(&env, "milestone_held"), engagement_id),
            (milestone_index, admin, reason),
        );
    }

    /// Lift the compliance hold on a single milestone (issue #492), restoring
    /// normal operation for it. Releasing a milestone that is not held is a
    /// no-op that still emits the event. Has no bearing on the global or
    /// per-engagement pause.
    ///
    /// # Panics
    /// - `"unauthorized"` — caller is not the contract admin.
    /// - `"engagement not found"` — no engagement exists with this ID.
    /// - `"invalid milestone index"` — `milestone_index` is out of range.
    ///
    /// # Events
    /// Emits `("milestone_hold_released", engagement_id)` with
    /// `(milestone_index, admin)`.
    pub fn release_milestone_hold(
        env: Env,
        admin: Address,
        engagement_id: String,
        milestone_index: u32,
    ) {
        Self::assert_admin(&env, &admin);

        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        let _ = Self::get_milestone_or_panic(&engagement, milestone_index);

        env.storage().persistent().remove(&DataKey2::MilestoneHold(
            engagement_id.clone(),
            milestone_index,
        ));

        env.events().publish(
            (Symbol::new(&env, "milestone_hold_released"), engagement_id),
            (milestone_index, admin),
        );
    }

    /// Return `true` if this milestone is under a compliance hold (issue #492).
    pub fn is_milestone_on_hold(env: Env, engagement_id: String, milestone_index: u32) -> bool {
        Self::is_milestone_on_hold_internal(&env, &engagement_id, milestone_index)
    }

    /// Return the reason recorded by `hold_milestone`, or `None` if the
    /// milestone is not currently held (issue #492).
    pub fn get_milestone_hold_reason(
        env: Env,
        engagement_id: String,
        milestone_index: u32,
    ) -> Option<String> {
        env.storage()
            .persistent()
            .get(&DataKey2::MilestoneHold(engagement_id, milestone_index))
    }

    /// Nominate a new admin. The nominee must call `claim_admin` to complete rotation.
    pub fn nominate_admin(env: Env, current_admin: Address, new_admin: Address) {
        Self::assert_not_paused(&env);
        Self::assert_admin(&env, &current_admin);

        env.storage()
            .persistent()
            .set(&DataKey::PendingAdmin, &new_admin);
        env.events()
            .publish((Symbol::new(&env, "admin_nominated"),), new_admin);
    }

    /// Claim admin rights after being nominated by the current admin.
    pub fn claim_admin(env: Env, nominee: Address) {
        Self::assert_not_paused(&env);
        nominee.require_auth();

        let pending: Address = env
            .storage()
            .persistent()
            .get(&DataKey::PendingAdmin)
            .unwrap_or_else(|| panic!("no pending admin nomination"));

        if nominee != pending {
            panic!("{}", ERR_UNAUTHORIZED);
        }

        env.storage().instance().set(&DataKey::Admin, &nominee);
        env.storage().persistent().remove(&DataKey::PendingAdmin);
        env.events()
            .publish((Symbol::new(&env, "admin_claimed"),), nominee);
    }

    /// Return the pending admin nominee, if one exists.
    pub fn get_pending_admin(env: Env) -> Option<Address> {
        env.storage().persistent().get(&DataKey::PendingAdmin)
    }

    /// Return the current contract admin.
    pub fn get_admin(env: Env) -> Address {
        Self::get_admin_internal(&env)
    }

    // ----------------------------------------------------------
    // ADMIN CONFIG
    // ----------------------------------------------------------

    /// Set the minimum ledger gap between successive proof submissions on the
    /// same milestone. Only callable by the admin set during `init`.
    pub fn set_proof_cooldown(env: Env, admin: Address, ledgers: u32) {
        admin.require_auth();
        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .unwrap_or_else(|| panic!("contract not initialised"));
        if admin != stored_admin {
            panic!("{}", ERR_UNAUTHORIZED);
        }
        env.storage()
            .instance()
            .set(&DataKey::Config(ConfigKey::ProofCooldown), &ledgers);
    }

    pub(crate) fn get_proof_cooldown(env: &Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::ProofCooldown))
            .unwrap_or(DEFAULT_PROOF_COOLDOWN)
    }

    // ----------------------------------------------------------
    // ISSUE #258 — RESERVED ESCROW CALLBACK CHECKPOINT
    // ----------------------------------------------------------

    // ----------------------------------------------------------
    // ISSUES #358, #359 — COMPANY / RECRUITER BLACKLIST
    // ----------------------------------------------------------

    // ----------------------------------------------------------
    // ISSUE #357 — ADMIN ACTION AUDIT LOG
    // ----------------------------------------------------------

    // ----------------------------------------------------------
    // ISSUE #26 — TOKEN ALLOWLIST
    // ----------------------------------------------------------

    /// Add a token SAC address to the allowlist. Admin only.
    ///
    /// Note (issue #175): the contract treats `total_amount`, milestone payouts,
    /// and `MinEngagementAmount` as raw integer units of whichever token is used
    /// for a given engagement — it never queries or adjusts for that token's
    /// `decimals()`. Percentage-based math (`amount * payment_percent / 100`) is
    /// exact integer arithmetic regardless of decimals, but a single admin-wide
    /// `MinEngagementAmount` (see [`Self::set_min_amount`]) means the effective
    /// real-world minimum will differ across tokens with different precision.
    /// Only allowlist tokens whose smallest unit is comparable in scale to what
    /// `MinEngagementAmount` assumes, or adjust the minimum accordingly.
    pub fn add_allowed_token(env: Env, admin: Address, token: Address) {
        Self::assert_admin(&env, &admin);
        let mut allowed: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey::AllowedTokens)
            .unwrap_or_else(|| Vec::new(&env));
        let already = (0..allowed.len()).any(|i| allowed.get(i).unwrap() == token);
        if !already {
            allowed.push_back(token.clone());
            env.storage()
                .persistent()
                .set(&DataKey::AllowedTokens, &allowed);
        }
        Self::set_token_status_internal(&env, &token, &TokenStatus::Allowed);
        env.events()
            .publish((Symbol::new(&env, "token_allowlisted"),), token);
    }

    /// Remove a token SAC address from the allowlist. Admin only.
    pub fn remove_allowed_token(env: Env, admin: Address, token: Address) {
        Self::assert_admin(&env, &admin);
        let mut allowed: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey::AllowedTokens)
            .unwrap_or_else(|| Vec::new(&env));
        for i in 0..allowed.len() {
            if allowed.get(i).unwrap() == token {
                allowed.remove(i);
                break;
            }
        }
        env.storage()
            .persistent()
            .set(&DataKey::AllowedTokens, &allowed);
        Self::set_token_status_internal(&env, &token, &TokenStatus::Removed);
        env.events()
            .publish((Symbol::new(&env, "token_removed"),), token);
    }

    /// Enable or disable the token allowlist. Admin only.
    /// When a config cosigner is set and this setter is marked sensitive
    /// (issue #473), stores a pending change instead of applying immediately.
    pub fn set_token_allowlist_enabled(env: Env, admin: Address, enabled: bool) {
        Self::assert_admin(&env, &admin);
        Self::assert_parameter_not_frozen(&env, FN_SET_TOKEN_ALLOWLIST_ENABLED);
        if Self::defer_if_sensitive(
            &env,
            FN_SET_TOKEN_ALLOWLIST_ENABLED,
            0,
            0,
            enabled,
            None,
            None,
        ) {
            return;
        }
        env.storage()
            .persistent()
            .set(&DataKey::AllowlistEnabled, &enabled);
        env.events()
            .publish((Symbol::new(&env, "allowlist_enabled_set"),), enabled);
    }

    /// Return all currently allowlisted token addresses.
    pub fn get_allowed_tokens(env: Env) -> Vec<Address> {
        env.storage()
            .persistent()
            .get(&DataKey::AllowedTokens)
            .unwrap_or_else(|| Vec::new(&env))
    }

    // ----------------------------------------------------------
    // ISSUE #41 — CONFIGURABLE LEDGERS PER DAY
    // ----------------------------------------------------------

    // ----------------------------------------------------------
    // ISSUE #18 — MAX RETENTION DAYS CAP
    // ----------------------------------------------------------

    // ----------------------------------------------------------
    // ISSUE #21 — MAX MILESTONES CAP
    // ----------------------------------------------------------

    // ----------------------------------------------------------
    // PER-COMPANY ACTIVE ENGAGEMENT CAP
    // ----------------------------------------------------------

    /// Admin sets the maximum number of simultaneously active engagements allowed
    /// per company address. Defaults to 50 when not explicitly configured.
    ///
    /// # Panics
    /// - `"unauthorized"` — caller is not the contract admin.
    /// - `"InvalidMaxActivePerCompany"` — `count` is 0.
    pub fn set_max_active_per_company(env: Env, admin: Address, count: u32) {
        Self::assert_admin(&env, &admin);
        if count == 0 {
            panic!("InvalidMaxActivePerCompany");
        }
        env.storage()
            .instance()
            .set(&DataKey::Config(ConfigKey::MaxActivePerCompany), &count);
        env.events()
            .publish((Symbol::new(&env, "max_active_per_company_set"),), count);
    }

    /// Return the current per-company active engagement cap.
    /// Returns `DEFAULT_MAX_ACTIVE_PER_COMPANY` (50) when not configured.
    pub fn get_max_active_per_company(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::MaxActivePerCompany))
            .unwrap_or(DEFAULT_MAX_ACTIVE_PER_COMPANY)
    }

    /// Return the current active engagement count for a company.
    pub fn get_company_active_count(env: Env, company: Address) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey::CompanyActiveCount(company))
            .unwrap_or(0u32)
    }

    // ----------------------------------------------------------
    // ISSUE #38 — INACTIVITY TIMEOUT
    // ----------------------------------------------------------

    /// Mark an engagement as `Expired` and refund the remaining escrow to the company.
    /// This is a **permissionless keeper function** — any address may call it; no signature
    /// is required. It is designed to be triggered by off-chain bots or backend pollers.
    ///
    /// # Expiry Condition
    /// The engagement is eligible for expiry when:
    /// `env.ledger().sequence() - last_activity_ledger >= inactivity_timeout_ledgers`
    ///
    /// The default `inactivity_timeout_ledgers` is set at contract initialisation and can be
    /// updated by the admin via `set_inactivity_timeout_ledgers`.
    ///
    /// # Behaviour
    /// - The engagement must not be `Completed`, `Cancelled` or `Expired`. An `Offered`
    ///   engagement (issue #569) the recruiter never accepted can be expired.
    /// - Any escrow balance not yet released (`total_amount - released_amount`) is transferred
    ///   back to the company address.
    /// - The engagement status is set to `Expired`.
    ///
    /// # Panics
    /// - `"Cannot expire completed engagement"` — engagement is already `Completed`.
    /// - `"Inactivity timeout not reached"` — the inactivity threshold has not yet been reached.
    /// - `"engagement is in a terminal state"` — the engagement is already `Cancelled` or
    ///   `Expired` (checked after the timeout), so its escrow was already refunded.
    ///
    /// # Events
    /// Emits `("engagement_expired", engagement_id)` with the refund amount.
    pub fn expire_engagement(env: Env, engagement_id: String) {
        Self::assert_engagement_not_paused(&env, &engagement_id);
        let mut engagement = Self::get_engagement_internal(&env, &engagement_id);

        if engagement.status == EngagementStatus::Completed {
            panic!("Cannot expire completed engagement");
        }

        let timeout = DEFAULT_INACTIVITY_TIMEOUT_LEDGERS;
        let current_ledger = env.ledger().sequence();

        if current_ledger <= engagement.last_activity_ledger + timeout {
            panic!("Inactivity timeout not reached");
        }

        // A Cancelled or Expired engagement already refunded its unreleased
        // escrow (without touching `released_amount`), so expiring it again
        // would pay the same refund out a second time.
        if Self::is_terminal_status(&engagement.status) {
            panic!("engagement is in a terminal state");
        }

        // Issue #755: an offer still awaiting its `fund_on_accept` escrow has
        // nothing to refund.
        let refund = if Self::is_pending_funding(&env, &engagement_id) {
            0
        } else {
            engagement.total_amount - engagement.released_amount
        };
        // Issue #472: pool-funded engagements refund to the pool by default.
        Self::refund_company_escrow(&env, &engagement, &engagement_id, refund);

        let old_engagement_status = engagement.status.clone();
        engagement.status = EngagementStatus::Expired;
        env.storage()
            .persistent()
            .set(&DataKey::Engagement(engagement_id.clone()), &engagement);
        // Issues #676 / #677: an expired offer leaves no pending counter-offer
        // or open-offer allowlist behind.
        Self::clear_offer_state(&env, &engagement_id);
        Self::emit_engagement_status_changed(
            &env,
            &engagement_id,
            old_engagement_status,
            engagement.status.clone(),
            None,
        );

        Self::decrement_company_active_count(&env, &engagement.company);
        Self::settle_bonds(&env, &engagement);

        env.events().publish(
            (
                Symbol::new(&env, "engagement_expired"),
                engagement_id.clone(),
            ),
            refund,
        );
    }

    // ----------------------------------------------------------
    // ISSUE #40 — STORAGE TTL EXTENSION
    // ----------------------------------------------------------

    /// Helper to extend TTL for engagement storage.
    pub(crate) fn bump_engagement_ttl(env: &Env, engagement_id: &String) {
        let extend_to = DEFAULT_STORAGE_TTL_EXTEND_TO;
        env.storage().persistent().extend_ttl(
            &DataKey::Engagement(engagement_id.clone()),
            100_000,
            extend_to,
        );
    }

    /// Extend a persistent entry to at least `extend_to` ledgers, if it exists.
    fn extend_persistent_if_present<K>(env: &Env, key: &K, extend_to: u32)
    where
        K: soroban_sdk::IntoVal<Env, soroban_sdk::Val>,
    {
        if env.storage().persistent().has(key) {
            env.storage()
                .persistent()
                .extend_ttl(key, extend_to, extend_to);
        }
    }

    /// Permissionless keep-alive for an engagement's persistent storage
    /// (issue #664).
    ///
    /// State-changing calls extend TTL as a side effect, so an engagement that
    /// sits idle through a long Retention window can drift toward archival.
    /// Anyone (a keeper, the company, the recruiter) can call this to extend
    /// the engagement's entries to the configured storage TTL
    /// (`DEFAULT_STORAGE_TTL_EXTEND_TO` ledgers). An entry whose TTL is
    /// already longer keeps it; TTL is never shortened.
    ///
    /// Extends, when present:
    /// - the engagement record, which holds every milestone;
    /// - per-milestone records: proof cooldown, Merkle root, streamed payout,
    ///   confirmation receipt and proof history;
    /// - engagement-level records that hold funds or audit history: recruiter
    ///   and co-recruiter bonds, split-vote withheld and no-show forfeited
    ///   balances, fee snapshot / waiver, pool / pull-payout flags, dispute
    ///   and status history;
    /// - index entries listing the engagement: global, per-company,
    ///   per-recruiter, per-token and per-tag.
    ///
    /// The key set is bounded by the engagement's milestone and tag counts so
    /// the call stays within the transaction footprint limits.
    ///
    /// Requires no authorization, works while the contract (or the
    /// engagement) is paused, and changes nothing but TTLs: no engagement
    /// field (including `last_activity_ledger`) is written and no event is
    /// emitted.
    ///
    /// Returns `false` and does nothing if the engagement record is absent,
    /// i.e. archived or never created; otherwise returns `true`.
    pub fn extend_engagement_ttl(env: Env, engagement_id: String) -> bool {
        let engagement_key = DataKey::Engagement(engagement_id.clone());
        let engagement: Engagement = match env.storage().persistent().get(&engagement_key) {
            Some(e) => e,
            None => return false,
        };
        let extend_to = DEFAULT_STORAGE_TTL_EXTEND_TO;
        env.storage()
            .persistent()
            .extend_ttl(&engagement_key, extend_to, extend_to);

        for i in 0..engagement.milestones.len() {
            let id = engagement_id.clone();
            Self::extend_persistent_if_present(
                &env,
                &DataKey::LastProofAt(id.clone(), i),
                extend_to,
            );
            Self::extend_persistent_if_present(
                &env,
                &DataKey::StreamedPayout(id.clone(), i),
                extend_to,
            );
            Self::extend_persistent_if_present(
                &env,
                &DataKey2::ProofMerkleRoot(id.clone(), i),
                extend_to,
            );
            Self::extend_persistent_if_present(
                &env,
                &DataKey3::MilestoneReceipt(id.clone(), i),
                extend_to,
            );
            Self::extend_persistent_if_present(&env, &DataKey3::ProofHistory(id, i), extend_to);
        }

        let id = engagement_id;
        Self::extend_persistent_if_present(&env, &DataKey2::RecruiterBond(id.clone()), extend_to);
        Self::extend_persistent_if_present(&env, &DataKey2::CoRecruiterBond(id.clone()), extend_to);
        Self::extend_persistent_if_present(&env, &DataKey2::SplitWithheld(id.clone()), extend_to);
        Self::extend_persistent_if_present(&env, &DataKey::NoShowForfeited(id.clone()), extend_to);
        Self::extend_persistent_if_present(&env, &DataKey2::FeeTierSnapshot(id.clone()), extend_to);
        Self::extend_persistent_if_present(&env, &DataKey::FeeWaived(id.clone()), extend_to);
        Self::extend_persistent_if_present(&env, &DataKey2::PoolFunded(id.clone()), extend_to);
        Self::extend_persistent_if_present(&env, &DataKey4::RetainerAutoFund(id.clone()), extend_to);
        Self::extend_persistent_if_present(&env, &DataKey4::RetainerAutoFunded(id.clone()), extend_to);
        Self::extend_persistent_if_present(&env, &DataKey2::PullPayouts(id.clone()), extend_to);
        Self::extend_persistent_if_present(&env, &DataKey2::DisputeHistory(id.clone()), extend_to);
        Self::extend_persistent_if_present(&env, &DataKey2::StatusHistory(id), extend_to);

        Self::extend_persistent_if_present(&env, &DataKey::AllEngagements, extend_to);
        Self::extend_persistent_if_present(
            &env,
            &DataKey::CompanyEngagements(engagement.company.clone()),
            extend_to,
        );
        Self::extend_persistent_if_present(
            &env,
            &DataKey::RecruiterEngagements(engagement.recruiter.clone()),
            extend_to,
        );
        Self::extend_persistent_if_present(
            &env,
            &DataKey3::TokenEngagements(engagement.token.clone()),
            extend_to,
        );
        if let Some(tags) = engagement.tags {
            for tag in tags.iter() {
                Self::extend_persistent_if_present(&env, &DataKey::TagEngagements(tag), extend_to);
            }
        }
        true
    }

    pub(crate) fn emit_milestone_status_changed(
        env: &Env,
        engagement_id: &String,
        milestone_index: u32,
        old_status: MilestoneStatus,
        new_status: MilestoneStatus,
    ) {
        if old_status != new_status {
            env.events().publish(
                (
                    Symbol::new(env, "milestone_status_changed"),
                    engagement_id.clone(),
                ),
                (milestone_index, old_status, new_status),
            );
        }
    }

    /// Emit `status_changed` and append the transition to the engagement's
    /// status history (issue #501). `actor` is the address whose call caused
    /// the transition, or `None` for permissionless calls. No-op when the
    /// status did not change.
    pub(crate) fn emit_engagement_status_changed(
        env: &Env,
        engagement_id: &String,
        old_status: EngagementStatus,
        new_status: EngagementStatus,
        actor: Option<Address>,
    ) {
        if old_status != new_status {
            Self::record_status_change(
                env,
                engagement_id,
                old_status.clone(),
                new_status.clone(),
                actor,
            );
            // ISSUE #768 — anchor the rating window on the completion ledger.
            if new_status == EngagementStatus::Completed {
                let key = DataKey3::EngagementCompletedAt(engagement_id.clone());
                env.storage().persistent().set(&key, &env.ledger().sequence());
                env.storage()
                    .persistent()
                    .extend_ttl(&key, 100_000, 6_300_000);
            }
            env.events().publish(
                (Symbol::new(env, "status_changed"), engagement_id.clone()),
                (old_status, new_status),
            );
        }
    }

    // ----------------------------------------------------------
    // ISSUE #69 — CONTRACT UPGRADE MECHANISM
    // ----------------------------------------------------------

    /// Admin proposes a WASM upgrade with a mandatory time-lock (issue #69).
    /// The pending upgrade is stored and becomes executable after `lock_duration` ledgers.
    /// Default time-lock is 17,280 ledgers (~1 day); use `set_upgrade_lock_duration` to change it.
    /// Emits `upgrade_proposed` with `(new_wasm_hash, execute_after_ledger, audit_report_hash)`.
    ///
    /// # Repeated calls (issue #185)
    /// Calling `propose_upgrade` again while a previous proposal is still pending
    /// **overwrites** it and **resets the timelock countdown** — the new
    /// `execute_after_ledger` is computed from the current ledger, not the
    /// original proposal's. It also clears any emergency-signer veto votes
    /// cast against the replaced proposal (issue #691).
    ///
    /// # Audit report (issue #692)
    /// `audit_report_hash` is optional; `None` is stored and echoed in every
    /// upgrade event so indexers need no special case for un-audited upgrades.
    pub fn propose_upgrade(
        env: Env,
        admin: Address,
        new_wasm_hash: BytesN<32>,
        audit_report_hash: Option<String>,
    ) {
        Self::assert_storage_schema_current(&env);
        Self::assert_admin(&env, &admin);

        let lock_duration: u32 = env
            .storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::UpgradeLockDuration))
            .unwrap_or(LEDGERS_PER_DAY);

        let execute_after_ledger = env.ledger().sequence() + lock_duration;

        let proposal = UpgradeProposal {
            new_wasm_hash: new_wasm_hash.clone(),
            execute_after_ledger,
            audit_report_hash: audit_report_hash.clone(),
        };

        env.storage()
            .instance()
            .set(&DataKey::PendingUpgrade, &proposal);
        // Issue #691: a replacement proposal starts with a clean veto slate.
        env.storage()
            .persistent()
            .remove(&DataKey::UpgradeVetoTally);

        env.events().publish(
            (Symbol::new(&env, "upgrade_proposed"),),
            (new_wasm_hash, execute_after_ledger, audit_report_hash),
        );
    }

    /// Emergency signer veto of the pending upgrade (issue #691).
    ///
    /// Any configured emergency signer may call this while the timelock is
    /// running. Once M-of-N distinct signers have voted, the pending proposal
    /// is cancelled and can never be executed. Votes are reset by a replacement
    /// proposal, by execution, by cancellation, and after the signer vote
    /// window expires.
    pub fn veto_upgrade(env: Env, signer: Address) {
        Self::assert_storage_schema_current(&env);
        signer.require_auth();

        let proposal: UpgradeProposal = env
            .storage()
            .instance()
            .get(&DataKey::PendingUpgrade)
            .unwrap_or_else(|| panic!("no pending upgrade"));

        if env.ledger().sequence() >= proposal.execute_after_ledger {
            panic!("UpgradeLockElapsed");
        }

        let cfg: EmergencySignerConfig = env
            .storage()
            .persistent()
            .get(&DataKey::EmergencySigners)
            .unwrap_or_else(|| panic!("no emergency signers"));

        let mut member = false;
        for i in 0..cfg.signers.len() {
            if cfg.signers.get(i).unwrap() == signer {
                member = true;
                break;
            }
        }
        if !member {
            panic!("{}", ERR_UNAUTHORIZED);
        }

        let now = env.ledger().sequence();
        let mut tally: UpgradeVetoTally = env
            .storage()
            .persistent()
            .get(&DataKey::UpgradeVetoTally)
            .unwrap_or(UpgradeVetoTally {
                voters: Vec::new(&env),
                started_at_ledger: now,
            });

        if now > tally.started_at_ledger + cfg.vote_window_ledgers {
            tally = UpgradeVetoTally {
                voters: Vec::new(&env),
                started_at_ledger: now,
            };
        }

        for voter in tally.voters.iter() {
            if voter == signer {
                panic!("already voted");
            }
        }
        tally.voters.push_back(signer.clone());

        let votes = tally.voters.len();
        env.events().publish(
            (Symbol::new(&env, "upgrade_vetoed"),),
            (signer, votes, cfg.threshold),
        );

        if votes >= cfg.threshold {
            env.storage().instance().remove(&DataKey::PendingUpgrade);
            env.storage()
                .persistent()
                .remove(&DataKey::UpgradeVetoTally);
            env.events().publish(
                (Symbol::new(&env, "upgrade_veto_threshold_reached"),),
                (proposal.new_wasm_hash, votes, proposal.audit_report_hash),
            );
        } else {
            env.storage()
                .persistent()
                .set(&DataKey::UpgradeVetoTally, &tally);
        }
    }

    /// Execute a pending upgrade after the time-lock has elapsed (issue #69).
    /// Permissionless — anyone may call this once `execute_after_ledger` is reached.
    /// Panics with `"no pending upgrade"` if no proposal exists.
    /// Panics with `"UpgradeLockNotElapsed"` if called before the time-lock expires.
    /// Emits `upgrade_executed` before applying the WASM swap. Once executed,
    /// `veto_upgrade` is unavailable because the proposal is gone (issue #691).
    pub fn execute_upgrade(env: Env) {
        Self::assert_storage_schema_current(&env);
        let proposal: UpgradeProposal = env
            .storage()
            .instance()
            .get(&DataKey::PendingUpgrade)
            .unwrap_or_else(|| panic!("no pending upgrade"));

        if env.ledger().sequence() < proposal.execute_after_ledger {
            panic!("UpgradeLockNotElapsed");
        }

        env.storage().instance().remove(&DataKey::PendingUpgrade);
        env.storage()
            .persistent()
            .remove(&DataKey::UpgradeVetoTally);

        env.events().publish(
            (Symbol::new(&env, "upgrade_executed"),),
            (proposal.new_wasm_hash.clone(), proposal.audit_report_hash),
        );

        env.deployer()
            .update_current_contract_wasm(proposal.new_wasm_hash);
    }

    /// Admin cancels a pending upgrade proposal (issue #69).
    /// Removes the pending upgrade from storage before the time-lock expires.
    /// Panics with `"no pending upgrade"` if no proposal exists.
    /// Emits `upgrade_cancelled` with `(new_wasm_hash, audit_report_hash)` of
    /// the cancelled proposal.
    ///
    /// # Rationale
    /// This allows the admin to cancel a pending upgrade if they discover an issue
    /// with the proposed WASM hash (e.g., wrong hash, vulnerability found) without
    /// having to wait for the time-lock to expire or re-proposing to overwrite it.
    pub fn cancel_upgrade(env: Env, admin: Address) {
        Self::assert_storage_schema_current(&env);
        Self::assert_admin(&env, &admin);

        let proposal: UpgradeProposal = env
            .storage()
            .instance()
            .get(&DataKey::PendingUpgrade)
            .unwrap_or_else(|| panic!("no pending upgrade"));

        env.storage().instance().remove(&DataKey::PendingUpgrade);
        env.storage()
            .persistent()
            .remove(&DataKey::UpgradeVetoTally);

        env.events().publish(
            (Symbol::new(&env, "upgrade_cancelled"),),
            (proposal.new_wasm_hash, proposal.audit_report_hash),
        );
    }

    /// Admin sets the upgrade time-lock duration in ledgers (issue #69).
    pub fn set_upgrade_lock_duration(env: Env, admin: Address, ledgers: u32) {
        Self::assert_storage_schema_current(&env);
        Self::assert_admin(&env, &admin);
        env.storage()
            .instance()
            .set(&DataKey::Config(ConfigKey::UpgradeLockDuration), &ledgers);
        env.events()
            .publish((Symbol::new(&env, "upgrade_lock_duration_set"),), ledgers);
    }

    /// Return the current upgrade time-lock duration in ledgers (issue #69).
    /// Defaults to 17,280 (~1 day).
    pub fn get_upgrade_lock_duration(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::UpgradeLockDuration))
            .unwrap_or(LEDGERS_PER_DAY)
    }

    // ----------------------------------------------------------
    // ISSUE #693 — POST-UPGRADE STORAGE MIGRATION HOOK
    // ----------------------------------------------------------

    /// Bring stored records up to `target_version`, running each versioned
    /// migration step exactly once. Admin-only and deliberately exempt from
    /// the `StorageSchemaOutdated` guard so it can repair an old deployment.
    ///
    /// Each step is idempotent: re-running a step after a partial failure (or
    /// with an already-migrated key present) leaves storage unchanged. A target
    /// that is not newer than the stored version, or newer than this WASM
    /// understands, is rejected rather than silently skipping steps.
    pub fn migrate(env: Env, admin: Address, target_version: u32) {
        Self::assert_admin(&env, &admin);

        let current = Self::get_storage_schema_version_internal(&env);
        if target_version <= current {
            panic!("MigrationTargetNotNewer");
        }
        if target_version > EXPECTED_STORAGE_SCHEMA_VERSION {
            panic!("MigrationTargetUnsupported");
        }

        // Issue #797: freezing is permanent, so no migration step may drop a
        // frozen parameter.
        let frozen_before = Self::frozen_parameters_internal(&env);

        let mut version = current;
        while version < target_version {
            version += 1;
            match version {
                1 => Self::migration_step_v1(&env),
                _ => panic!("UnknownMigrationStep"),
            }
        }

        let frozen_after = Self::frozen_parameters_internal(&env);
        for fn_id in frozen_before.iter() {
            if !frozen_after.contains(fn_id) {
                panic!("FrozenParameterRemoved");
            }
        }

        env.storage()
            .persistent()
            .set(&DataKey::StorageSchemaVersion, &version);
        env.events()
            .publish((Symbol::new(&env, "storage_migrated"),), (current, version));
    }

    /// Idempotent v0 -> v1 step: materialise defaults that older deployments
    /// relied on being absent, and drop veto state left by an interrupted
    /// upgrade proposal. Safe to call more than once.
    pub(crate) fn migration_step_v1(env: &Env) {
        if env
            .storage()
            .persistent()
            .get::<DataKey, u32>(&DataKey::StorageSchemaVersion)
            .is_none()
        {
            env.storage().persistent().set(
                &DataKey::StorageSchemaVersion,
                &LEGACY_STORAGE_SCHEMA_VERSION,
            );
        }

        if env
            .storage()
            .persistent()
            .get::<DataKey, PlatformFee>(&DataKey::PlatformFee)
            .is_none()
        {
            let treasury = Self::get_admin_internal(env);
            env.storage()
                .persistent()
                .set(&DataKey::PlatformFee, &PlatformFee { bps: 0, treasury });
        }

        if env
            .storage()
            .instance()
            .get::<DataKey, u32>(&DataKey::Config(ConfigKey::UpgradeLockDuration))
            .is_none()
        {
            env.storage().instance().set(
                &DataKey::Config(ConfigKey::UpgradeLockDuration),
                &LEDGERS_PER_DAY,
            );
        }

        env.storage()
            .persistent()
            .remove(&DataKey::UpgradeVetoTally);
    }

    // ----------------------------------------------------------
    // ISSUE #68 — ADMIN-CONFIGURABLE MAX PROOF HASH LENGTH
    // ----------------------------------------------------------

    // ----------------------------------------------------------
    // ISSUE #52 — ARBITER FEE
    // ----------------------------------------------------------

    /// Admin sets the arbiter fee in basis points (0–200, max 2%) (issue #52).
    /// Panics with "ArbiterFeeTooHigh" if bps > 200.
    pub fn set_arbiter_fee(env: Env, admin: Address, bps: u32) {
        Self::assert_admin(&env, &admin);
        Self::assert_parameter_not_frozen(&env, FN_SET_ARBITER_FEE);
        if bps > MAX_ARBITER_FEE_BPS {
            panic!("ArbiterFeeTooHigh");
        }
        if Self::defer_if_sensitive(&env, FN_SET_ARBITER_FEE, bps, 0, false, None, None) {
            return;
        }
        env.storage()
            .instance()
            .set(&DataKey::Config(ConfigKey::ArbiterFee), &bps);
        env.events()
            .publish((Symbol::new(&env, "arbiter_fee_set"),), bps);
    }

    /// Return the current arbiter fee in basis points (issue #52).
    /// Defaults to 0 when not configured.
    pub fn get_arbiter_fee(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::ArbiterFee))
            .unwrap_or(0u32)
    }

    /// Configure whether arbiter fees are paid only to voters matching the
    /// resolution. Disabled by default to preserve existing payouts.
    pub fn set_arbiter_fee_majority_only(env: Env, admin: Address, enabled: bool) {
        Self::assert_admin(&env, &admin);
        env.storage().instance().set(
            &DataKey::Config(ConfigKey::ArbiterFeeMajorityOnly),
            &enabled,
        );
        env.events().publish(
            (Symbol::new(&env, "arbiter_fee_majority_only_set"),),
            enabled,
        );
    }

    pub fn get_arbiter_fee_majority_only(env: Env) -> bool {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::ArbiterFeeMajorityOnly))
            .unwrap_or(false)
    }

    /// Set how far a split vote may differ from the resolved percentage and
    /// still qualify for an arbiter fee.
    pub fn set_arbiter_split_fee_tolerance(env: Env, admin: Address, tolerance: u32) {
        Self::assert_admin(&env, &admin);
        if tolerance > 100 {
            panic!("SplitFeeToleranceTooHigh");
        }
        env.storage().instance().set(
            &DataKey::Config(ConfigKey::ArbiterSplitFeeTolerance),
            &tolerance,
        );
        env.events().publish(
            (Symbol::new(&env, "arbiter_split_fee_tolerance_set"),),
            tolerance,
        );
    }

    pub fn get_arbiter_split_fee_tolerance(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::ArbiterSplitFeeTolerance))
            .unwrap_or(0)
    }

    /// Configure the optional mediator fee charged on the recruiter share of
    /// accepted mediator settlements.
    pub fn set_mediator_fee_bps(env: Env, admin: Address, bps: u32) {
        Self::assert_admin(&env, &admin);
        if bps > MAX_MEDIATOR_FEE_BPS {
            panic!("MediatorFeeTooHigh");
        }
        env.storage()
            .instance()
            .set(&DataKey::Config(ConfigKey::MediatorFeeBps), &bps);
        env.events()
            .publish((Symbol::new(&env, "mediator_fee_bps_set"),), bps);
    }

    pub fn get_mediator_fee_bps(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::MediatorFeeBps))
            .unwrap_or(0)
    }

    // ----------------------------------------------------------
    // ISSUE #240 — FULL CONFIG SNAPSHOT
    // ----------------------------------------------------------

    // ----------------------------------------------------------
    // ISSUE #59 — ADMIN ROLE RENOUNCEMENT
    // ----------------------------------------------------------

    // ----------------------------------------------------------
    // AMENDMENT TTL (shared by milestone + split amendments)
    // ----------------------------------------------------------

    /// Admin sets the proposal TTL used by amendment flows, in ledgers.
    pub fn set_amendment_ttl(env: Env, admin: Address, ledgers: u32) {
        Self::assert_admin(&env, &admin);
        env.storage()
            .instance()
            .set(&DataKey::Config(ConfigKey::AmendmentTTL), &ledgers);
        env.events()
            .publish((Symbol::new(&env, "amendment_ttl_set"),), ledgers);
    }

    /// Return the amendment proposal TTL in ledgers (default 17_280 ≈ 1 day).
    pub fn get_amendment_ttl(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::AmendmentTTL))
            .unwrap_or(DEFAULT_AMENDMENT_TTL_LEDGERS)
    }

    // ----------------------------------------------------------
    // ISSUE #496 — AMENDMENT REPROPOSAL COOLDOWN
    // ----------------------------------------------------------

    /// Admin sets the grace period in ledgers before a proposer may re-propose
    /// an amendment on the same engagement after rejection (issue #496).
    /// Default 0 means no cooldown (immediate re-proposal allowed).
    pub fn set_amendment_reprop_cooldown(env: Env, admin: Address, ledgers: u32) {
        Self::assert_admin(&env, &admin);
        env.storage().instance().set(
            &DataKey::Config(ConfigKey::AmendmentReproposalCooldown),
            &ledgers,
        );
        env.events().publish(
            (Symbol::new(&env, "amendment_reprop_cooldown_set"),),
            ledgers,
        );
    }

    /// Return the amendment reproposal cooldown in ledgers (default 0, no cooldown).
    pub fn get_amendment_reprop_cooldown(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::AmendmentReproposalCooldown))
            .unwrap_or(0)
    }

    // ----------------------------------------------------------
    // ISSUE #476 — RECRUITER VERIFICATION BADGE
    // ----------------------------------------------------------

    /// Admin sets or clears the verification flag for a recruiter address.
    /// Foundation-only: does not gate any lifecycle behaviour.
    /// Registered attesters can do the same within their scope via
    /// `attest_recruiter` (issue #661).
    ///
    /// # Events
    /// Emits `("recruiter_verified_set",)` with `(recruiter, verified)`.
    pub fn set_recruiter_verified(env: Env, admin: Address, recruiter: Address, verified: bool) {
        Self::assert_admin(&env, &admin);
        // Issue #661: also records the admin as the badge issuer.
        Self::write_recruiter_verification(&env, &recruiter, verified, &admin);
        env.events().publish(
            (Symbol::new(&env, "recruiter_verified_set"),),
            (recruiter, verified),
        );
    }

    /// Permissionless read of the recruiter verification flag.
    /// Never-set addresses return `false` without panicking.
    pub fn is_recruiter_verified(env: Env, recruiter: Address) -> bool {
        env.storage()
            .persistent()
            .get(&DataKey2::RecruiterVerified(recruiter))
            .unwrap_or(false)
    }

    // ----------------------------------------------------------
    // ISSUE #660 — COMPANY VERIFICATION BADGE
    // ----------------------------------------------------------

    /// Set or clear a company's verification badge. `expires_at_ledger` of 0
    /// means the badge never expires; otherwise it must be in the future.
    /// Verification is read-only metadata and never gates a lifecycle flow.
    ///
    /// # Events
    /// Emits `("company_verification_changed", company)` with
    /// `(verified, expires_at_ledger)`.
    pub fn set_company_verified(
        env: Env,
        admin: Address,
        company: Address,
        verified: bool,
        expires_at_ledger: u32,
    ) {
        Self::assert_admin(&env, &admin);
        if verified && expires_at_ledger != 0 && expires_at_ledger <= env.ledger().sequence() {
            panic!("VerificationExpiryMustBeFuture");
        }
        // Record who issued the badge (issue #661).
        Self::write_company_verification(&env, &company, verified, &admin);
        let verified_key = DataKey4::CompanyVerified(company.clone());
        let expiry_key = DataKey4::CompanyVerificationExpiry(company.clone());
        if verified {
            env.storage().persistent().set(&verified_key, &true);
            env.storage()
                .persistent()
                .set(&expiry_key, &expires_at_ledger);
            env.storage()
                .persistent()
                .extend_ttl(&verified_key, 100_000, 6_300_000);
            env.storage()
                .persistent()
                .extend_ttl(&expiry_key, 100_000, 6_300_000);
        } else {
            env.storage().persistent().remove(&verified_key);
            env.storage().persistent().remove(&expiry_key);
        }
        env.events().publish(
            (Symbol::new(&env, "company_verification_changed"), company),
            (verified, expires_at_ledger),
        );
    }

    /// Whether the company currently carries a valid (unexpired) badge: an
    /// admin badge set by `set_company_verified` (issue #660), honouring its
    /// expiry, or otherwise a badge issued by a registered attester
    /// (issue #661), which does not expire.
    pub fn is_company_verified(env: Env, company: Address) -> bool {
        if !env
            .storage()
            .persistent()
            .get::<DataKey4, bool>(&DataKey4::CompanyVerified(company.clone()))
            .unwrap_or(false)
        {
            return env
                .storage()
                .persistent()
                .has(&DataKey4::CompanyVerification(company));
        }
        let expiry: u32 = env
            .storage()
            .persistent()
            .get(&DataKey4::CompanyVerificationExpiry(company))
            .unwrap_or(0);
        expiry == 0 || env.ledger().sequence() < expiry
    }

    // ----------------------------------------------------------
    // ROLE-BASED ADMIN — SEPARATE PAUSER, FEE MANAGER, AND ARBITER-POOL MANAGER ROLES
    // ----------------------------------------------------------

    /// Admin sets a dedicated pauser address who can pause/unpause the contract.
    /// Pass `None` to clear the role (reverting to main admin).
    ///
    /// # Events
    /// Emits `("pauser_set",)` with `(pauser_address,)` or `()` if cleared.
    pub fn set_pauser(env: Env, admin: Address, pauser: Option<Address>) {
        Self::assert_admin(&env, &admin);

        let key = DataKey::Ext(ExtKey::Pauser);
        if let Some(p) = pauser.clone() {
            env.storage().persistent().set(&key, &p);
            env.storage()
                .persistent()
                .extend_ttl(&key, 100_000, 6_300_000);
            env.events().publish((Symbol::new(&env, "pauser_set"),), p);
        } else {
            env.storage().persistent().remove(&key);
            env.events()
                .publish((Symbol::new(&env, "pauser_cleared"),), ());
        }
    }

    /// Return the current dedicated pauser address, if set.
    /// Returns `None` if no dedicated pauser is configured (main admin has authority).
    pub fn get_pauser(env: Env) -> Option<Address> {
        env.storage()
            .persistent()
            .get(&DataKey::Ext(ExtKey::Pauser))
    }

    /// Admin sets a dedicated fee manager address who can manage platform fees and treasuries.
    /// Pass `None` to clear the role (reverting to main admin).
    ///
    /// # Events
    /// Emits `("fee_manager_set",)` with `(manager_address,)` or `()` if cleared.
    pub fn set_fee_manager(env: Env, admin: Address, fee_manager: Option<Address>) {
        Self::assert_admin(&env, &admin);

        let key = DataKey::Ext(ExtKey::FeeManager);
        if let Some(fm) = fee_manager.clone() {
            env.storage().persistent().set(&key, &fm);
            env.storage()
                .persistent()
                .extend_ttl(&key, 100_000, 6_300_000);
            env.events()
                .publish((Symbol::new(&env, "fee_manager_set"),), fm);
        } else {
            env.storage().persistent().remove(&key);
            env.events()
                .publish((Symbol::new(&env, "fee_manager_cleared"),), ());
        }
    }

    /// Return the current dedicated fee manager address, if set.
    /// Returns `None` if no dedicated fee manager is configured (main admin has authority).
    pub fn get_fee_manager(env: Env) -> Option<Address> {
        env.storage()
            .persistent()
            .get(&DataKey::Ext(ExtKey::FeeManager))
    }

    /// Admin sets a dedicated arbiter pool manager address who can manage the arbiter pool.
    /// Pass `None` to clear the role (reverting to main admin).
    ///
    /// # Events
    /// Emits `("arbiter_pool_manager_set",)` with `(manager_address,)` or `()` if cleared.
    pub fn set_arbiter_pool_manager(env: Env, admin: Address, manager: Option<Address>) {
        Self::assert_admin(&env, &admin);

        let key = DataKey::Ext(ExtKey::ArbiterPoolManager);
        if let Some(m) = manager.clone() {
            env.storage().persistent().set(&key, &m);
            env.storage()
                .persistent()
                .extend_ttl(&key, 100_000, 6_300_000);
            env.events()
                .publish((Symbol::new(&env, "arbiter_pool_manager_set"),), m);
        } else {
            env.storage().persistent().remove(&key);
            env.events()
                .publish((Symbol::new(&env, "arbiter_pool_manager_cleared"),), ());
        }
    }

    /// Return the current dedicated arbiter pool manager address, if set.
    /// Returns `None` if no dedicated manager is configured (main admin has authority).
    pub fn get_arbiter_pool_manager(env: Env) -> Option<Address> {
        env.storage()
            .persistent()
            .get(&DataKey::Ext(ExtKey::ArbiterPoolManager))
    }

    // ----------------------------------------------------------
    // EMERGENCY SIGNER SELF-ROTATION BY M-OF-N VOTE
    // ----------------------------------------------------------

    /// Propose a new emergency signer to replace an existing one. Initiates
    /// an M-of-N voting round among the current signer set.
    ///
    /// # Arguments
    /// * `proposer` - One of the current emergency signers
    /// * `old_signer` - Address to be replaced (must be in current signer set)
    /// * `new_signer` - Address to add as replacement
    ///
    /// # Panics
    /// * If emergency signers not configured
    /// * If proposer is not in the current signer set
    /// * If old_signer is not in the current signer set
    /// * If new_signer is already in the signer set
    /// * If a vote is already in progress
    pub fn propose_signer_rotation(
        env: Env,
        proposer: Address,
        old_signer: Address,
        new_signer: Address,
    ) {
        proposer.require_auth();

        let config: EmergencySignerConfig = env
            .storage()
            .persistent()
            .get(&DataKey::EmergencySigners)
            .unwrap_or_else(|| panic!("emergency signers not configured"));

        // Verify proposer is a current signer
        if !config.signers.contains(&proposer) {
            panic!("proposer not in emergency signer set");
        }

        // Verify old_signer is in current set
        if !config.signers.contains(&old_signer) {
            panic!("old signer not in emergency signer set");
        }

        // Verify new_signer is not already in set
        if config.signers.contains(&new_signer) {
            panic!("new signer already in emergency signer set");
        }

        // Check if there's an active vote
        let vote_key = DataKey::EmergencySignerRotationVote;
        if env.storage().persistent().has(&vote_key) {
            panic!("signer rotation vote already in progress");
        }

        // Initialize the vote with the proposer's vote
        let mut voters = Vec::new(&env);
        voters.push_back(proposer.clone());

        let vote = EmergencySignerRotationVote {
            old_signer: old_signer.clone(),
            new_signer: new_signer.clone(),
            voters,
            started_at_ledger: env.ledger().sequence(),
        };

        env.storage().persistent().set(&vote_key, &vote);

        env.events().publish(
            (Symbol::new(&env, "signer_rotation_proposed"),),
            (proposer, old_signer, new_signer),
        );
    }

    /// Cast a vote in favor of the active signer rotation proposal.
    ///
    /// # Arguments
    /// * `voter` - One of the current emergency signers
    ///
    /// # Panics
    /// * If no rotation vote is active
    /// * If voter is not in the current signer set
    /// * If voter has already voted
    /// * If vote window has expired
    ///
    /// # Effects
    /// When threshold is reached, automatically executes the rotation and
    /// clears the vote.
    pub fn vote_signer_rotation(env: Env, voter: Address) {
        voter.require_auth();

        let config: EmergencySignerConfig = env
            .storage()
            .persistent()
            .get(&DataKey::EmergencySigners)
            .unwrap_or_else(|| panic!("emergency signers not configured"));

        let vote_key = DataKey::EmergencySignerRotationVote;
        let mut vote: EmergencySignerRotationVote = env
            .storage()
            .persistent()
            .get(&vote_key)
            .unwrap_or_else(|| panic!("no active signer rotation vote"));

        // Verify voter is a current signer
        if !config.signers.contains(&voter) {
            panic!("voter not in emergency signer set");
        }

        // Check vote window
        let current_ledger = env.ledger().sequence();
        if current_ledger > vote.started_at_ledger + config.vote_window_ledgers {
            // Vote expired, clean it up
            env.storage().persistent().remove(&vote_key);
            panic!("vote window expired");
        }

        // Check for duplicate vote
        if vote.voters.contains(&voter) {
            panic!("already voted");
        }

        // Record vote
        vote.voters.push_back(voter.clone());
        let vote_count = vote.voters.len();

        env.events().publish(
            (Symbol::new(&env, "signer_rotation_vote_cast"),),
            (voter.clone(), vote_count),
        );

        // Check if threshold reached
        if vote_count >= config.threshold {
            // Execute rotation
            let mut new_signers = Vec::new(&env);
            for signer in config.signers.iter() {
                if signer == vote.old_signer {
                    new_signers.push_back(vote.new_signer.clone());
                } else {
                    new_signers.push_back(signer);
                }
            }

            let new_config = EmergencySignerConfig {
                signers: new_signers.clone(),
                threshold: config.threshold,
                vote_window_ledgers: config.vote_window_ledgers,
            };

            env.storage()
                .persistent()
                .set(&DataKey::EmergencySigners, &new_config);

            // Clear the vote
            env.storage().persistent().remove(&vote_key);

            env.events().publish(
                (Symbol::new(&env, "signer_rotation_executed"),),
                (vote.old_signer, vote.new_signer, vote_count),
            );
        } else {
            // Update vote record
            env.storage().persistent().set(&vote_key, &vote);
        }
    }

    /// Cancel an active signer rotation vote. Only callable by admin.
    ///
    /// # Arguments
    /// * `admin` - Current contract admin
    ///
    /// # Panics
    /// * If caller is not the admin
    /// * If no rotation vote is active
    pub fn cancel_signer_rotation(env: Env, admin: Address) {
        admin.require_auth();
        Self::assert_admin(&env, &admin);

        let vote_key = DataKey::EmergencySignerRotationVote;
        if !env.storage().persistent().has(&vote_key) {
            panic!("no active signer rotation vote");
        }

        let vote: EmergencySignerRotationVote = env.storage().persistent().get(&vote_key).unwrap();
        env.storage().persistent().remove(&vote_key);

        env.events().publish(
            (Symbol::new(&env, "signer_rotation_cancelled"),),
            (vote.old_signer, vote.new_signer),
        );
    }

    /// Get the current active signer rotation vote, if any.
    ///
    /// # Returns
    /// `Some((old_signer, new_signer, voters, started_at_ledger))` if a vote
    /// is active, `None` otherwise.
    pub fn get_signer_rotation_vote(env: Env) -> Option<(Address, Address, Vec<Address>, u32)> {
        let vote_key = DataKey::EmergencySignerRotationVote;
        let vote: Option<EmergencySignerRotationVote> = env.storage().persistent().get(&vote_key);

        vote.map(|v| (v.old_signer, v.new_signer, v.voters, v.started_at_ledger))
    }

    /// Expire an active signer rotation vote after the vote window has passed.
    /// Permissionless keeper function.
    ///
    /// # Arguments
    /// * `engagement_id` - Unused, kept for consistency with other expire functions
    ///
    /// # Panics
    /// * If no rotation vote is active
    /// * If vote window has not yet expired
    pub fn expire_signer_rotation(env: Env) {
        let config: EmergencySignerConfig = env
            .storage()
            .persistent()
            .get(&DataKey::EmergencySigners)
            .unwrap_or_else(|| panic!("emergency signers not configured"));

        let vote_key = DataKey::EmergencySignerRotationVote;
        let vote: EmergencySignerRotationVote = env
            .storage()
            .persistent()
            .get(&vote_key)
            .unwrap_or_else(|| panic!("no active signer rotation vote"));

        let current_ledger = env.ledger().sequence();
        if current_ledger <= vote.started_at_ledger + config.vote_window_ledgers {
            panic!("vote window not yet expired");
        }

        env.storage().persistent().remove(&vote_key);

        env.events().publish(
            (Symbol::new(&env, "signer_rotation_expired"),),
            (vote.old_signer, vote.new_signer, vote.voters.len()),
        );
    }
}
