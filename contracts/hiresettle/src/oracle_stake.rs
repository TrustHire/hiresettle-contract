//! Placement oracle stake and slashing (issue #788).
//!
//! Registered placement oracles post a stake so a false placement
//! confirmation costs them something.
//!
//! # Configuration
//! `set_oracle_stake_config(admin, token, min_stake, unbonding_ledgers)` picks
//! the stake token, the minimum `add_placement_oracle` requires (`0` makes
//! staking voluntary) and the unbonding delay. Panics with
//! `"InvalidOracleStake"` for a negative `min_stake`. Emits
//! `("oracle_stake_config_set",)` with `(token, min_stake, unbonding_ledgers)`.
//!
//! # Staking
//! - `stake_oracle(oracle, amount)` moves `amount` of the configured token from
//!   the oracle into the contract, adding to any active stake. An oracle can
//!   stake before it is registered, which is how it meets the minimum for
//!   `add_placement_oracle`. Panics: `"amount must be greater than zero"`,
//!   `"OracleStakingNotConfigured"`, `"OracleStakeUnbonding"` (stake is
//!   unbonding), `"StakeTokenMismatch"` (stake is still held in a previous
//!   token). Emits `("oracle_staked", oracle)` with `(token, amount, total)`.
//! - Grandfathering: an oracle registered before stakes were required has no
//!   stake record and keeps confirming placements. Its first `stake_oracle`
//!   ends the grandfathering: from then on it must meet the minimum to confirm
//!   (see `integrations.rs`).
//!
//! # Unstaking
//! - `unstake_oracle(oracle)` starts unbonding the whole stake once the admin
//!   has deregistered the oracle (`remove_placement_oracle`). The delay is the
//!   config's `unbonding_ledgers` (or `DEFAULT_STAKE_UNBONDING_DELAY_LEDGERS`
//!   with no config). Panics: `"NoOracleStake"`, `"OracleStillRegistered"`,
//!   `"OracleStakeUnbonding"`. Emits `("oracle_unstaking", oracle)` with
//!   `(amount, release_ledger)`.
//! - `withdraw_oracle_stake(oracle)` pays the unbonded stake back once the
//!   delay has elapsed and returns the amount. Panics: `"NoOracleStake"`,
//!   `"OracleStakeNotUnbonding"`, `"UnbondingNotElapsed"`,
//!   `"OracleStillRegistered"` (re-registered meanwhile) and
//!   `"OracleFraudCasePending"` (a fraud case is reported or upheld but not
//!   yet slashed). Emits `("oracle_stake_withdrawn", oracle)` with
//!   `(token, amount)`. The stake stays slashable while unbonding.
//!
//! # Fraud escalation and slashing
//! 1. `report_oracle_fraud(company, engagement_id, milestone_index, reason)` —
//!    the company side (company, co-signer or a `Disputer` team member)
//!    escalates a milestone whose receipt shows the engagement's oracle
//!    confirmed it. One case per milestone. Panics: `"ReasonTooLong"` (over
//!    128 bytes), `"unauthorized"`, `"NotOracleConfirmed"`,
//!    `"OracleFraudAlreadyReported"`. Emits `("oracle_fraud_reported",
//!    engagement_id)` with `(milestone_index, oracle, reason)`.
//! 2. `rule_oracle_fraud(super_arbiter, engagement_id, milestone_index,
//!    fraudulent)` — the escalation authority rules: the super arbiter alone,
//!    or the super arbiter panel by quorum. The case becomes `Fraudulent` at
//!    `quorum` fraudulent votes and `Dismissed` once quorum is out of reach.
//!    Panics: `"no super arbiter configured"`, `"unauthorized"`,
//!    `"NoOracleFraudCase"`, `"OracleFraudCaseClosed"`, `"AlreadyVoted"`.
//!    Emits `("oracle_fraud_vote", engagement_id)` with
//!    `(milestone_index, voter, fraudulent)`, then on a decision
//!    `("oracle_fraud_ruled", engagement_id)` with
//!    `(milestone_index, oracle, status)`.
//! 3. `slash_oracle_stake(admin, engagement_id, milestone_index, amount)` — the
//!    admin moves `amount` (0 ≤ amount ≤ stake) of the oracle's stake to the
//!    engagement's current company, closing the case as `Slashed`. `0` closes
//!    it without moving funds (e.g. a grandfathered oracle with no stake).
//!    Panics: `"NoOracleFraudCase"`, `"OracleFraudNotEstablished"`,
//!    `"InvalidSlashAmount"`, `"NoOracleStake"`. Emits
//!    `("oracle_stake_slashed", oracle)` with
//!    `(engagement_id, milestone_index, company, amount)`.
//!
//! # Queries
//! `get_oracle_stake_config`, `get_oracle_stake`, `get_oracle_fraud_case`.
//!
//! Stake held by the contract is tracked per token, so
//! `recover_stray_tokens` never sweeps it.

use soroban_sdk::{contractimpl, token, vec, Address, Env, String, Symbol, Vec};
use crate::*;

#[contractimpl]
impl HireSettleContract {
    /// Admin sets the oracle stake token, minimum and unbonding delay (issue #788).
    pub fn set_oracle_stake_config(
        env: Env,
        admin: Address,
        token: Address,
        min_stake: i128,
        unbonding_ledgers: u32,
    ) {
        Self::assert_admin(&env, &admin);
        if min_stake < 0 {
            panic!("InvalidOracleStake");
        }
        let config = OracleStakeConfig {
            token: token.clone(),
            min_stake,
            unbonding_ledgers,
        };
        env.storage()
            .instance()
            .set(&DataKey4::OracleStakeConfig, &config);
        env.events().publish(
            (Symbol::new(&env, "oracle_stake_config_set"),),
            (token, min_stake, unbonding_ledgers),
        );
    }

    /// Current oracle stake settings, if configured (issue #788).
    pub fn get_oracle_stake_config(env: Env) -> Option<OracleStakeConfig> {
        env.storage().instance().get(&DataKey4::OracleStakeConfig)
    }

    /// An oracle's stake, or `None` if it holds none (issue #788).
    pub fn get_oracle_stake(env: Env, oracle: Address) -> Option<OracleStake> {
        env.storage()
            .persistent()
            .get(&DataKey4::OracleStake(oracle))
    }

    /// Oracle adds `amount` of the configured token to its stake (issue #788).
    pub fn stake_oracle(env: Env, oracle: Address, amount: i128) {
        Self::assert_not_paused(&env);
        oracle.require_auth();
        if amount <= 0 {
            panic!("amount must be greater than zero");
        }
        let config = Self::get_oracle_stake_config(env.clone())
            .unwrap_or_else(|| panic!("OracleStakingNotConfigured"));
        let mut stake = Self::get_oracle_stake(env.clone(), oracle.clone()).unwrap_or(OracleStake {
            token: config.token.clone(),
            amount: 0,
            unbonding: false,
            release_ledger: 0,
        });
        if stake.unbonding {
            panic!("OracleStakeUnbonding");
        }
        if stake.token != config.token {
            if stake.amount > 0 {
                panic!("StakeTokenMismatch");
            }
            stake.token = config.token.clone();
        }

        token::Client::new(&env, &stake.token).transfer(
            &oracle,
            &env.current_contract_address(),
            &amount,
        );
        stake.amount += amount;
        Self::save_oracle_stake(&env, &oracle, &stake);
        Self::add_oracle_staked(&env, &stake.token, amount);

        env.events().publish(
            (Symbol::new(&env, "oracle_staked"), oracle),
            (stake.token, amount, stake.amount),
        );
    }

    /// Deregistered oracle starts unbonding its whole stake (issue #788).
    pub fn unstake_oracle(env: Env, oracle: Address) {
        oracle.require_auth();
        let mut stake = Self::get_oracle_stake(env.clone(), oracle.clone())
            .filter(|s| s.amount > 0)
            .unwrap_or_else(|| panic!("NoOracleStake"));
        if Self::is_placement_oracle_internal(&env, &oracle) {
            panic!("OracleStillRegistered");
        }
        if stake.unbonding {
            panic!("OracleStakeUnbonding");
        }
        let delay = Self::get_oracle_stake_config(env.clone())
            .map(|c| c.unbonding_ledgers)
            .unwrap_or(DEFAULT_STAKE_UNBONDING_DELAY_LEDGERS);
        stake.unbonding = true;
        stake.release_ledger = env.ledger().sequence().saturating_add(delay);
        Self::save_oracle_stake(&env, &oracle, &stake);

        env.events().publish(
            (Symbol::new(&env, "oracle_unstaking"), oracle),
            (stake.amount, stake.release_ledger),
        );
    }

    /// Oracle withdraws its unbonded stake; returns the amount (issue #788).
    pub fn withdraw_oracle_stake(env: Env, oracle: Address) -> i128 {
        oracle.require_auth();
        let stake = Self::get_oracle_stake(env.clone(), oracle.clone())
            .unwrap_or_else(|| panic!("NoOracleStake"));
        if !stake.unbonding {
            panic!("OracleStakeNotUnbonding");
        }
        if env.ledger().sequence() < stake.release_ledger {
            panic!("UnbondingNotElapsed");
        }
        if Self::is_placement_oracle_internal(&env, &oracle) {
            panic!("OracleStillRegistered");
        }
        if Self::oracle_open_fraud_cases(&env, &oracle) > 0 {
            panic!("OracleFraudCasePending");
        }

        env.storage()
            .persistent()
            .remove(&DataKey4::OracleStake(oracle.clone()));
        Self::add_oracle_staked(&env, &stake.token, -stake.amount);
        if stake.amount > 0 {
            token::Client::new(&env, &stake.token).transfer(
                &env.current_contract_address(),
                &oracle,
                &stake.amount,
            );
        }
        env.events().publish(
            (Symbol::new(&env, "oracle_stake_withdrawn"), oracle),
            (stake.token, stake.amount),
        );
        stake.amount
    }

    /// Company escalates an oracle-confirmed milestone as fraudulent (issue #788).
    pub fn report_oracle_fraud(
        env: Env,
        company: Address,
        engagement_id: String,
        milestone_index: u32,
        reason: String,
    ) {
        Self::assert_not_paused(&env);
        company.require_auth();
        if reason.len() > 128 {
            panic!("ReasonTooLong");
        }
        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        if !Self::is_company_disputer(&env, &company, &engagement.company, &engagement_id) {
            panic!("{}", ERR_UNAUTHORIZED);
        }
        Self::get_milestone_or_panic(&engagement, milestone_index);

        let oracle = Self::get_milestone_receipt(env.clone(), engagement_id.clone(), milestone_index)
            .and_then(|r| r.confirmed_by)
            .unwrap_or_else(|| panic!("NotOracleConfirmed"));
        let oracles: Option<(Vec<Address>, u32)> = env
            .storage()
            .persistent()
            .get(&DataKey4::EngagementOracles(engagement_id.clone()));
        if !oracles
            .map(|(oracles, _)| oracles.contains(&oracle))
            .unwrap_or(false)
        {
            panic!("NotOracleConfirmed");
        }

        let key = DataKey4::OracleFraudCase(engagement_id.clone(), milestone_index);
        if env.storage().persistent().has(&key) {
            panic!("OracleFraudAlreadyReported");
        }
        let case = OracleFraudCase {
            oracle: oracle.clone(),
            reporter: company,
            reported_at_ledger: env.ledger().sequence(),
            status: OracleFraudStatus::Reported,
            approvals: Vec::new(&env),
            rejections: Vec::new(&env),
            slashed_amount: 0,
        };
        Self::save_oracle_fraud_case(&env, &key, &case);
        Self::add_oracle_open_fraud_case(&env, &oracle, true);

        env.events().publish(
            (Symbol::new(&env, "oracle_fraud_reported"), engagement_id),
            (milestone_index, oracle, reason),
        );
    }

    /// Super arbiter (or a panel member) rules on an oracle fraud case (issue #788).
    pub fn rule_oracle_fraud(
        env: Env,
        super_arbiter: Address,
        engagement_id: String,
        milestone_index: u32,
        fraudulent: bool,
    ) {
        Self::assert_not_paused(&env);
        super_arbiter.require_auth();

        let panel: Option<(Vec<Address>, u32)> =
            env.storage().instance().get(&DataKey2::SuperArbiterPanel);
        let (members, quorum) = panel.unwrap_or_else(|| {
            let single: Address = env
                .storage()
                .instance()
                .get(&DataKey::SuperArbiter)
                .unwrap_or_else(|| panic!("no super arbiter configured"));
            (vec![&env, single], 1)
        });
        if !members.contains(&super_arbiter) {
            panic!("{}", ERR_UNAUTHORIZED);
        }

        let key = DataKey4::OracleFraudCase(engagement_id.clone(), milestone_index);
        let mut case = Self::get_oracle_fraud_case(env.clone(), engagement_id.clone(), milestone_index)
            .unwrap_or_else(|| panic!("NoOracleFraudCase"));
        if case.status != OracleFraudStatus::Reported {
            panic!("OracleFraudCaseClosed");
        }
        if case.approvals.contains(&super_arbiter) || case.rejections.contains(&super_arbiter) {
            panic!("AlreadyVoted");
        }
        if fraudulent {
            case.approvals.push_back(super_arbiter.clone());
        } else {
            case.rejections.push_back(super_arbiter.clone());
        }
        if case.approvals.len() >= quorum {
            case.status = OracleFraudStatus::Fraudulent;
        } else if case.rejections.len() > members.len() - quorum {
            case.status = OracleFraudStatus::Dismissed;
            Self::add_oracle_open_fraud_case(&env, &case.oracle, false);
        }
        Self::save_oracle_fraud_case(&env, &key, &case);

        env.events().publish(
            (Symbol::new(&env, "oracle_fraud_vote"), engagement_id.clone()),
            (milestone_index, super_arbiter, fraudulent),
        );
        if case.status != OracleFraudStatus::Reported {
            env.events().publish(
                (Symbol::new(&env, "oracle_fraud_ruled"), engagement_id),
                (milestone_index, case.oracle, case.status),
            );
        }
    }

    /// Admin slashes an oracle ruled fraudulent; the stake goes to the company (issue #788).
    pub fn slash_oracle_stake(
        env: Env,
        admin: Address,
        engagement_id: String,
        milestone_index: u32,
        amount: i128,
    ) {
        Self::assert_not_paused(&env);
        Self::assert_admin(&env, &admin);

        let key = DataKey4::OracleFraudCase(engagement_id.clone(), milestone_index);
        let mut case = Self::get_oracle_fraud_case(env.clone(), engagement_id.clone(), milestone_index)
            .unwrap_or_else(|| panic!("NoOracleFraudCase"));
        if case.status != OracleFraudStatus::Fraudulent {
            panic!("OracleFraudNotEstablished");
        }
        if amount < 0 {
            panic!("InvalidSlashAmount");
        }
        let company = Self::get_engagement_internal(&env, &engagement_id).company;
        if amount > 0 {
            let mut stake = Self::get_oracle_stake(env.clone(), case.oracle.clone())
                .unwrap_or_else(|| panic!("NoOracleStake"));
            if amount > stake.amount {
                panic!("InvalidSlashAmount");
            }
            // Kept at zero rather than removed so the oracle is not
            // grandfathered again.
            stake.amount -= amount;
            Self::save_oracle_stake(&env, &case.oracle, &stake);
            Self::add_oracle_staked(&env, &stake.token, -amount);
            token::Client::new(&env, &stake.token).transfer(
                &env.current_contract_address(),
                &company,
                &amount,
            );
        }
        case.status = OracleFraudStatus::Slashed;
        case.slashed_amount = amount;
        Self::save_oracle_fraud_case(&env, &key, &case);
        Self::add_oracle_open_fraud_case(&env, &case.oracle, false);

        env.events().publish(
            (Symbol::new(&env, "oracle_stake_slashed"), case.oracle),
            (engagement_id, milestone_index, company, amount),
        );
    }

    /// Fraud case on a milestone, if one was reported (issue #788).
    pub fn get_oracle_fraud_case(
        env: Env,
        engagement_id: String,
        milestone_index: u32,
    ) -> Option<OracleFraudCase> {
        env.storage()
            .persistent()
            .get(&DataKey4::OracleFraudCase(engagement_id, milestone_index))
    }

    /// Whether `oracle` satisfies the configured minimum stake. Always true
    /// with no config or a zero minimum; an oracle with no stake record
    /// passes only when `grandfather` is set.
    pub(crate) fn oracle_meets_min_stake(env: &Env, oracle: &Address, grandfather: bool) -> bool {
        let config: Option<OracleStakeConfig> =
            env.storage().instance().get(&DataKey4::OracleStakeConfig);
        let Some(config) = config.filter(|c| c.min_stake > 0) else {
            return true;
        };
        let stake: Option<OracleStake> = env
            .storage()
            .persistent()
            .get(&DataKey4::OracleStake(oracle.clone()));
        match stake {
            Some(s) => !s.unbonding && s.token == config.token && s.amount >= config.min_stake,
            None => grandfather,
        }
    }

    /// Oracle stake held in `token`, for the stray-token accounting.
    pub(crate) fn oracle_staked_total(env: &Env, token: &Address) -> i128 {
        env.storage()
            .persistent()
            .get(&DataKey4::TokenOracleStaked(token.clone()))
            .unwrap_or(0)
    }

    fn add_oracle_staked(env: &Env, token: &Address, delta: i128) {
        let key = DataKey4::TokenOracleStaked(token.clone());
        let updated = Self::oracle_staked_total(env, token).saturating_add(delta).max(0);
        env.storage().persistent().set(&key, &updated);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
    }

    fn save_oracle_stake(env: &Env, oracle: &Address, stake: &OracleStake) {
        let key = DataKey4::OracleStake(oracle.clone());
        env.storage().persistent().set(&key, stake);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
    }

    fn save_oracle_fraud_case(env: &Env, key: &DataKey4, case: &OracleFraudCase) {
        env.storage().persistent().set(key, case);
        env.storage()
            .persistent()
            .extend_ttl(key, 100_000, 6_300_000);
    }

    fn oracle_open_fraud_cases(env: &Env, oracle: &Address) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey4::OracleOpenFraudCases(oracle.clone()))
            .unwrap_or(0)
    }

    /// Open (`true`) or close one fraud case against `oracle`.
    fn add_oracle_open_fraud_case(env: &Env, oracle: &Address, open: bool) {
        let key = DataKey4::OracleOpenFraudCases(oracle.clone());
        let count = Self::oracle_open_fraud_cases(env, oracle);
        let count = if open { count + 1 } else { count.saturating_sub(1) };
        if count == 0 {
            env.storage().persistent().remove(&key);
        } else {
            env.storage().persistent().set(&key, &count);
            env.storage()
                .persistent()
                .extend_ttl(&key, 100_000, 6_300_000);
        }
    }
}
