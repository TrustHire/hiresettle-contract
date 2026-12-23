use soroban_sdk::{contractimpl, token, Address, Bytes, BytesN, Env, Map, String, Symbol, Vec};
use crate::*;

#[contractimpl]
impl HireSettleContract {
    // ----------------------------------------------------------
    // INTERNAL HELPERS
    // ----------------------------------------------------------

    pub(crate) fn get_engagement_internal(env: &Env, engagement_id: &String) -> Engagement {
        env.storage()
            .persistent()
            .get(&DataKey::Engagement(engagement_id.clone()))
            .unwrap_or_else(|| panic!("engagement not found"))
    }

    /// Shared "load milestone by index or panic" helper (issue #170) — mirrors
    /// `get_engagement_internal` for the milestone lookup, so every call site
    /// panics with the same `"invalid milestone index"` message instead of a
    /// bare Vec index-out-of-bounds panic.
    pub(crate) fn get_milestone_or_panic(engagement: &Engagement, milestone_index: u32) -> Milestone {
        engagement
            .milestones
            .get(milestone_index)
            .unwrap_or_else(|| panic!("{}", ERR_INVALID_MILESTONE_INDEX))
    }



    pub(crate) fn get_admin_internal(env: &Env) -> Address {
        env.storage()
            .instance()
            .get(&DataKey::Admin)
            .unwrap_or_else(|| panic!("admin not initialized"))
    }

    pub(crate) fn assert_admin(env: &Env, admin: &Address) {
        let renounced: bool = env
            .storage()
            .instance()
            .get(&DataKey::AdminRenounced)
            .unwrap_or(false);
        if renounced {
            panic!("NoAdmin");
        }
        admin.require_auth();
        if *admin != Self::get_admin_internal(env) {
            panic!("{}", ERR_UNAUTHORIZED);
        }
    }

    /// Assert that the caller is authorized as the pauser role.
    /// Falls back to the main admin if no dedicated pauser is set.
    pub(crate) fn assert_pauser(env: &Env, caller: &Address) {
        caller.require_auth();
        
        // Check if there's a dedicated pauser role
        let pauser_opt: Option<Address> = env
            .storage()
            .persistent()
            .get(&DataKey::Ext(ExtKey::Pauser));
        
        if let Some(pauser) = pauser_opt {
            if *caller == pauser {
                return;
            }
        }
        
        // Fall back to main admin if no dedicated pauser
        let renounced: bool = env
            .storage()
            .instance()
            .get(&DataKey::AdminRenounced)
            .unwrap_or(false);
        if renounced {
            panic!("NoAdmin");
        }
        if *caller != Self::get_admin_internal(env) {
            panic!("{}", ERR_UNAUTHORIZED);
        }
    }

    /// Assert that the caller is authorized as the fee manager role.
    /// Falls back to the main admin if no dedicated fee manager is set.
    pub(crate) fn assert_fee_manager(env: &Env, caller: &Address) {
        caller.require_auth();
        
        // Check if there's a dedicated fee manager role
        let fee_manager_opt: Option<Address> = env
            .storage()
            .persistent()
            .get(&DataKey::Ext(ExtKey::FeeManager));
        
        if let Some(fee_manager) = fee_manager_opt {
            if *caller == fee_manager {
                return;
            }
        }
        
        // Fall back to main admin if no dedicated fee manager
        let renounced: bool = env
            .storage()
            .instance()
            .get(&DataKey::AdminRenounced)
            .unwrap_or(false);
        if renounced {
            panic!("NoAdmin");
        }
        if *caller != Self::get_admin_internal(env) {
            panic!("{}", ERR_UNAUTHORIZED);
        }
    }

    /// Assert that the caller is authorized as the arbiter pool manager role.
    /// Falls back to the main admin if no dedicated arbiter pool manager is set.
    // Not wired to an entry point yet; kept for the role-based admin work.
    #[allow(dead_code)]
    pub(crate) fn assert_arbiter_pool_manager(env: &Env, caller: &Address) {
        caller.require_auth();
        
        // Check if there's a dedicated arbiter pool manager role
        let manager_opt: Option<Address> = env
            .storage()
            .persistent()
            .get(&DataKey::Ext(ExtKey::ArbiterPoolManager));
        
        if let Some(manager) = manager_opt {
            if *caller == manager {
                return;
            }
        }
        
        // Fall back to main admin if no dedicated manager
        let renounced: bool = env
            .storage()
            .instance()
            .get(&DataKey::AdminRenounced)
            .unwrap_or(false);
        if renounced {
            panic!("NoAdmin");
        }
        if *caller != Self::get_admin_internal(env) {
            panic!("{}", ERR_UNAUTHORIZED);
        }
    }

    pub(crate) fn is_paused_internal(env: &Env) -> bool {
        env.storage()
            .persistent()
            .get(&DataKey::Paused)
            .unwrap_or(false)
    }

    /// Stored storage layout version (issue #693). Deployments predating
    /// versioning are treated as `LEGACY_STORAGE_SCHEMA_VERSION`.
    pub(crate) fn get_storage_schema_version_internal(env: &Env) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey::StorageSchemaVersion)
            .unwrap_or(LEGACY_STORAGE_SCHEMA_VERSION)
    }

    /// Reject every state-changing call until `migrate` has brought the stored
    /// layout up to the version this WASM understands (issue #693).
    pub(crate) fn assert_storage_schema_current(env: &Env) {
        let stored = Self::get_storage_schema_version_internal(env);
        if stored < EXPECTED_STORAGE_SCHEMA_VERSION {
            panic!("StorageSchemaOutdated");
        }
    }

    pub(crate) fn assert_not_paused(env: &Env) {
        Self::assert_storage_schema_current(env);
        if Self::is_paused_internal(env) {
            panic!("ContractPaused");
        }
    }

    pub(crate) fn is_engagement_paused_internal(env: &Env, engagement_id: &String) -> bool {
        env.storage()
            .persistent()
            .get(&DataKey::EngagementPaused(engagement_id.clone()))
            .unwrap_or(false)
    }

    /// Per-engagement quarantine guard (issue #239). Layered on top of — not a
    /// replacement for — `assert_not_paused`: the global pause halts every
    /// engagement, this one halts a single quarantined ID.
    pub(crate) fn assert_engagement_not_paused(env: &Env, engagement_id: &String) {
        if Self::is_engagement_paused_internal(env, engagement_id) {
            panic!("{}", ERR_ENGAGEMENT_PAUSED);
        }
    }

    /// Per-function pause flag (issue #589): `true` once the admin pauses
    /// `fn_id` via `set_function_paused`, `false` by default. Read-only
    /// queries never consult this flag.
    pub(crate) fn is_function_paused_internal(env: &Env, fn_id: u32) -> bool {
        env.storage()
            .persistent()
            .get(&DataKey::Config(ConfigKey::FunctionPaused(fn_id)))
            .unwrap_or(false)
    }

    /// Guard for state-changing entry points (issue #589). Layered under the
    /// global pause: callers check `assert_not_paused` first, so the global
    /// pause still overrides everything.
    pub(crate) fn assert_function_not_paused(env: &Env, fn_id: u32) {
        if Self::is_function_paused_internal(env, fn_id) {
            panic!("FunctionPaused");
        }
    }

    pub(crate) fn is_milestone_on_hold_internal(
        env: &Env,
        engagement_id: &String,
        milestone_index: u32,
    ) -> bool {
        env.storage()
            .persistent()
            .has(&DataKey2::MilestoneHold(engagement_id.clone(), milestone_index))
    }

    /// Per-milestone compliance-hold guard (issue #492). Layered under — not a
    /// replacement for — `assert_not_paused` and `assert_engagement_not_paused`:
    /// callers check all three, and none of them clears another.
    pub(crate) fn assert_milestone_not_on_hold(
        env: &Env,
        engagement_id: &String,
        milestone_index: u32,
    ) {
        if Self::is_milestone_on_hold_internal(env, engagement_id, milestone_index) {
            panic!("{}", ERR_MILESTONE_ON_HOLD);
        }
    }


    /// Terminal engagement states — no further state transitions are possible.
    pub(crate) fn is_terminal_status(status: &EngagementStatus) -> bool {
        matches!(
            status,
            EngagementStatus::Completed | EngagementStatus::Cancelled | EngagementStatus::Expired
        )
    }





    pub(crate) fn get_platform_fee_internal(env: &Env) -> PlatformFee {
        env.storage()
            .persistent()
            .get(&DataKey::PlatformFee)
            .unwrap_or_else(|| PlatformFee {
                bps: 0,
                treasury: Self::get_admin_internal(env),
            })
    }

    /// Resolve the effective platform-fee bps for an engagement of the given
    /// `total_amount`. Walks configured fee tiers (highest threshold first)
    /// and returns the first matching tier's bps, or falls back to the base
    /// platform fee if no tier matches.
    pub(crate) fn resolve_platform_fee_bps(env: &Env, base_bps: u32, total_amount: i128) -> u32 {
        let tiers: Option<Vec<FeeTier>> = env.storage().persistent().get(&DataKey::FeeTiers);
        if let Some(tiers) = tiers {
            let len = tiers.len();
            if len > 0 {
                // Walk from highest threshold to lowest.
                let mut i = len;
                while i > 0 {
                    i -= 1;
                    let tier = tiers.get(i).unwrap();
                    if total_amount >= tier.threshold {
                        return tier.bps;
                    }
                }
            }
        }
        base_bps
    }

    /// Tier-resolved platform-fee bps for one engagement: the rate
    /// snapshotted at creation if the engagement opted into
    /// `snapshot_fee_tier` (issue #505), else `resolve_platform_fee_bps`
    /// against the live tiers. Waivers and referral discounts are applied by
    /// the caller on top of this.
    pub(crate) fn engagement_tier_bps(
        env: &Env,
        engagement_id: &String,
        base_bps: u32,
        total_amount: i128,
    ) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey2::FeeTierSnapshot(engagement_id.clone()))
            .unwrap_or_else(|| Self::resolve_platform_fee_bps(env, base_bps, total_amount))
    }

    /// Whether the admin has waived the platform fee for this engagement
    /// (issue #335).
    pub(crate) fn is_fee_waived_internal(env: &Env, engagement_id: &String) -> bool {
        env.storage()
            .persistent()
            .get(&DataKey::FeeWaived(engagement_id.clone()))
            .unwrap_or(false)
    }

    /// Platform-fee bps charged on a payout from `engagement`, shared by
    /// every confirmation and dispute-resolution path.
    ///
    /// Base-rate precedence: a fee waiver (issue #335) charges 0; otherwise a
    /// per-company override (issue #539) replaces everything below it;
    /// otherwise the per-token base (issue #479) is run through the fee tiers
    /// or the creation-time tier snapshot (issues #250, #505). The referral
    /// discount (issue #251) applies on top; the fee floor and rebate are
    /// applied later by `platform_fee_amount` and `collect_platform_fee`.
    pub(crate) fn payout_fee_bps(
        env: &Env,
        engagement_id: &String,
        engagement: &Engagement,
    ) -> u32 {
        if Self::is_fee_waived_internal(env, engagement_id) {
            return 0;
        }
        let base_bps = match env
            .storage()
            .persistent()
            .get::<DataKey2, u32>(&DataKey2::CompanyPlatformFee(engagement.company.clone()))
        {
            Some(bps) => bps,
            None => {
                let global_bps = Self::get_platform_fee_internal(env).bps;
                Self::engagement_tier_bps(
                    env,
                    engagement_id,
                    Self::token_base_bps(env, &engagement.token, global_bps),
                    engagement.total_amount,
                )
            }
        };
        let promo_bps: u32 = env
            .storage()
            .persistent()
            .get(&DataKey4::EngagementPromoDiscount(engagement_id.clone()))
            .unwrap_or(0u32);
        let effective_bps =
            Self::apply_discounts(env, base_bps, &engagement.referrer, promo_bps);
        Self::cap_by_fee_promotion(env, effective_bps)
    }

    /// Cap `bps` at the scheduled fee promotion's rate while the current ledger
    /// is inside its window (issue #758). Outside the window `bps` is returned
    /// unchanged. Fee-tier snapshots are never rewritten by a promotion.
    pub(crate) fn cap_by_fee_promotion(env: &Env, bps: u32) -> u32 {
        let promo: Option<FeePromotion> = env
            .storage()
            .persistent()
            .get(&DataKey4::FeePromotion);
        match promo {
            Some(p)
                if env.ledger().sequence() >= p.start_ledger
                    && env.ledger().sequence() < p.end_ledger =>
            {
                bps.min(p.bps)
            }
            _ => bps,
        }
    }



    /// Base platform-fee bps for an engagement's token: the per-token
    /// override if configured (issue #479), else the global `global_bps`.
    /// Fee tiers and referral discounts are applied on top by the caller.
    pub(crate) fn token_base_bps(env: &Env, token: &Address, global_bps: u32) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey2::TokenPlatformFee(token.clone()))
            .unwrap_or(global_bps)
    }

    /// Gross amount for a milestone (issue #668). Absolute plans use the exact
    /// stored amounts; percent-based engagements are unchanged.
    pub(crate) fn milestone_gross_amount(
        env: &Env,
        engagement: &Engagement,
        milestone_index: u32,
    ) -> i128 {
        let key = DataKey3::AbsoluteMilestoneAmounts(engagement.id.clone());
        if let Some(amounts) = env
            .storage()
            .persistent()
            .get::<DataKey3, Vec<i128>>(&key)
        {
            if milestone_index < amounts.len() {
                return amounts.get(milestone_index).unwrap();
            }
        }
        let milestone = engagement.milestones.get(milestone_index).unwrap();
        (engagement.total_amount * milestone.payment_percent as i128) / 100
    }

    /// Platform fee owed on `payment` at `bps` (issue #478): the bps-derived
    /// amount raised to the admin fee floor, but never above `payment`
    /// itself. Waived engagements always pay zero, floor or not.
    pub(crate) fn platform_fee_amount(
        env: &Env,
        engagement_id: &String,
        payment: i128,
        bps: u32,
    ) -> i128 {
        if Self::is_fee_waived_internal(env, engagement_id) {
            return 0;
        }
        let floor: i128 = env
            .storage()
            .persistent()
            .get(&DataKey2::PlatformFeeFloor)
            .unwrap_or(0);
        let fee = (payment * bps as i128) / 10_000;
        fee.max(floor).min(payment.max(0))
    }

    /// Risk score weights, falling back to the documented defaults.
    pub(crate) fn risk_score_weights_internal(env: &Env) -> RiskScoreWeights {
        env.storage()
            .persistent()
            .get(&DataKey2::RiskScoreWeights)
            .unwrap_or(RiskScoreWeights {
                dispute_weight: DEFAULT_RISK_DISPUTE_WEIGHT,
                replacement_weight: DEFAULT_RISK_REPLACEMENT_WEIGHT,
                extension_weight: DEFAULT_RISK_EXTENSION_WEIGHT,
            })
    }

    /// Whether `referrer` is on the admin-configured recognised referral list.
    pub(crate) fn is_recognised_referrer(env: &Env, referrer: &Address) -> bool {
        let referrers: Option<Vec<Address>> = env.storage().persistent().get(&DataKey::Referrers);
        if let Some(list) = referrers {
            for i in 0..list.len() {
                if list.get(i).unwrap() == *referrer {
                    return true;
                }
            }
        }
        false
    }

    /// Reduce the given bps by the referral discount (if the engagement's
    /// referrer is recognised) plus the promo discount (issue #759). The sum
    /// is capped at the admin's max stacked discount and the result never
    /// goes below 0.
    pub(crate) fn apply_discounts(
        env: &Env,
        bps: u32,
        referrer: &Option<Address>,
        promo_bps: u32,
    ) -> u32 {
        let mut referral_bps: u32 = 0;
        if let Some(ref_addr) = referrer {
            if Self::is_recognised_referrer(env, ref_addr) {
                referral_bps = env
                    .storage()
                    .persistent()
                    .get(&DataKey::Config(ConfigKey::ReferralDiscountBps))
                    .unwrap_or(0u32);
            }
        }
        let max_stacked: u32 = env
            .storage()
            .persistent()
            .get(&DataKey4::MaxStackedDiscountBps)
            .unwrap_or(DEFAULT_MAX_STACKED_DISCOUNT_BPS);
        let discount = referral_bps.saturating_add(promo_bps).min(max_stacked);
        bps.saturating_sub(discount)
    }

    /// `sha256` of a promo code as supplied to `create_engagement` (issue #759).
    pub(crate) fn hash_promo_code(env: &Env, code: &String) -> BytesN<32> {
        let len = code.len();
        if len == 0 || len > MAX_PROMO_CODE_LEN {
            panic!("InvalidPromoCode");
        }
        let mut buf = [0u8; MAX_PROMO_CODE_LEN as usize];
        code.copy_into_slice(&mut buf[..len as usize]);
        env.crypto()
            .sha256(&Bytes::from_slice(env, &buf[..len as usize]))
            .to_bytes()
    }

    pub(crate) fn get_ledgers_per_day_internal(env: &Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::LedgersPerDay))
            .unwrap_or(LEDGERS_PER_DAY)
    }

    pub(crate) fn get_max_proof_hash_length_internal(env: &Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::MaxProofHashLength))
            .unwrap_or(MAX_PROOF_HASH_LENGTH)
    }

    pub(crate) fn get_max_replacements_internal(env: &Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::MaxReplacements))
            .unwrap_or(DEFAULT_MAX_REPLACEMENTS)
    }




    /// Decrement the per-company active engagement count, saturating at 0.
    /// Called whenever an engagement leaves the active pool (completed,
    /// cancelled, expired, etc).
    pub(crate) fn decrement_company_active_count(env: &Env, company: &Address) {
        let active_count: u32 = env
            .storage()
            .persistent()
            .get(&DataKey::CompanyActiveCount(company.clone()))
            .unwrap_or(0u32);
        env.storage().persistent().set(
            &DataKey::CompanyActiveCount(company.clone()),
            &active_count.saturating_sub(1),
        );
    }


    // ----------------------------------------------------------
    // ISSUE #460 — WEIGHTED ARBITER VOTING
    // ----------------------------------------------------------

    /// Vote weight of the arbiter in slot `slot_index`; 1 when the engagement
    /// has no `arbiter_weights`.
    pub(crate) fn arbiter_weight(engagement: &Engagement, slot_index: u32) -> u32 {
        match &engagement.arbiter_weights {
            Some(weights) => weights.get(slot_index).unwrap(),
            None => 1,
        }
    }

    /// Sum of every arbiter's weight; `arbiters.len()` when unweighted.
    pub(crate) fn total_arbiter_weight(engagement: &Engagement) -> u32 {
        match &engagement.arbiter_weights {
            Some(weights) => {
                let mut total: u32 = 0;
                for i in 0..weights.len() {
                    total += weights.get(i).unwrap();
                }
                total
            }
            None => engagement.arbiters.len(),
        }
    }

    pub(crate) fn empty_vote_record(env: &Env) -> ArbiterVoteRecord {
        ArbiterVoteRecord {
            approve_votes: 0,
            reject_votes: 0,
            voted: Vec::new(env),
            approve_weight: 0,
            reject_weight: 0,
            approvals: Vec::new(env),
            changed: Vec::new(env),
            rationale_hashes: Vec::new(env),
        }
    }

    // ----------------------------------------------------------
    // ISSUE #463 — ARBITER VOTE DELEGATION
    // ----------------------------------------------------------

    /// Resolve the arbiter slot a voting `caller` acts for: the caller's own
    /// slot if they are an arbiter, otherwise the slot of the arbiter who has
    /// named them as vote delegate on this engagement. Returns the slot's
    /// arbiter address and index; panics `"unauthorized"` if neither applies.
    pub(crate) fn resolve_voting_arbiter(
        env: &Env,
        engagement: &Engagement,
        engagement_id: &String,
        caller: &Address,
    ) -> (Address, u32) {
        for i in 0..engagement.arbiters.len() {
            if engagement.arbiters.get(i).unwrap() == *caller {
                return (caller.clone(), i);
            }
        }
        for i in 0..engagement.arbiters.len() {
            let arbiter = engagement.arbiters.get(i).unwrap();
            let delegate: Option<Address> = env.storage().persistent().get(
                &DataKey2::ArbiterVoteDelegate(engagement_id.clone(), arbiter.clone()),
            );
            if delegate.as_ref() == Some(caller) {
                return (arbiter, i);
            }
        }
        panic!("{}", ERR_UNAUTHORIZED);
    }

    // ----------------------------------------------------------
    // ISSUE #461 — MILESTONE PREREQUISITES
    // ----------------------------------------------------------

    /// Panics unless every prerequisite index is in range and the
    /// prerequisite graph has no cycle (a self-reference counts as a cycle).
    pub(crate) fn validate_milestone_prerequisites(milestones: &Vec<Milestone>) {
        let n = milestones.len();
        for i in 0..n {
            let prereqs = milestones.get(i).unwrap().prerequisites;
            for j in 0..prereqs.len() {
                if prereqs.get(j).unwrap() >= n {
                    panic!("InvalidPrerequisiteIndex: milestone {}", i);
                }
            }
        }

        // Kahn's algorithm: repeatedly retire milestones whose prerequisites
        // are all retired. If a pass retires nothing while some remain, the
        // remainder contains a cycle. n ≤ DEFAULT_MAX_MILESTONES, so the
        // fixed-size bitmap and O(n³) worst case are both trivially bounded.
        let mut done = [false; DEFAULT_MAX_MILESTONES as usize];
        let mut remaining = n;
        while remaining > 0 {
            let mut progressed = false;
            for i in 0..n {
                if done[i as usize] {
                    continue;
                }
                let prereqs = milestones.get(i).unwrap().prerequisites;
                if (0..prereqs.len()).all(|j| done[prereqs.get(j).unwrap() as usize]) {
                    done[i as usize] = true;
                    remaining -= 1;
                    progressed = true;
                }
            }
            if !progressed {
                panic!("PrerequisiteCycle");
            }
        }
    }

    /// Panics `"PreviousMilestoneNotComplete"` unless every prerequisite of
    /// `milestone` is `Confirmed` or `Resolved`.
    pub(crate) fn assert_prerequisites_complete(engagement: &Engagement, milestone: &Milestone) {
        if !Self::prerequisites_complete(engagement, milestone) {
            panic!("PreviousMilestoneNotComplete");
        }
    }

    /// Whether every prerequisite of `milestone` is `Confirmed` or `Resolved`.
    pub(crate) fn prerequisites_complete(engagement: &Engagement, milestone: &Milestone) -> bool {
        milestone.prerequisites.iter().all(|idx| {
            let status = engagement.milestones.get(idx).unwrap().status;
            status == MilestoneStatus::Confirmed || status == MilestoneStatus::Resolved
        })
    }

    // ----------------------------------------------------------
    // ISSUE #462 — SPLIT-VOTE WITHHELD ESCROW
    // ----------------------------------------------------------

    // ----------------------------------------------------------
    // ISSUES #578 / #671 / #672 — ESCROW AND TOKEN AGGREGATES
    // ----------------------------------------------------------

    /// Add `delta` to a per-token running total stored under `key`,
    /// clamped at zero so it is never negative.
    pub(crate) fn add_token_aggregate(env: &Env, key: DataKey3, delta: i128) {
        let current: i128 = env.storage().persistent().get(&key).unwrap_or(0);
        let updated = current.saturating_add(delta).max(0);
        env.storage().persistent().set(&key, &updated);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
    }

    /// Return the allowlisted-token lifecycle status for `token` (issue #681).
    /// Tokens that were never touched report `Allowed` so the allowlist flag
    /// stays authoritative when no status write ever happened.
    pub(crate) fn get_token_status_internal(env: &Env, token: &Address) -> TokenStatus {
        env.storage()
            .persistent()
            .get(&DataKey3::TokenStatus(token.clone()))
            .unwrap_or(TokenStatus::Allowed)
    }

    /// Persist the allowlisted-token lifecycle status (issue #681).
    pub(crate) fn set_token_status_internal(env: &Env, token: &Address, status: &TokenStatus) {
        let key = DataKey3::TokenStatus(token.clone());
        env.storage().persistent().set(&key, status);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
    }

    /// Return the admin-configured per-token TVL cap for `token` (issue #679).
    /// `None` means unlimited.
    pub(crate) fn get_token_tvl_cap_internal(env: &Env, token: &Address) -> Option<i128> {
        let caps: Map<Address, i128> = env
            .storage()
            .persistent()
            .get(&DataKey::Config(ConfigKey::TokenTvlCaps))
            .unwrap_or_else(|| Map::new(env));
        caps.get(token.clone())
    }

    /// Return the admin-configured per-token maximum outflow limit in stroops
    /// (issue #690). `0` means unlimited / disabled.
    pub(crate) fn get_token_outflow_limit_internal(env: &Env, token: &Address) -> i128 {
        let limits: Map<Address, i128> = env
            .storage()
            .persistent()
            .get(&DataKey::Config(ConfigKey::TokenOutflowLimits))
            .unwrap_or_else(|| Map::new(env));
        limits.get(token.clone()).unwrap_or(0)
    }

    /// Return the rolling-window outflow state for `token` (issue #690).
    pub(crate) fn get_circuit_state_internal(env: &Env, token: &Address) -> CircuitBreakerState {
        env.storage()
            .persistent()
            .get(&DataKey3::TokenCircuitBreaker(token.clone()))
            .unwrap_or(CircuitBreakerState {
                window_start_ledger: env.ledger().sequence(),
                window_outflow: 0,
                tripped: false,
            })
    }

    /// Persist the rolling-window outflow state for `token` (issue #690).
    pub(crate) fn save_circuit_state_internal(env: &Env, token: &Address, state: &CircuitBreakerState) {
        let key = DataKey3::TokenCircuitBreaker(token.clone());
        env.storage().persistent().set(&key, state);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
    }

    /// Per-token outflow circuit breaker (issue #690): enforce the
    /// admin-configured per-token outflow limit over the rolling ledger
    /// window. Once the limit is hit, further transfers out of escrow panic
    /// with reason `CircuitBreaker` and the token auto-pauses.
    pub(crate) fn enforce_outflow_limit(env: &Env, token: &Address, amount: i128) {
        let limit = Self::get_token_outflow_limit_internal(env, token);
        if limit <= 0 || amount <= 0 {
            return;
        }
        let mut state = Self::get_circuit_state_internal(env, token);
        if state.tripped {
            panic!("{}", ERR_CIRCUIT_BREAKER);
        }
        let now = env.ledger().sequence();
        if now >= state.window_start_ledger.saturating_add(DEFAULT_CIRCUIT_BREAKER_WINDOW_LEDGERS) {
            state.window_start_ledger = now;
            state.window_outflow = 0;
        }
        let projected = state.window_outflow.saturating_add(amount);
        if projected > limit {
            state.tripped = true;
            Self::save_circuit_state_internal(env, token, &state);
            env.events().publish(
                (Symbol::new(env, "circuit_breaker_tripped"), token.clone()),
                (limit, projected),
            );
            panic!("{}", ERR_CIRCUIT_BREAKER);
        }
        state.window_outflow = projected;
        Self::save_circuit_state_internal(env, token, &state);
    }

    /// The single choke point for escrow entering or leaving an engagement
    /// (issues #578, #671): moves the engagement's own escrow balance and the
    /// token's running total (`get_token_tvl`) together. Call it wherever
    /// tokens are added to or taken out of an engagement's escrow — funding,
    /// top-up, every payout and every refund.
    ///
    /// The per-engagement balance is deliberately not clamped, so an
    /// over-draw shows up in `check_escrow_invariants` instead of being
    /// hidden.
    pub(crate) fn adjust_escrow(env: &Env, engagement_id: &String, token: &Address, delta: i128) {
        if delta > 0 {
            // Issue #679: funding must not push a token's TVL past the
            // admin-configured cap.
            if let Some(cap) = Self::get_token_tvl_cap_internal(env, token) {
                let tvl: i128 = env
                    .storage()
                    .persistent()
                    .get(&DataKey3::TokenLocked(token.clone()))
                    .unwrap_or(0);
                if tvl.saturating_add(delta) > cap {
                    panic!("{}", ERR_TOKEN_TVL_CAP_EXCEEDED);
                }
            }
        }
        if delta < 0 {
            // Issue #690: outflows are bounded by the per-token circuit breaker.
            Self::enforce_outflow_limit(env, token, delta.abs());
        }
        // Issue #782: keep the engagement's department usage in step with its
        // escrow, enforcing the department budget on funding.
        if let Some((company, department)) = env
            .storage()
            .persistent()
            .get::<_, (Address, String)>(&DataKey4::EngagementDepartment(engagement_id.clone()))
        {
            Self::apply_department_usage(env, &company, &department, token, delta);
        }
        let key = DataKey3::EscrowBalance(engagement_id.clone());
        let balance: i128 = env.storage().persistent().get(&key).unwrap_or(0);
        env.storage()
            .persistent()
            .set(&key, &balance.saturating_add(delta));
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
        Self::add_token_aggregate(env, DataKey3::TokenLocked(token.clone()), delta);
    }

    /// Issue #782: apply `delta` of escrow to a company department's live
    /// usage for `token`. Funding that would take usage above the department's
    /// budget cap panics. Usage is tracked even when no cap is set, so a cap
    /// added later reflects the escrow already held.
    pub(crate) fn apply_department_usage(
        env: &Env,
        company: &Address,
        department: &String,
        token: &Address,
        delta: i128,
    ) {
        let usage_key =
            DataKey4::DepartmentUsage(company.clone(), department.clone(), token.clone());
        let usage: i128 = env.storage().persistent().get(&usage_key).unwrap_or(0);
        let updated = usage.saturating_add(delta).max(0);
        if delta > 0 {
            let budget_key =
                DataKey4::DepartmentBudget(company.clone(), department.clone(), token.clone());
            if let Some(cap) = env.storage().persistent().get::<_, i128>(&budget_key) {
                if updated > cap {
                    panic!("{}", ERR_DEPARTMENT_BUDGET_EXCEEDED);
                }
            }
        }
        env.storage().persistent().set(&usage_key, &updated);
        env.storage()
            .persistent()
            .extend_ttl(&usage_key, 100_000, 6_300_000);
    }

    /// Record `amount` of escrow refunded to the company without being added
    /// to `released_amount` (issue #671).
    pub(crate) fn record_escrow_refund(env: &Env, engagement_id: &String, amount: i128) {
        if amount <= 0 {
            return;
        }
        let key = DataKey3::EngagementRefunded(engagement_id.clone());
        let refunded: i128 = env.storage().persistent().get(&key).unwrap_or(0);
        env.storage().persistent().set(&key, &(refunded + amount));
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
    }

    /// Cumulative refund recorded by `record_escrow_refund` (issue #671).
    pub(crate) fn escrow_refunded_internal(env: &Env, engagement_id: &String) -> i128 {
        env.storage()
            .persistent()
            .get(&DataKey3::EngagementRefunded(engagement_id.clone()))
            .unwrap_or(0)
    }

    /// Running total of pooled company balances per token (issue #472 pots),
    /// tracked separately from engagement escrow. Read via
    /// `get_token_pooled_balance`.
    pub(crate) fn add_token_pooled(env: &Env, token: &Address, delta: i128) {
        Self::add_token_aggregate(env, DataKey3::TokenPooled(token.clone()), delta);
    }

    /// Refund to the company any milestone share withheld by split-vote
    /// resolutions. Call whenever an engagement transitions to `Completed`;
    /// a no-op for engagements that never had a split resolution. Cancel and
    /// expiry need no call because they already refund
    /// `total_amount - released_amount`, which includes the withheld amount.
    ///
    /// The refund is added to `released_amount` so `total_amount -
    /// released_amount` keeps reporting the true escrow balance, and is capped
    /// at that balance so it can never over-draw escrow and block completion.
    pub(crate) fn refund_split_withheld(
        env: &Env,
        engagement_id: &String,
        engagement: &mut Engagement,
    ) {
        let key = DataKey2::SplitWithheld(engagement_id.clone());
        let recorded: i128 = env.storage().persistent().get(&key).unwrap_or(0);
        if recorded <= 0 {
            return;
        }
        env.storage().persistent().remove(&key);
        let withheld = recorded.min(engagement.total_amount - engagement.released_amount);
        if withheld <= 0 {
            return;
        }
        engagement.released_amount += withheld;
        // Issue #578: escrow shrank by the refunded remainder.
        Self::adjust_escrow(env, engagement_id, &engagement.token, -withheld);
        token::Client::new(env, &engagement.token).transfer(
            &env.current_contract_address(),
            &engagement.company,
            &withheld,
        );
        env.events().publish(
            (
                soroban_sdk::Symbol::new(env, "split_withheld_refunded"),
                engagement_id.clone(),
            ),
            withheld,
        );
    }

    /// Candidate referrer `(address, bps)` attached to an engagement at
    /// creation, if any (issue #752).
    pub(crate) fn candidate_referrer_of(env: &Env, engagement_id: &String) -> Option<(Address, u32)> {
        env.storage()
            .persistent()
            .get(&DataKey4::EngagementCandidateReferrer(engagement_id.clone()))
    }

    // ----------------------------------------------------------
    // ISSUE #56 — CO-RECRUITER SPLIT PAYOUT
    // ----------------------------------------------------------

    /// Distribute the net payment (after platform / arbiter fee) between the
    /// primary recruiter and the optional co-recruiter.
    ///
    /// When `co_recruiter` is `Some`, the primary receives
    /// `net * split_bps / 10_000` and the co-recruiter receives the remainder.
    /// When `co_recruiter` is `None` the full net amount goes to the recruiter.
    ///
    /// When `apply_payout_preference` is `true`, each payee's share is routed
    /// through `pay_recruiter_share`, swapping it into their preferred payout
    /// token if one is set and a swap adapter is configured (issue #458).
    ///
    /// On a `pull_payouts` engagement (issue #547) each share is credited to
    /// the payee's claimable balance in the escrow token instead, so nothing
    /// is transferred and no payout token preference is applied.
    ///
    /// Transferred shares go to each payee's payout destination when one is
    /// set (issue #548); credited shares are sent there by `claim_payouts`.
    pub(crate) fn distribute_recruiter_payout(
        env: &Env,
        engagement: &Engagement,
        net_payment: i128,
        token_client: &token::Client,
        apply_payout_preference: bool,
    ) {
        Self::distribute_recruiter_payout_for(
            env,
            engagement,
            net_payment,
            token_client,
            apply_payout_preference,
            false,
        );
    }

    /// Same as [`Self::distribute_recruiter_payout`]; `is_placement` marks a
    /// Placement payout, the only kind that pays the candidate referrer
    /// (issue #752). Retention and Retainer payouts pass `false`.
    pub(crate) fn distribute_recruiter_payout_for(
        env: &Env,
        engagement: &Engagement,
        mut net_payment: i128,
        token_client: &token::Client,
        apply_payout_preference: bool,
        is_placement: bool,
    ) {
        // Issue #670: route the configured share of each recruiter payout to
        // the withholding address. This runs after platform / arbiter fees
        // (callers pass the net amount) and before the recruiter split, so it
        // applies on every payout path: confirm, auto-confirm, dispute,
        // streaming and pull payouts.
        if let Some(address) = &engagement.withholding_address {
            let amount = net_payment
                .checked_mul(engagement.withholding_bps as i128)
                .map(|v| v / FULL_SPLIT_BPS as i128)
                .unwrap_or(0)
                .min(net_payment.max(0));
            if amount > 0 {
                token_client.transfer(&env.current_contract_address(), address, &amount);
                env.events().publish(
                    (
                        soroban_sdk::Symbol::new(env, "withholding_transferred"),
                        engagement.id.clone(),
                    ),
                    (address.clone(), amount),
                );
                // Issue #803: attribute the withheld amount to the recruiters
                // whose shares it came out of, for tax reporting.
                Self::record_withholding(env, engagement, address, amount);
            }
            net_payment -= amount;
        }
        // Issue #752: a candidate referrer takes its share of what remains
        // after platform fee and withholding, on Placement payouts only.
        if is_placement {
            if let Some((referrer, bps)) = Self::candidate_referrer_of(env, &engagement.id) {
                let amount = net_payment
                    .checked_mul(bps as i128)
                    .map(|v| v / FULL_SPLIT_BPS as i128)
                    .unwrap_or(0)
                    .min(net_payment.max(0));
                if amount > 0 {
                    Self::pay_or_credit_recruiter(env, engagement, token_client, &referrer, amount);
                    env.events().publish(
                        (
                            soroban_sdk::Symbol::new(env, "candidate_referral_paid"),
                            engagement.id.clone(),
                        ),
                        (referrer, amount),
                    );
                    net_payment -= amount;
                }
            }
        }
        let pull = Self::is_pull_payouts_internal(env, &engagement.id);
        let pay = |recipient: &Address, amount: i128| {
            if pull {
                Self::credit_claimable_payout(
                    env,
                    &engagement.id,
                    recipient,
                    &token_client.address,
                    amount,
                );
            } else if apply_payout_preference {
                Self::pay_recruiter_share(env, token_client, recipient, amount);
            } else {
                Self::transfer_recruiter_payout(env, token_client, recipient, amount);
            }
        };
        // N-way split shares that round to zero are skipped; the co-recruiter
        // and single-recruiter paths pay every share, as before.
        let skip_empty = engagement.recruiter_splits.is_some();
        for (recipient, amount) in Self::recruiter_shares(env, engagement, net_payment).iter() {
            if !skip_empty || amount > 0 {
                pay(&recipient, amount);
            }
        }
    }

    /// Split `amount` between the engagement's recruiters, in payment order.
    ///
    /// - Issue #574 N-way split: each entry gets `amount * bps / 10 000`;
    ///   integer-division dust is credited to the primary recruiter (appended
    ///   as its own entry when the primary is not in the split) so the shares
    ///   sum to `amount` exactly.
    /// - Issue #56 co-recruiter: the primary gets
    ///   `amount * recruiter_split_bps / 10 000`, the co-recruiter the rest.
    /// - Otherwise the primary recruiter gets everything.
    ///
    /// Used both to pay recruiter payouts and to attribute withholding to the
    /// same recruiters (issue #803), so the two can never disagree.
    pub(crate) fn recruiter_shares(
        env: &Env,
        engagement: &Engagement,
        amount: i128,
    ) -> Vec<(Address, i128)> {
        let mut shares: Vec<(Address, i128)> = Vec::new(env);
        if let Some(splits) = &engagement.recruiter_splits {
            let mut allocated = 0i128;
            let mut primary_index: Option<u32> = None;
            for i in 0..splits.len() {
                let (recipient, bps) = splits.get(i).unwrap();
                let share = (amount * bps as i128) / (FULL_SPLIT_BPS as i128);
                allocated += share;
                if recipient == engagement.recruiter.clone() {
                    primary_index = Some(shares.len());
                }
                shares.push_back((recipient, share));
            }
            let dust = amount - allocated;
            match primary_index {
                Some(idx) => {
                    let (recipient, share) = shares.get(idx).unwrap();
                    shares.set(idx, (recipient, share + dust));
                }
                None => shares.push_back((engagement.recruiter.clone(), dust)),
            }
            return shares;
        }

        match &engagement.co_recruiter {
            Some(co_recruiter) => {
                let split = engagement.recruiter_split_bps as i128;
                let primary_share = (amount * split) / (FULL_SPLIT_BPS as i128);
                shares.push_back((engagement.recruiter.clone(), primary_share));
                shares.push_back((co_recruiter.clone(), amount - primary_share));
            }
            None => shares.push_back((engagement.recruiter.clone(), amount)),
        }
        shares
    }

    // ----------------------------------------------------------
    // MERKLE PROOF HELPERS (issue #486)
    // ----------------------------------------------------------

    /// Hash one Merkle tree level: `sha256(min(a, b) || max(a, b))`.
    ///
    /// Pairs are sorted before hashing (the OpenZeppelin `MerkleProof`
    /// convention), so a proof is just the list of sibling hashes and needs
    /// no left/right position flags.
    pub(crate) fn merkle_hash_pair(env: &Env, a: &BytesN<32>, b: &BytesN<32>) -> BytesN<32> {
        let a_arr = a.to_array();
        let b_arr = b.to_array();
        let (first, second) = if a_arr <= b_arr { (a_arr, b_arr) } else { (b_arr, a_arr) };
        let mut data = Bytes::from_array(env, &first);
        data.extend_from_array(&second);
        env.crypto().sha256(&data).to_bytes()
    }

    /// Recompute a Merkle root from `leaf` and its sibling path and compare it
    /// with `root` (issue #486). Returns `false` for a path longer than
    /// [`MAX_MERKLE_PROOF_DEPTH`] rather than hashing an unbounded input.
    pub(crate) fn merkle_verify(
        env: &Env,
        root: &BytesN<32>,
        leaf: &BytesN<32>,
        proof: &Vec<BytesN<32>>,
    ) -> bool {
        if proof.len() > MAX_MERKLE_PROOF_DEPTH {
            return false;
        }
        let mut computed = leaf.clone();
        for sibling in proof.iter() {
            computed = Self::merkle_hash_pair(env, &computed, &sibling);
        }
        computed == *root
    }

    /// Render a Merkle root as the `proof_hash` string stored on the milestone:
    /// [`MERKLE_ROOT_PROOF_PREFIX`] followed by 64 lowercase hex characters
    /// (issue #486). Keeping `proof_hash` non-empty means every downstream
    /// check that keys off it (resubmission detection, duplicate detection,
    /// disputes, views) treats a root exactly like a single hash.
    pub(crate) fn merkle_root_proof_hash(env: &Env, root: &BytesN<32>) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        const PREFIX_LEN: usize = MERKLE_ROOT_PROOF_PREFIX.len();
        let mut buf = [0u8; PREFIX_LEN + 64];
        buf[..PREFIX_LEN].copy_from_slice(MERKLE_ROOT_PROOF_PREFIX.as_bytes());
        for (i, byte) in root.to_array().iter().enumerate() {
            buf[PREFIX_LEN + i * 2] = HEX[(byte >> 4) as usize];
            buf[PREFIX_LEN + i * 2 + 1] = HEX[(byte & 0x0f) as usize];
        }
        String::from_bytes(env, &buf)
    }


    /// Return the admin-wide maximum engagement amount in stroops; `0`
    /// disables the cap (issue #680).
    pub(crate) fn get_max_amount_internal(env: &Env) -> i128 {
        env.storage()
            .persistent()
            .get(&DataKey::Config(ConfigKey::MaxEngagementAmount))
            .unwrap_or(0)
    }


    /// Return the per-token maximum engagement amount override for `token`
    /// (issue #680). `None` means the admin-wide value applies.
    pub(crate) fn get_token_max_amount_internal(env: &Env, token: &Address) -> Option<i128> {
        let overrides: Map<Address, i128> = env
            .storage()
            .persistent()
            .get(&DataKey::Config(ConfigKey::TokenMaxAmounts))
            .unwrap_or_else(|| Map::new(env));
        overrides.get(token.clone())
    }
}
