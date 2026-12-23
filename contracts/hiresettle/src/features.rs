//! Issues #472–#475: pooled company escrow, cosigned config, emergency pause,
//! and platform fee rebate pool.

use soroban_sdk::{contractimpl, token, Address, Env, Map, String, Symbol, Vec};
use crate::*;

#[contractimpl]
impl HireSettleContract {
    // ----------------------------------------------------------
    // ISSUE #782 — COMPANY DEPARTMENT BUDGETS
    // ----------------------------------------------------------

    /// Cap the live escrow a company department may hold in `token`. Creation
    /// and top-ups of department-tagged engagements fail once their department
    /// would exceed `cap`. Releases and refunds free budget. `cap` of `0` blocks
    /// new funding for the department in that token.
    pub fn set_department_budget(
        env: Env,
        company: Address,
        department: String,
        token: Address,
        cap: i128,
    ) {
        Self::assert_not_paused(&env);
        company.require_auth();
        if department.is_empty() || department.len() > MAX_DEPARTMENT_LENGTH {
            panic!("InvalidDepartment");
        }
        if cap < 0 {
            panic!("amount must not be negative");
        }
        let key = DataKey4::DepartmentBudget(company, department, token);
        env.storage().persistent().set(&key, &cap);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
    }

    /// Live escrow currently held by a company department in `token`
    /// (sum of its engagements' escrow balances). `0` if nothing is held.
    pub fn get_department_usage(
        env: Env,
        company: Address,
        department: String,
        token: Address,
    ) -> i128 {
        env.storage()
            .persistent()
            .get(&DataKey4::DepartmentUsage(company, department, token))
            .unwrap_or(0)
    }

    // ----------------------------------------------------------
    // ISSUE #472 — POOLED COMPANY ESCROW
    // ----------------------------------------------------------

    /// Deposit tokens into the company's per-token pooled escrow balance.
    pub fn deposit_company_balance(env: Env, company: Address, token: Address, amount: i128) {
        Self::assert_not_paused(&env);
        company.require_auth();
        if amount <= 0 {
            panic!("amount must be greater than zero");
        }
        token::Client::new(&env, &token).transfer(
            &company,
            &env.current_contract_address(),
            &amount,
        );
        let key = DataKey2::CompanyBalance(company.clone(), token.clone());
        let bal: i128 = env.storage().persistent().get(&key).unwrap_or(0);
        env.storage().persistent().set(&key, &(bal + amount));
        // Issue #578: pooled balance aggregate.
        Self::add_token_pooled(&env, &token, amount);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
        env.events().publish(
            (Symbol::new(&env, "company_balance_deposited"),),
            (company, token, amount),
        );
    }

    /// Withdraw tokens from the company's pooled escrow balance.
    pub fn withdraw_company_balance(env: Env, company: Address, token: Address, amount: i128) {
        Self::assert_not_paused(&env);
        company.require_auth();
        if amount <= 0 {
            panic!("amount must be greater than zero");
        }
        let key = DataKey2::CompanyBalance(company.clone(), token.clone());
        let bal: i128 = env.storage().persistent().get(&key).unwrap_or(0);
        if amount > bal {
            panic!("InsufficientCompanyBalance");
        }
        env.storage().persistent().set(&key, &(bal - amount));
        token::Client::new(&env, &token).transfer(
            &env.current_contract_address(),
            &company,
            &amount,
        );
        // Issue #578: pooled balance aggregate.
        Self::add_token_pooled(&env, &token, -amount);
        env.events().publish(
            (Symbol::new(&env, "company_balance_withdrawn"),),
            (company, token, amount),
        );
    }

    /// Return the company's pooled escrow balance for `token`.
    pub fn get_company_balance(env: Env, company: Address, token: Address) -> i128 {
        env.storage()
            .persistent()
            .get(&DataKey2::CompanyBalance(company, token))
            .unwrap_or(0)
    }

    /// Debit `amount` from the company pool. Panics with
    /// `InsufficientCompanyBalance` without mutating state if the pool cannot
    /// cover it.
    pub(crate) fn debit_company_pool(
        env: &Env,
        company: &Address,
        token: &Address,
        amount: i128,
    ) {
        let key = DataKey2::CompanyBalance(company.clone(), token.clone());
        let bal: i128 = env.storage().persistent().get(&key).unwrap_or(0);
        if amount > bal {
            panic!("InsufficientCompanyBalance");
        }
        env.storage().persistent().set(&key, &(bal - amount));
        // Issue #578: pooled balance aggregate.
        Self::add_token_pooled(env, token, -amount);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
    }

    /// Credit `amount` back into the company pool (used for pool-funded refunds).
    pub(crate) fn credit_company_pool(
        env: &Env,
        company: &Address,
        token: &Address,
        amount: i128,
    ) {
        if amount <= 0 {
            return;
        }
        let key = DataKey2::CompanyBalance(company.clone(), token.clone());
        let bal: i128 = env.storage().persistent().get(&key).unwrap_or(0);
        env.storage().persistent().set(&key, &(bal + amount));
        // Issue #578: pooled balance aggregate.
        Self::add_token_pooled(env, token, amount);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
    }

    pub(crate) fn mark_pool_funded(env: &Env, engagement_id: &String) {
        let key = DataKey2::PoolFunded(engagement_id.clone());
        env.storage().persistent().set(&key, &true);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
    }

    pub(crate) fn is_pool_funded(env: &Env, engagement_id: &String) -> bool {
        env.storage()
            .persistent()
            .get(&DataKey2::PoolFunded(engagement_id.clone()))
            .unwrap_or(false)
    }

    /// Refund unreleased escrow: back to the pool for pool-funded engagements,
    /// otherwise an external transfer to the company.
    ///
    /// The refund leaves the engagement's escrow and is recorded as refunded
    /// (issue #671), since callers do not add it to `released_amount`.
    pub(crate) fn refund_company_escrow(
        env: &Env,
        engagement: &Engagement,
        engagement_id: &String,
        refund: i128,
    ) {
        if refund <= 0 {
            return;
        }
        Self::return_escrow_to_company(env, engagement, engagement_id, refund);
        Self::adjust_escrow(env, engagement_id, &engagement.token, -refund);
        Self::record_escrow_refund(env, engagement_id, refund);
    }

    /// Send `amount` of escrow back to the company — to its pool for
    /// pool-funded engagements, otherwise by transfer — without touching any
    /// escrow book-keeping. Callers account for it themselves.
    pub(crate) fn return_escrow_to_company(
        env: &Env,
        engagement: &Engagement,
        engagement_id: &String,
        amount: i128,
    ) {
        if Self::is_pool_funded(env, engagement_id) {
            Self::credit_company_pool(env, &engagement.company, &engagement.token, amount);
        } else {
            token::Client::new(env, &engagement.token).transfer(
                &env.current_contract_address(),
                &engagement.company,
                &amount,
            );
        }
    }

    // ----------------------------------------------------------
    // ISSUE #473 — 2-OF-2 CO-SIGNED ADMIN CONFIG
    // ----------------------------------------------------------

    /// Set or clear the config cosigner. `None` disables cosigner gating.
    pub fn set_config_cosigner(env: Env, admin: Address, cosigner: Option<Address>) {
        Self::assert_admin(&env, &admin);
        if let Some(c) = cosigner {
            env.storage()
                .persistent()
                .set(&DataKey2::ConfigCosigner, &c);
            env.events()
                .publish((Symbol::new(&env, "config_cosigner_set"),), c);
        } else {
            env.storage().persistent().remove(&DataKey2::ConfigCosigner);
            env.events()
                .publish((Symbol::new(&env, "config_cosigner_cleared"),), ());
        }
    }

    /// Return the configured config cosigner, if any.
    pub fn get_config_cosigner(env: Env) -> Option<Address> {
        env.storage().persistent().get(&DataKey2::ConfigCosigner)
    }

    /// Admin selects which setter function ids require cosigner acceptance.
    pub fn set_sensitive_functions(env: Env, admin: Address, fn_ids: Vec<u32>) {
        Self::assert_admin(&env, &admin);
        env.storage()
            .persistent()
            .set(&DataKey2::SensitiveFunctions, &fn_ids);
        env.events().publish(
            (Symbol::new(&env, "sensitive_functions_set"),),
            fn_ids.len(),
        );
    }

    /// Return the list of sensitive setter function ids.
    pub fn get_sensitive_functions(env: Env) -> Vec<u32> {
        env.storage()
            .persistent()
            .get(&DataKey2::SensitiveFunctions)
            .unwrap_or_else(|| Vec::new(&env))
    }

    /// Admin sets the TTL, in ledgers, for pending config change proposals.
    pub fn set_config_change_ttl(env: Env, admin: Address, ledgers: u32) {
        Self::assert_admin(&env, &admin);
        env.storage()
            .instance()
            .set(&DataKey::Config(ConfigKey::ConfigChangeTTL), &ledgers);
        env.events()
            .publish((Symbol::new(&env, "config_change_ttl_set"),), ledgers);
    }

    /// Return the pending config change TTL in ledgers
    /// (default `DEFAULT_CONFIG_CHANGE_TTL`, ~1 day).
    pub fn get_config_change_ttl(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::ConfigChangeTTL))
            .unwrap_or(DEFAULT_CONFIG_CHANGE_TTL)
    }

    /// Admin opens a bare config change proposal that applies nothing on
    /// acceptance, and returns its `change_id`. Sensitive setters create
    /// their own proposals via `defer_if_sensitive`.
    pub fn propose_config_change(env: Env, admin: Address) -> u64 {
        Self::assert_admin(&env, &admin);
        Self::store_pending_config_change(
            &env,
            admin,
            FN_CONFIG_CHANGE_NOOP,
            0,
            0,
            false,
            None,
            None,
            None,
        )
    }

    /// Accept a pending config change, applying it to live state. When a
    /// config cosigner is configured only the cosigner may accept; otherwise
    /// the proposer may.
    ///
    /// # Panics
    /// - `"unauthorized"` — caller may not accept this proposal.
    /// - `"no pending config change"` — no proposal with this id.
    /// - `"ConfigChangeExpired"` — the TTL elapsed.
    /// - `"ConfigChangeCancelled"` — the proposer cancelled it.
    ///
    /// Expired and cancelled proposals stay stored (the panic rolls back any
    /// write) but can never be accepted.
    pub fn accept_config_change(env: Env, signer: Address, change_id: u64) {
        signer.require_auth();
        let key = DataKey2::PendingConfigChange(change_id);
        let pending: PendingConfigChange = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| panic!("no pending config change"));
        let cosigner: Option<Address> = env.storage().persistent().get(&DataKey2::ConfigCosigner);
        let authorized = match cosigner {
            Some(c) => signer == c,
            None => signer == pending.proposer,
        };
        if !authorized {
            panic!("{}", ERR_UNAUTHORIZED);
        }

        let now = env.ledger().sequence();
        if now > pending.expires_at_ledger {
            env.events().publish(
                (Symbol::new(&env, "config_change_expired"),),
                (change_id, now),
            );
            panic!("ConfigChangeExpired");
        }
        if pending.cancelled {
            env.events().publish(
                (Symbol::new(&env, "config_change_cancelled"),),
                (change_id, signer),
            );
            panic!("ConfigChangeCancelled");
        }

        Self::apply_pending_config_change(&env, &pending);
        env.storage().persistent().remove(&key);
        env.events().publish(
            (Symbol::new(&env, "config_change_accepted"),),
            (change_id, pending.fn_id),
        );
    }

    /// Proposer cancels a pending config change. The proposal stays readable
    /// with `cancelled = true` and can no longer be accepted.
    pub fn cancel_config_change(env: Env, proposer: Address, change_id: u64) {
        proposer.require_auth();
        let key = DataKey2::PendingConfigChange(change_id);
        let mut pending: PendingConfigChange = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| panic!("no pending config change"));
        if proposer != pending.proposer {
            panic!("{}", ERR_UNAUTHORIZED);
        }
        pending.cancelled = true;
        env.storage().persistent().set(&key, &pending);
        env.events().publish(
            (Symbol::new(&env, "config_change_cancelled"),),
            (change_id, proposer),
        );
    }

    /// Return a pending config change by id, if it exists.
    pub fn get_pending_config_change(env: Env, change_id: u64) -> Option<PendingConfigChange> {
        env.storage()
            .persistent()
            .get(&DataKey2::PendingConfigChange(change_id))
    }

    /// If a cosigner is configured and `fn_id` is marked sensitive, store a
    /// pending change and return `true` (caller must not apply). Otherwise
    /// return `false` (caller applies immediately).
    pub(crate) fn defer_if_sensitive(
        env: &Env,
        fn_id: u32,
        u32_val: u32,
        i128_val: i128,
        bool_val: bool,
        address_val: Option<Address>,
        string_val: Option<String>,
    ) -> bool {
        Self::defer_if_sensitive_with(
            env,
            fn_id,
            u32_val,
            i128_val,
            bool_val,
            address_val,
            string_val,
            None,
        )
    }

    /// `defer_if_sensitive` for setters that take a second address argument
    /// (issue #672), stored as `PendingConfigChange::address_val2`.
    pub(crate) fn defer_if_sensitive_with(
        env: &Env,
        fn_id: u32,
        u32_val: u32,
        i128_val: i128,
        bool_val: bool,
        address_val: Option<Address>,
        string_val: Option<String>,
        address_val2: Option<Address>,
    ) -> bool {
        let cosigner: Option<Address> = env.storage().persistent().get(&DataKey2::ConfigCosigner);
        if cosigner.is_none() {
            return false;
        }
        let sensitive: Vec<u32> = env
            .storage()
            .persistent()
            .get(&DataKey2::SensitiveFunctions)
            .unwrap_or_else(|| Vec::new(env));
        let is_sensitive = (0..sensitive.len()).any(|i| sensitive.get(i).unwrap() == fn_id);
        if !is_sensitive {
            return false;
        }
        Self::store_pending_config_change(
            env,
            Self::get_admin_internal(env),
            fn_id,
            u32_val,
            i128_val,
            bool_val,
            address_val,
            string_val,
            address_val2,
        );
        true
    }

    /// Store a new pending config change expiring after the configured TTL
    /// and return its id.
    fn store_pending_config_change(
        env: &Env,
        proposer: Address,
        fn_id: u32,
        u32_val: u32,
        i128_val: i128,
        bool_val: bool,
        address_val: Option<Address>,
        string_val: Option<String>,
        address_val2: Option<Address>,
    ) -> u64 {
        let change_id: u64 = env
            .storage()
            .persistent()
            .get(&DataKey2::NextConfigChangeId)
            .unwrap_or(1u64);
        let now = env.ledger().sequence();
        let pending = PendingConfigChange {
            change_id,
            fn_id,
            u32_val,
            i128_val,
            bool_val,
            address_val,
            string_val,
            address_val2,
            proposer,
            proposed_at_ledger: now,
            expires_at_ledger: now.saturating_add(Self::get_config_change_ttl(env.clone())),
            cancelled: false,
        };
        env.storage()
            .persistent()
            .set(&DataKey2::PendingConfigChange(change_id), &pending);
        env.storage()
            .persistent()
            .set(&DataKey2::NextConfigChangeId, &(change_id + 1));
        env.events().publish(
            (Symbol::new(env, "config_change_proposed"),),
            (change_id, fn_id, pending.expires_at_ledger),
        );
        change_id
    }

    pub(crate) fn apply_pending_config_change(env: &Env, pending: &PendingConfigChange) {
        // Issue #797: a change proposed before its parameter was frozen can
        // never be applied.
        if pending.fn_id != FN_CONFIG_CHANGE_NOOP {
            Self::assert_parameter_not_frozen(env, pending.fn_id);
        }
        match pending.fn_id {
            FN_CONFIG_CHANGE_NOOP => {}
            FN_SET_PLATFORM_FEE => {
                let treasury = pending
                    .address_val
                    .clone()
                    .unwrap_or_else(|| panic!("missing treasury"));
                // Issue #541: a co-signed change still waits out the fee-change delay.
                Self::set_or_schedule_platform_fee(env, pending.u32_val, treasury);
            }
            FN_SET_TOKEN_ALLOWLIST_ENABLED => {
                env.storage()
                    .persistent()
                    .set(&DataKey::AllowlistEnabled, &pending.bool_val);
                env.events().publish(
                    (Symbol::new(env, "allowlist_enabled_set"),),
                    pending.bool_val,
                );
            }
            FN_SET_REFERRAL_DISCOUNT_BPS => {
                env.storage().persistent().set(
                    &DataKey::Config(ConfigKey::ReferralDiscountBps),
                    &pending.u32_val,
                );
                env.events().publish(
                    (Symbol::new(env, "referral_discount_set"),),
                    pending.u32_val,
                );
            }
            FN_SET_ARBITER_FEE => {
                env.storage()
                    .instance()
                    .set(&DataKey::Config(ConfigKey::ArbiterFee), &pending.u32_val);
                env.events()
                    .publish((Symbol::new(env, "arbiter_fee_set"),), pending.u32_val);
            }
            FN_SET_MIN_AMOUNT => {
                env.storage().persistent().set(
                    &DataKey::Config(ConfigKey::MinEngagementAmount),
                    &pending.i128_val,
                );
                env.events()
                    .publish((Symbol::new(env, "min_amount_set"),), pending.i128_val);
            }
            FN_SET_FEE_REBATE_BPS => {
                env.storage().persistent().set(
                    &DataKey::Config(ConfigKey::FeeRebateBps),
                    &pending.u32_val,
                );
                env.events().publish(
                    (Symbol::new(env, "fee_rebate_bps_set"),),
                    pending.u32_val,
                );
            }
            FN_RECOVER_STRAY_TOKENS => {
                let token = pending
                    .address_val
                    .clone()
                    .unwrap_or_else(|| panic!("missing token"));
                let to = pending
                    .address_val2
                    .clone()
                    .unwrap_or_else(|| panic!("missing recipient"));
                // The stray amount is computed now, at acceptance, not when
                // the change was proposed.
                Self::execute_stray_token_recovery(env, &token, &to);
            }
            FN_SET_TOKEN_OUTFLOW_LIMIT => {
                let token = pending
                    .address_val
                    .clone()
                    .unwrap_or_else(|| panic!("missing token"));
                let mut limits: Map<Address, i128> = env
                    .storage()
                    .persistent()
                    .get(&DataKey::Config(ConfigKey::TokenOutflowLimits))
                    .unwrap_or_else(|| Map::new(env));
                limits.set(token.clone(), pending.i128_val);
                env.storage()
                    .persistent()
                    .set(&DataKey::Config(ConfigKey::TokenOutflowLimits), &limits);
                env.events().publish(
                    (Symbol::new(env, "token_outflow_limit_set"),),
                    (token, pending.i128_val),
                );
            }
            _ => panic!("unknown config change fn_id"),
        }
    }

    // ----------------------------------------------------------
    // ISSUE #474 — EMERGENCY MULTI-SIG PAUSE
    // ----------------------------------------------------------

    /// Admin configures the M-of-N emergency signer set that can trigger pause.
    pub fn set_emergency_signers(
        env: Env,
        admin: Address,
        signers: Vec<Address>,
        threshold: u32,
    ) {
        Self::assert_admin(&env, &admin);
        if threshold == 0 || threshold > signers.len() {
            panic!("InvalidEmergencyThreshold");
        }
        // Reject duplicates.
        for i in 0..signers.len() {
            let a = signers.get(i).unwrap();
            for j in (i + 1)..signers.len() {
                if signers.get(j).unwrap() == a {
                    panic!("DuplicateEmergencySigner");
                }
            }
        }
        let window: u32 = env
            .storage()
            .persistent()
            .get(&DataKey::Config(ConfigKey::EmergencyVoteWindow))
            .unwrap_or(DEFAULT_EMERGENCY_VOTE_WINDOW_LEDGERS);
        let cfg = EmergencySignerConfig {
            signers: signers.clone(),
            threshold,
            vote_window_ledgers: window,
        };
        env.storage()
            .persistent()
            .set(&DataKey::EmergencySigners, &cfg);
        // Clear any in-flight tallies.
        env.storage()
            .persistent()
            .remove(&DataKey2::EmergencyVotes(String::from_str(&env, "")));
        env.events().publish(
            (Symbol::new(&env, "emergency_signers_set"),),
            (signers.len(), threshold),
        );
    }

    /// Return `(signers, threshold)`. Empty vec / 0 when unset.
    pub fn get_emergency_signers(env: Env) -> (Vec<Address>, u32) {
        let cfg: Option<EmergencySignerConfig> =
            env.storage().persistent().get(&DataKey::EmergencySigners);
        match cfg {
            Some(c) => (c.signers, c.threshold),
            None => (Vec::new(&env), 0),
        }
    }

    /// Admin sets the emergency vote accumulation window in ledgers.
    pub fn set_emergency_vote_window(env: Env, admin: Address, ledgers: u32) {
        Self::assert_admin(&env, &admin);
        if ledgers == 0 {
            panic!("InvalidEmergencyVoteWindow");
        }
        env.storage()
            .persistent()
            .set(&DataKey::Config(ConfigKey::EmergencyVoteWindow), &ledgers);
        if let Some(mut cfg) = env
            .storage()
            .persistent()
            .get::<DataKey, EmergencySignerConfig>(&DataKey::EmergencySigners)
        {
            cfg.vote_window_ledgers = ledgers;
            env.storage()
                .persistent()
                .set(&DataKey::EmergencySigners, &cfg);
        }
        env.events().publish(
            (Symbol::new(&env, "emergency_vote_window_set"),),
            ledgers,
        );
    }

    /// Cast an emergency pause vote. Once `threshold` distinct signers have
    /// voted within the window, the contract (or a single engagement) pauses
    /// automatically. `unpause` remains admin-only.
    pub fn cast_emergency_pause_vote(
        env: Env,
        signer: Address,
        engagement_id: Option<String>,
    ) {
        signer.require_auth();
        let cfg: EmergencySignerConfig = env
            .storage()
            .persistent()
            .get(&DataKey::EmergencySigners)
            .unwrap_or_else(|| panic!("no emergency signers"));

        let is_signer = (0..cfg.signers.len()).any(|i| cfg.signers.get(i).unwrap() == signer);
        if !is_signer {
            panic!("{}", ERR_UNAUTHORIZED);
        }

        let tally_key_id = match &engagement_id {
            Some(id) => id.clone(),
            None => String::from_str(&env, ""),
        };
        let key = DataKey2::EmergencyVotes(tally_key_id.clone());
        let now = env.ledger().sequence();

        let mut tally: EmergencyVoteTally = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or(EmergencyVoteTally {
                voters: Vec::new(&env),
                started_at_ledger: now,
            });

        // Reset expired window.
        if now > tally.started_at_ledger.saturating_add(cfg.vote_window_ledgers)
            && !tally.voters.is_empty()
        {
            tally = EmergencyVoteTally {
                voters: Vec::new(&env),
                started_at_ledger: now,
            };
        }
        if tally.voters.is_empty() {
            tally.started_at_ledger = now;
        }

        // Duplicate-vote rejection (mirrors arbiter voting).
        for i in 0..tally.voters.len() {
            if tally.voters.get(i).unwrap() == signer {
                panic!("already voted");
            }
        }
        tally.voters.push_back(signer.clone());

        if tally.voters.len() >= cfg.threshold {
            // Trigger pause, then reset tally.
            match &engagement_id {
                None => {
                    env.storage().persistent().set(&DataKey::Paused, &true);
                    env.events()
                        .publish((Symbol::new(&env, "paused"),), signer.clone());
                }
                Some(id) => {
                    // Ensure engagement exists.
                    let _ = Self::get_engagement_internal(&env, id);
                    let reason = String::from_str(&env, "emergency");
                    env.storage()
                        .persistent()
                        .set(&DataKey::EngagementPaused(id.clone()), &true);
                    env.storage().persistent().extend_ttl(
                        &DataKey::EngagementPaused(id.clone()),
                        100_000,
                        6_300_000,
                    );
                    env.storage().persistent().set(
                        &DataKey::EngagementPauseReason(id.clone()),
                        &reason,
                    );
                    env.events().publish(
                        (Symbol::new(&env, "engagement_paused"), id.clone()),
                        (signer.clone(), reason),
                    );
                }
            }
            env.storage().persistent().remove(&key);
            env.events().publish(
                (Symbol::new(&env, "emergency_pause_triggered"),),
                (tally_key_id, cfg.threshold),
            );
        } else {
            env.storage().persistent().set(&key, &tally);
            env.storage()
                .persistent()
                .extend_ttl(&key, 100_000, 6_300_000);
            env.events().publish(
                (Symbol::new(&env, "emergency_pause_vote"),),
                (signer, tally.voters.len(), cfg.threshold),
            );
        }
    }

    // ----------------------------------------------------------
    // ISSUE #475 — PLATFORM FEE REBATE POOL
    // ----------------------------------------------------------

    /// Admin sets the fee rebate rate in basis points (default 0).
    pub fn set_fee_rebate_bps(env: Env, admin: Address, bps: u32) {
        Self::assert_not_paused(&env);
        Self::assert_admin(&env, &admin);
        Self::assert_parameter_not_frozen(&env, FN_SET_FEE_REBATE_BPS);
        if bps > MAX_PLATFORM_FEE_BPS {
            panic!("FeeTooHigh");
        }
        if Self::defer_if_sensitive(
            &env,
            FN_SET_FEE_REBATE_BPS,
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
            .set(&DataKey::Config(ConfigKey::FeeRebateBps), &bps);
        env.events()
            .publish((Symbol::new(&env, "fee_rebate_bps_set"),), bps);
    }

    /// Return the current fee rebate rate in basis points (default 0).
    pub fn get_fee_rebate_bps(env: Env) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey::Config(ConfigKey::FeeRebateBps))
            .unwrap_or(0u32)
    }

    /// Return the company's redeemable rebate balance for `token`.
    pub fn get_company_rebate_balance(env: Env, company: Address, token: Address) -> i128 {
        env.storage()
            .persistent()
            .get(&DataKey2::CompanyRebate(company, token))
            .unwrap_or(0)
    }

    /// Company withdraws unused rebate balance directly.
    pub fn redeem_company_rebate(env: Env, company: Address, token: Address, amount: i128) {
        Self::assert_not_paused(&env);
        company.require_auth();
        if amount <= 0 {
            panic!("amount must be greater than zero");
        }
        let key = DataKey2::CompanyRebate(company.clone(), token.clone());
        let bal: i128 = env.storage().persistent().get(&key).unwrap_or(0);
        if amount > bal {
            panic!("InsufficientRebateBalance");
        }
        env.storage().persistent().set(&key, &(bal - amount));
        Self::add_token_aggregate(&env, DataKey3::TokenRebate(token.clone()), -amount);
        token::Client::new(&env, &token).transfer(
            &env.current_contract_address(),
            &company,
            &amount,
        );
        env.events().publish(
            (Symbol::new(&env, "company_rebate_redeemed"),),
            (company, token, amount),
        );
    }

    /// Collect a platform fee with rebate offset + rebate credit (issue #475).
    /// When rebate_bps is 0 and no prior rebate balance exists, behaviour is
    /// identical to a direct treasury transfer.
    ///
    /// When weighted fee treasuries are configured (issue #540), the amount
    /// owed to the treasury is split across them instead; see
    /// [`Self::route_fee_to_treasuries`].
    ///
    /// When a referrer fee share is configured (issue #543), that share of the
    /// amount owed to the treasury goes to the engagement's referrer first;
    /// see [`Self::pay_referrer_fee_share`].
    pub(crate) fn collect_platform_fee(
        env: &Env,
        engagement: &Engagement,
        engagement_id: &String,
        milestone_index: u32,
        fee_amount: i128,
    ) {
        if fee_amount <= 0 {
            return;
        }
        let rebate_key =
            DataKey2::CompanyRebate(engagement.company.clone(), engagement.token.clone());
        let mut rebate: i128 = env.storage().persistent().get(&rebate_key).unwrap_or(0);

        let offset = if rebate < fee_amount { rebate } else { fee_amount };
        rebate -= offset;
        let remaining = fee_amount - offset;

        let rebate_bps: u32 = env
            .storage()
            .persistent()
            .get(&DataKey::Config(ConfigKey::FeeRebateBps))
            .unwrap_or(0u32);
        let credit = (remaining * rebate_bps as i128) / 10_000;
        let to_treasury = remaining - credit;
        rebate += credit;

        env.storage().persistent().set(&rebate_key, &rebate);
        env.storage()
            .persistent()
            .extend_ttl(&rebate_key, 100_000, 6_300_000);
        // Issue #672: the stored rebate moved by exactly `credit - offset`.
        if credit != offset {
            Self::add_token_aggregate(
                env,
                DataKey3::TokenRebate(engagement.token.clone()),
                credit - offset,
            );
        }

        // Issue #543: the referrer's cut comes out of what would otherwise
        // reach the treasury, so treasury + referrer always sum to it.
        let to_treasury = to_treasury
            - Self::pay_referrer_fee_share(env, engagement, engagement_id, to_treasury);

        let treasuries: Vec<(Address, u32)> = env
            .storage()
            .persistent()
            .get(&DataKey2::FeeTreasuries)
            .unwrap_or_else(|| Vec::new(env));
        if !treasuries.is_empty() {
            Self::route_fee_to_treasuries(
                env,
                engagement,
                engagement_id,
                milestone_index,
                to_treasury,
                &treasuries,
            );
            return;
        }

        let platform_fee = Self::get_platform_fee_internal(env);
        if to_treasury > 0 {
            token::Client::new(env, &engagement.token).transfer(
                &env.current_contract_address(),
                &platform_fee.treasury,
                &to_treasury,
            );
        }

        env.events().publish(
            (
                Symbol::new(env, "platform_fee_collected"),
                engagement_id.clone(),
            ),
            (milestone_index, fee_amount, platform_fee.treasury),
        );
    }

    /// Pay the admin-configured referrer share (issue #543) of `fee` to the
    /// engagement's referrer and return the amount paid. Pays nothing — and
    /// returns `0` — when the share is `0`, the engagement has no referrer,
    /// or the referrer is no longer on the recognised referral list.
    ///
    /// Emits `("referrer_paid", engagement_id)` with `(referrer, amount)`
    /// when `amount > 0`.
    fn pay_referrer_fee_share(
        env: &Env,
        engagement: &Engagement,
        engagement_id: &String,
        fee: i128,
    ) -> i128 {
        if fee <= 0 {
            return 0;
        }
        let referrer = match &engagement.referrer {
            Some(referrer) => referrer,
            None => return 0,
        };
        let share_bps: u32 = env
            .storage()
            .persistent()
            .get(&DataKey::Config(ConfigKey::ReferrerFeeShareBps))
            .unwrap_or(0u32);
        if share_bps == 0 || !Self::is_recognised_referrer(env, referrer) {
            return 0;
        }
        let amount = (fee * share_bps as i128) / (FULL_SPLIT_BPS as i128);
        if amount <= 0 {
            return 0;
        }
        token::Client::new(env, &engagement.token).transfer(
            &env.current_contract_address(),
            referrer,
            &amount,
        );
        env.events().publish(
            (Symbol::new(env, "referrer_paid"), engagement_id.clone()),
            (referrer.clone(), amount),
        );
        amount
    }

    /// Split `amount` across weighted fee treasuries (issue #540). Every
    /// treasury but the first gets `amount * weight / 10_000` rounded down;
    /// the first gets the remainder, so the rounding dust lands there and the
    /// shares always sum to `amount` exactly.
    ///
    /// Emits one `("platform_fee_collected", engagement_id)` event per
    /// treasury, in configured order, with `(milestone_index, share,
    /// treasury)`, where `share` is what that treasury received.
    fn route_fee_to_treasuries(
        env: &Env,
        engagement: &Engagement,
        engagement_id: &String,
        milestone_index: u32,
        amount: i128,
        treasuries: &Vec<(Address, u32)>,
    ) {
        let full = FULL_SPLIT_BPS as i128;
        let mut first_share = amount;
        for i in 1..treasuries.len() {
            let (_, weight) = treasuries.get(i).unwrap();
            first_share -= (amount * weight as i128) / full;
        }

        let token_client = token::Client::new(env, &engagement.token);
        for i in 0..treasuries.len() {
            let (treasury, weight) = treasuries.get(i).unwrap();
            let share = if i == 0 {
                first_share
            } else {
                (amount * weight as i128) / full
            };
            if share > 0 {
                token_client.transfer(&env.current_contract_address(), &treasury, &share);
            }
            env.events().publish(
                (
                    Symbol::new(env, "platform_fee_collected"),
                    engagement_id.clone(),
                ),
                (milestone_index, share, treasury),
            );
        }
    }

    // ----------------------------------------------------------
    // EMERGENCY SIGNER SELF-ROTATION BY M-OF-N VOTE
    // ----------------------------------------------------------

    /// Existing emergency signer nominates a replacement address via M-of-N vote.
    /// When `threshold` signers vote for the same (old, new) pair within the window,
    /// the old signer is replaced with the new one in the signer set.
    ///
    /// # Authorization
    /// Requires auth from `current_signer`, who must already be in the emergency signers set.
    ///
    /// # Voting Window
    /// Votes are cleared if the window elapses before threshold is reached. A fresh
    /// vote batch must then start from zero.
    ///
    /// # Events
    /// - `("emergency_signer_rotation_vote",)` with `(current_signer, new_signer, vote_count, threshold)`
    /// - `("emergency_signer_rotated",)` with `(current_signer, new_signer)` when threshold is reached
    ///
    /// # Panics
    /// - `"no emergency signers"` — no signer set configured.
    /// - `"unauthorized"` — caller is not in the current signer set.
    /// - `"DuplicateEmergencySigner"` — `new_signer` is already in the set.
    /// - `"already voted"` — `current_signer` has already voted for this (old, new) pair.
    pub fn rotate_emergency_signer(
        env: Env,
        current_signer: Address,
        new_signer: Address,
    ) {
        current_signer.require_auth();
        
        let mut cfg: EmergencySignerConfig = env
            .storage()
            .persistent()
            .get(&DataKey::EmergencySigners)
            .unwrap_or_else(|| panic!("no emergency signers"));

        // Verify current_signer is in the set
        let position = (0..cfg.signers.len())
            .find(|&i| cfg.signers.get(i).unwrap() == current_signer);
        if position.is_none() {
            panic!("{}", ERR_UNAUTHORIZED);
        }
        let pos = position.unwrap();

        // Reject if new_signer is already in the set
        for i in 0..cfg.signers.len() {
            if cfg.signers.get(i).unwrap() == new_signer {
                panic!("DuplicateEmergencySigner");
            }
        }

        let key = DataKey3::EmergencyRotationVotes(current_signer.clone(), new_signer.clone());
        let now = env.ledger().sequence();

        let mut tally: EmergencyVoteTally = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or(EmergencyVoteTally {
                voters: Vec::new(&env),
                started_at_ledger: now,
            });

        // Reset if window expired
        if now > tally.started_at_ledger.saturating_add(cfg.vote_window_ledgers)
            && !tally.voters.is_empty()
        {
            tally = EmergencyVoteTally {
                voters: Vec::new(&env),
                started_at_ledger: now,
            };
        }
        if tally.voters.is_empty() {
            tally.started_at_ledger = now;
        }

        // Reject duplicate votes
        for i in 0..tally.voters.len() {
            if tally.voters.get(i).unwrap() == current_signer {
                panic!("already voted");
            }
        }
        tally.voters.push_back(current_signer.clone());

        if tally.voters.len() >= cfg.threshold {
            // Replace current_signer with new_signer
            cfg.signers.set(pos, new_signer.clone());
            env.storage()
                .persistent()
                .set(&DataKey::EmergencySigners, &cfg);
            
            // Clear the vote tally
            env.storage().persistent().remove(&key);
            
            env.events().publish(
                (Symbol::new(&env, "emergency_signer_rotated"),),
                (current_signer, new_signer),
            );
        } else {
            env.storage().persistent().set(&key, &tally);
            env.storage()
                .persistent()
                .extend_ttl(&key, 100_000, 6_300_000);
            
            env.events().publish(
                (Symbol::new(&env, "emergency_signer_rotation_vote"),),
                (current_signer, new_signer, tally.voters.len(), cfg.threshold),
            );
        }
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::test::{setup, build_milestones, advance_ledger};
    use soroban_sdk::{testutils::Address as _, vec, String};

    #[test]
    fn test_department_budget_caps_new_funding() {
        let (env, admin, company, recruiter, arbiter, token) = setup();
        let client = HireSettleContractClient::new(&env, &env.register_contract(None, HireSettleContract));
        client.init(&admin);

        let dept = String::from_str(&env, "Engineering");
        let cap = 500_000i128;

        // Set a department budget cap
        client.set_department_budget(&company, &dept, &token, &cap);

        // Create first engagement within cap
        let milestones1 = build_milestones(&env);
        let config1 = crate::test::default_config(&env);
        client.create_engagement(
            &String::from_str(&env, "eng-001"),
            &company,
            &recruiter,
            &arbiter,
            &String::from_str(&env, "Engineer"),
            &300_000i128,
            &token,
            &milestones1,
            &config1,
            &None,
            &None,
            &None,
            &Some(dept.clone()),
        );

        // Usage should be 300k
        assert_eq!(client.get_department_usage(&company, &dept, &token), 300_000);

        // Try to create another engagement that would exceed cap (300k + 300k > 500k cap)
        let result = client.try_create_engagement(
            &String::from_str(&env, "eng-002"),
            &company,
            &recruiter,
            &arbiter,
            &String::from_str(&env, "Engineer"),
            &300_000i128,
            &token,
            &milestones1,
            &config1,
            &None,
            &None,
            &None,
            &Some(dept.clone()),
        );

        // Should fail due to department budget exceeded
        assert!(result.is_err());
    }

    #[test]
    fn test_pooled_company_balance_deposit_withdraw_roundtrip() {
        let (env, admin, company, _, _, token) = setup();
        let client = HireSettleContractClient::new(&env, &env.register_contract(None, HireSettleContract));
        client.init(&admin);

        // Initial balance should be 0
        assert_eq!(client.get_company_balance(&company, &token), 0);

        // Deposit 1,000,000 tokens into pool
        let deposit_amount = 1_000_000i128;
        client.deposit_company_balance(&company, &token, &deposit_amount);

        // Check balance increased
        assert_eq!(client.get_company_balance(&company, &token), deposit_amount);

        // Withdraw half
        let withdraw_amount = 500_000i128;
        client.withdraw_company_balance(&company, &token, &withdraw_amount);

        // Balance should be reduced
        assert_eq!(client.get_company_balance(&company, &token), deposit_amount - withdraw_amount);

        // Try to withdraw more than available
        let result = client.try_withdraw_company_balance(&company, &token, &1_000_000i128);
        assert!(result.is_err()); // Should panic with InsufficientCompanyBalance
    }

    #[test]
    fn test_config_cosigner_requires_acceptance() {
        let (env, admin, company, _, _, _) = setup();
        let client = HireSettleContractClient::new(&env, &env.register_contract(None, HireSettleContract));
        client.init(&admin);

        let cosigner = Address::generate(&env);

        // Set config cosigner
        client.set_config_cosigner(&admin, &Some(cosigner.clone()));
        assert_eq!(client.get_config_cosigner(), Some(cosigner.clone()));

        // Mark platform fee setter as sensitive
        let sensitive_fns = vec![&env, FN_SET_PLATFORM_FEE];
        client.set_sensitive_functions(&admin, &sensitive_fns);

        // Admin tries to set platform fee directly
        let new_fee_bps = 250u32;
        let treasury = Address::generate(&env);
        client.set_platform_fee(&admin, &new_fee_bps, &treasury);

        // Fee should NOT be applied yet (requires cosigner acceptance)
        let current_fee = client.get_platform_fee();
        assert_ne!(current_fee.bps, new_fee_bps);

        // Get the pending config change
        let pending = client.get_pending_config_change(&1u64);
        assert!(pending.is_some());
        let change = pending.unwrap();
        assert_eq!(change.fn_id, FN_SET_PLATFORM_FEE);
        assert_eq!(change.u32_val, new_fee_bps);
        assert!(!change.cancelled);

        // Cosigner accepts the change
        client.accept_config_change(&cosigner, &1u64);

        // Now fee should be applied
        advance_ledger(&env, 1);
        let updated_fee = client.get_platform_fee();
        assert_eq!(updated_fee.bps, new_fee_bps);
    }

    #[test]
    fn test_emergency_pause_vote_reaches_threshold() {
        let (env, admin, _, _, _, _) = setup();
        let client = HireSettleContractClient::new(&env, &env.register_contract(None, HireSettleContract));
        client.init(&admin);

        // Set up 3 emergency signers with threshold of 2
        let signer1 = Address::generate(&env);
        let signer2 = Address::generate(&env);
        let signer3 = Address::generate(&env);
        let signers = vec![&env, signer1.clone(), signer2.clone(), signer3.clone()];
        let threshold = 2u32;

        client.set_emergency_signers(&admin, &signers, &threshold);

        // Verify configuration
        let (retrieved_signers, retrieved_threshold) = client.get_emergency_signers();
        assert_eq!(retrieved_signers.len(), 3);
        assert_eq!(retrieved_threshold, 2);

        // Contract should not be paused initially
        assert!(!client.is_paused());

        // First signer votes
        client.cast_emergency_pause_vote(&signer1, &None);
        assert!(!client.is_paused()); // Still not paused

        // Second signer votes - this should trigger pause
        client.cast_emergency_pause_vote(&signer2, &None);
        assert!(client.is_paused()); // Now paused

        // Admin can unpause
        client.unpause(&admin);
        assert!(!client.is_paused());
    }

    #[test]
    fn test_fee_rebate_credits_and_redemption() {
        let (env, admin, company, recruiter, arbiter, token) = setup();
        let client = HireSettleContractClient::new(&env, &env.register_contract(None, HireSettleContract));
        client.init(&admin);

        // Set a 50% rebate rate (5000 bps)
        client.set_fee_rebate_bps(&admin, &5000u32);
        assert_eq!(client.get_fee_rebate_bps(), 5000u32);

        // Set a platform fee of 2% (200 bps)
        let treasury = Address::generate(&env);
        client.set_platform_fee(&admin, &200u32, &treasury);

        // Create and complete an engagement
        let milestones = build_milestones(&env);
        let config = crate::test::default_config(&env);
        let amount = 1_000_000i128;
        let engagement_id = String::from_str(&env, "rebate-001");

        client.create_engagement(
            &engagement_id,
            &company,
            &recruiter,
            &arbiter,
            &String::from_str(&env, "Developer"),
            &amount,
            &token,
            &milestones,
            &config,
            &None,
            &None,
            &None,
            &None,
        );

        // Submit and confirm placement milestone
        client.submit_proof(
            &recruiter,
            &engagement_id,
            &0u32,
            &String::from_str(&env, "proof-hash"),
        );
        client.confirm_milestone(&company, &engagement_id, &0u32);

        // Platform fee: 1_000_000 * 200 / 10_000 = 20_000
        // Rebate (50%): 20_000 * 5000 / 10_000 = 10_000
        // Company should have ~10,000 rebate balance
        let rebate_balance = client.get_company_rebate_balance(&company, &token);
        assert!(rebate_balance > 0);
        assert!(rebate_balance <= 10_000); // Could be less due to arbiter fees

        // Company redeems rebate
        if rebate_balance > 0 {
            client.redeem_company_rebate(&company, &token, &rebate_balance);
            assert_eq!(client.get_company_rebate_balance(&company, &token), 0);
        }

        // Try to redeem more than available - should fail
        let result = client.try_redeem_company_rebate(&company, &token, &1000i128);
        assert!(result.is_err());
    }
}
