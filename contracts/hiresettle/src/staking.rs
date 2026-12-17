//! Recruiter stake tiers (issue #663): a recruiter posts a stake to raise
//! their active-engagement cap above the admin-wide base cap.

use soroban_sdk::{contractimpl, token, Address, Env, Symbol, Vec};
use crate::*;

#[contractimpl]
impl HireSettleContract {
    // ----------------------------------------------------------
    // ISSUE #663 — RECRUITER STAKE TIERS
    // ----------------------------------------------------------

    /// Admin sets the stake token and the stake tiers.
    ///
    /// A recruiter whose active stake (in `token`) is at least a tier's
    /// `min_stake` gets that tier's `extra_active_slots` on top of the
    /// admin-wide cap (`set_max_active_per_recruiter`); the highest tier met
    /// applies. An empty `tiers` list removes the configuration and disables
    /// new stakes. Existing stakes can always be unstaked and withdrawn.
    ///
    /// Stakes held in a different token than the configured one earn no bonus.
    ///
    /// # Panics
    /// - `"TooManyStakeTiers"` — more than `MAX_RECRUITER_STAKE_TIERS` tiers.
    /// - `"InvalidStakeTier"` — a tier has `min_stake <= 0` or zero
    ///   `extra_active_slots`.
    /// - `"StakeTiersNotAscending"` — `min_stake` is not strictly ascending.
    ///
    /// # Events
    /// `("recruiter_stake_tiers_set",)` with `(token, tiers)`.
    pub fn set_recruiter_stake_tiers(
        env: Env,
        admin: Address,
        token: Address,
        tiers: Vec<RecruiterStakeTier>,
    ) {
        Self::assert_admin(&env, &admin);
        if tiers.len() > MAX_RECRUITER_STAKE_TIERS {
            panic!("TooManyStakeTiers");
        }
        let mut prev: Option<i128> = None;
        for tier in tiers.iter() {
            if tier.min_stake <= 0 || tier.extra_active_slots == 0 {
                panic!("InvalidStakeTier");
            }
            if let Some(p) = prev {
                if tier.min_stake <= p {
                    panic!("StakeTiersNotAscending");
                }
            }
            prev = Some(tier.min_stake);
        }

        let key = DataKey3::RecruiterStakeConfig;
        if tiers.is_empty() {
            env.storage().instance().remove(&key);
        } else {
            env.storage()
                .instance()
                .set(&key, &(token.clone(), tiers.clone()));
        }
        env.events().publish(
            (Symbol::new(&env, "recruiter_stake_tiers_set"),),
            (token, tiers),
        );
    }

    /// Configured stake token and tiers, or `None` when staking is disabled.
    pub fn get_recruiter_stake_tiers(env: Env) -> Option<(Address, Vec<RecruiterStakeTier>)> {
        env.storage().instance().get(&DataKey3::RecruiterStakeConfig)
    }

    /// Admin sets how many ledgers unstaked stake waits before
    /// `withdraw_unbonded_stake` can pay it out. Applies to later
    /// `unstake_recruiter` calls only. `0` makes unstaked stake withdrawable
    /// immediately.
    ///
    /// # Events
    /// `("stake_unbonding_delay_set",)` with `ledgers`.
    pub fn set_stake_unbonding_delay(env: Env, admin: Address, ledgers: u32) {
        Self::assert_admin(&env, &admin);
        env.storage()
            .instance()
            .set(&DataKey3::StakeUnbondingDelay, &ledgers);
        env.events()
            .publish((Symbol::new(&env, "stake_unbonding_delay_set"),), ledgers);
    }

    /// Unbonding delay in ledgers; defaults to
    /// `DEFAULT_STAKE_UNBONDING_DELAY_LEDGERS` (~7 days).
    pub fn get_stake_unbonding_delay(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey3::StakeUnbondingDelay)
            .unwrap_or(DEFAULT_STAKE_UNBONDING_DELAY_LEDGERS)
    }

    /// Recruiter stakes `amount` of `token` to raise their active-engagement
    /// cap. Adds to any existing active stake.
    ///
    /// # Panics
    /// - `"ContractPaused"` — the contract is paused.
    /// - `"amount must be greater than zero"` — `amount <= 0`.
    /// - `"StakingNotConfigured"` — no stake tiers are configured.
    /// - `"StakeTokenMismatch"` — `token` is not the configured stake token,
    ///   or the recruiter still holds (active or unbonding) stake in another
    ///   token.
    ///
    /// # Events
    /// `("recruiter_staked", recruiter)` with `(token, amount, new_stake)`.
    pub fn stake_recruiter(env: Env, recruiter: Address, token: Address, amount: i128) {
        Self::assert_not_paused(&env);
        recruiter.require_auth();
        if amount <= 0 {
            panic!("amount must be greater than zero");
        }
        let (stake_token, _) = Self::get_recruiter_stake_tiers(env.clone())
            .unwrap_or_else(|| panic!("StakingNotConfigured"));
        if token != stake_token {
            panic!("StakeTokenMismatch");
        }

        let key = DataKey3::RecruiterStake(recruiter.clone());
        let mut stake = Self::stake_record_for_token(&env, &recruiter, &token);

        token::Client::new(&env, &token).transfer(
            &recruiter,
            &env.current_contract_address(),
            &amount,
        );
        stake.amount += amount;
        env.storage().persistent().set(&key, &stake);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);

        env.events().publish(
            (Symbol::new(&env, "recruiter_staked"), recruiter),
            (token, amount, stake.amount),
        );
    }

    /// The recruiter's stake record ready to take `token`: a fresh record when
    /// none exists. Panics `StakeTokenMismatch` if the recruiter still holds
    /// active or unbonding stake in a different token.
    fn stake_record_for_token(env: &Env, recruiter: &Address, token: &Address) -> RecruiterStake {
        let key = DataKey3::RecruiterStake(recruiter.clone());
        let mut stake: RecruiterStake =
            env.storage()
                .persistent()
                .get(&key)
                .unwrap_or(RecruiterStake {
                    token: token.clone(),
                    amount: 0,
                    unbonding_amount: 0,
                    unbonding_release_ledger: 0,
                });
        if stake.token != *token {
            if stake.amount > 0 || stake.unbonding_amount > 0 {
                panic!("StakeTokenMismatch");
            }
            stake.token = token.clone();
        }
        stake
    }

    /// Recruiter queues `amount` of their active stake for withdrawal. The
    /// amount stops counting toward the tier bonus immediately and becomes
    /// withdrawable via [`Self::withdraw_unbonded_stake`] after the unbonding
    /// delay. Unstaking again while stake is unbonding adds to it and restarts
    /// the delay.
    ///
    /// Rejected when the lower stake would shrink the recruiter's effective
    /// cap below their current number of active engagements; finish or cancel
    /// engagements first.
    ///
    /// Only the recruiter's own stake can be unstaked here. Sponsored stake is
    /// unstaked by its sponsor through `unstake_sponsor_stake` (issue #765).
    ///
    /// # Panics
    /// - `"amount must be greater than zero"` — `amount <= 0`.
    /// - `"InsufficientStake"` — `amount` exceeds the recruiter's own active
    ///   stake (active stake minus sponsored stake).
    /// - `"UnstakeBelowActiveCount"` — the new effective cap would be below
    ///   the recruiter's active engagement count.
    ///
    /// # Events
    /// `("recruiter_unstaked", recruiter)` with
    /// `(token, amount, remaining_stake, unbonding_release_ledger)`.
    pub fn unstake_recruiter(env: Env, recruiter: Address, amount: i128) {
        recruiter.require_auth();
        if amount <= 0 {
            panic!("amount must be greater than zero");
        }
        let key = DataKey3::RecruiterStake(recruiter.clone());
        let mut stake: RecruiterStake = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| panic!("InsufficientStake"));
        // Sponsored stake is not the recruiter's to withdraw (issue #765).
        if amount > stake.amount - Self::sponsored_active_total(&env, &recruiter) {
            panic!("InsufficientStake");
        }

        let remaining = stake.amount - amount;
        Self::ensure_unstake_keeps_cap(&env, &recruiter, &stake.token, stake.amount, remaining);

        stake.amount = remaining;
        stake.unbonding_amount += amount;
        stake.unbonding_release_ledger = env
            .ledger()
            .sequence()
            .saturating_add(Self::get_stake_unbonding_delay(env.clone()));
        env.storage().persistent().set(&key, &stake);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);

        env.events().publish(
            (Symbol::new(&env, "recruiter_unstaked"), recruiter),
            (
                stake.token,
                amount,
                stake.amount,
                stake.unbonding_release_ledger,
            ),
        );
    }

    /// Pay out the recruiter's unbonding stake once the unbonding delay has
    /// elapsed. Returns the amount transferred.
    ///
    /// # Panics
    /// - `"NoUnbondingStake"` — nothing is unbonding.
    /// - `"UnbondingNotElapsed"` — the unbonding delay has not elapsed yet.
    ///
    /// # Events
    /// `("recruiter_stake_withdrawn", recruiter)` with `(token, amount)`.
    pub fn withdraw_unbonded_stake(env: Env, recruiter: Address) -> i128 {
        recruiter.require_auth();
        let key = DataKey3::RecruiterStake(recruiter.clone());
        let mut stake: RecruiterStake = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| panic!("NoUnbondingStake"));
        if stake.unbonding_amount <= 0 {
            panic!("NoUnbondingStake");
        }
        if env.ledger().sequence() < stake.unbonding_release_ledger {
            panic!("UnbondingNotElapsed");
        }

        let amount = stake.unbonding_amount;
        stake.unbonding_amount = 0;
        stake.unbonding_release_ledger = 0;
        if stake.amount == 0 {
            env.storage().persistent().remove(&key);
        } else {
            env.storage().persistent().set(&key, &stake);
            env.storage()
                .persistent()
                .extend_ttl(&key, 100_000, 6_300_000);
        }

        token::Client::new(&env, &stake.token).transfer(
            &env.current_contract_address(),
            &recruiter,
            &amount,
        );
        env.events().publish(
            (Symbol::new(&env, "recruiter_stake_withdrawn"), recruiter),
            (stake.token, amount),
        );
        amount
    }

    // ----------------------------------------------------------
    // ISSUE #765 — RECRUITER STAKE SPONSORSHIP
    // ----------------------------------------------------------

    /// A sponsor (agency or backer) stakes `amount` of `token` behind
    /// `recruiter`, adding to the recruiter's active stake. Sponsored stake
    /// counts toward the recruiter's stake tier like their own, and is tracked
    /// per sponsor: only that sponsor can unstake and withdraw it.
    ///
    /// # Panics
    /// - `"ContractPaused"` — the contract is paused.
    /// - `"amount must be greater than zero"` — `amount <= 0`.
    /// - `"StakingNotConfigured"` — no stake tiers are configured.
    /// - `"StakeTokenMismatch"` — `token` is not the configured stake token,
    ///   or the recruiter still holds (active or unbonding) stake in another
    ///   token.
    /// - `"TooManyStakeSponsors"` — the recruiter already has
    ///   `MAX_STAKE_SPONSORS` other sponsors.
    ///
    /// # Events
    /// `("stake_sponsored", recruiter)` with `(sponsor, token, amount, new_stake)`.
    pub fn sponsor_stake(
        env: Env,
        sponsor: Address,
        recruiter: Address,
        token: Address,
        amount: i128,
    ) {
        Self::assert_not_paused(&env);
        sponsor.require_auth();
        if amount <= 0 {
            panic!("amount must be greater than zero");
        }
        let (stake_token, _) = Self::get_recruiter_stake_tiers(env.clone())
            .unwrap_or_else(|| panic!("StakingNotConfigured"));
        if token != stake_token {
            panic!("StakeTokenMismatch");
        }

        let key = DataKey3::RecruiterStake(recruiter.clone());
        let mut stake = Self::stake_record_for_token(&env, &recruiter, &token);

        let sponsor_key = DataKey4::SponsorStake(recruiter.clone(), sponsor.clone());
        let mut record: SponsorStake = env
            .storage()
            .persistent()
            .get(&sponsor_key)
            .unwrap_or(SponsorStake {
                token: token.clone(),
                amount: 0,
                unbonding_amount: 0,
                unbonding_release_ledger: 0,
            });

        let mut sponsors = Self::stake_sponsor_addresses(&env, &recruiter);
        if !sponsors.contains(sponsor.clone()) {
            if sponsors.len() >= MAX_STAKE_SPONSORS {
                panic!("TooManyStakeSponsors");
            }
            sponsors.push_back(sponsor.clone());
            Self::set_stake_sponsors(&env, &recruiter, &sponsors);
        }

        token::Client::new(&env, &token).transfer(
            &sponsor,
            &env.current_contract_address(),
            &amount,
        );
        stake.amount += amount;
        record.amount += amount;
        env.storage().persistent().set(&key, &stake);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
        env.storage().persistent().set(&sponsor_key, &record);
        env.storage()
            .persistent()
            .extend_ttl(&sponsor_key, 100_000, 6_300_000);

        env.events().publish(
            (Symbol::new(&env, "stake_sponsored"), recruiter),
            (sponsor, token, amount, stake.amount),
        );
    }

    /// A sponsor queues `amount` of its active stake behind `recruiter` for
    /// withdrawal. It stops counting toward the tier bonus immediately and
    /// becomes withdrawable by the sponsor via
    /// [`Self::withdraw_sponsor_stake`] after the unbonding delay. Unstaking
    /// again while stake is unbonding adds to it and restarts the delay.
    ///
    /// Rejected when the lower stake would shrink the recruiter's effective
    /// cap below their current number of active engagements, as for
    /// [`Self::unstake_recruiter`].
    ///
    /// # Panics
    /// - `"amount must be greater than zero"` — `amount <= 0`.
    /// - `"InsufficientStake"` — `amount` exceeds the sponsor's active stake.
    /// - `"UnstakeBelowActiveCount"` — the new effective cap would be below
    ///   the recruiter's active engagement count.
    ///
    /// # Events
    /// `("sponsor_stake_unstaked", recruiter)` with
    /// `(sponsor, token, amount, remaining_sponsored, unbonding_release_ledger)`.
    pub fn unstake_sponsor_stake(env: Env, sponsor: Address, recruiter: Address, amount: i128) {
        sponsor.require_auth();
        if amount <= 0 {
            panic!("amount must be greater than zero");
        }
        let sponsor_key = DataKey4::SponsorStake(recruiter.clone(), sponsor.clone());
        let mut record: SponsorStake = env
            .storage()
            .persistent()
            .get(&sponsor_key)
            .unwrap_or_else(|| panic!("InsufficientStake"));
        if amount > record.amount {
            panic!("InsufficientStake");
        }

        let key = DataKey3::RecruiterStake(recruiter.clone());
        let mut stake: RecruiterStake = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| panic!("InsufficientStake"));
        let remaining = stake.amount - amount;
        Self::ensure_unstake_keeps_cap(&env, &recruiter, &stake.token, stake.amount, remaining);

        stake.amount = remaining;
        record.amount -= amount;
        record.unbonding_amount += amount;
        record.unbonding_release_ledger = env
            .ledger()
            .sequence()
            .saturating_add(Self::get_stake_unbonding_delay(env.clone()));
        env.storage().persistent().set(&key, &stake);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
        env.storage().persistent().set(&sponsor_key, &record);
        env.storage()
            .persistent()
            .extend_ttl(&sponsor_key, 100_000, 6_300_000);

        env.events().publish(
            (Symbol::new(&env, "sponsor_stake_unstaked"), recruiter),
            (
                sponsor,
                stake.token.clone(),
                amount,
                record.amount,
                record.unbonding_release_ledger,
            ),
        );
    }

    /// Pay the sponsor's unbonding stake behind `recruiter` back to the
    /// sponsor once the unbonding delay has elapsed. Only the sponsor that
    /// unstaked it can withdraw it. Returns the amount transferred.
    ///
    /// # Panics
    /// - `"NoUnbondingStake"` — the sponsor has nothing unbonding.
    /// - `"UnbondingNotElapsed"` — the unbonding delay has not elapsed yet.
    ///
    /// # Events
    /// `("sponsor_stake_withdrawn", recruiter)` with `(sponsor, token, amount)`.
    pub fn withdraw_sponsor_stake(env: Env, sponsor: Address, recruiter: Address) -> i128 {
        sponsor.require_auth();
        let sponsor_key = DataKey4::SponsorStake(recruiter.clone(), sponsor.clone());
        let mut record: SponsorStake = env
            .storage()
            .persistent()
            .get(&sponsor_key)
            .unwrap_or_else(|| panic!("NoUnbondingStake"));
        if record.unbonding_amount <= 0 {
            panic!("NoUnbondingStake");
        }
        if env.ledger().sequence() < record.unbonding_release_ledger {
            panic!("UnbondingNotElapsed");
        }

        let amount = record.unbonding_amount;
        let token = record.token.clone();
        record.unbonding_amount = 0;
        record.unbonding_release_ledger = 0;
        if record.amount == 0 {
            env.storage().persistent().remove(&sponsor_key);
            let mut sponsors = Self::stake_sponsor_addresses(&env, &recruiter);
            if let Some(pos) = sponsors.first_index_of(sponsor.clone()) {
                sponsors.remove(pos);
            }
            Self::set_stake_sponsors(&env, &recruiter, &sponsors);
        } else {
            env.storage().persistent().set(&sponsor_key, &record);
            env.storage()
                .persistent()
                .extend_ttl(&sponsor_key, 100_000, 6_300_000);
        }

        token::Client::new(&env, &token).transfer(
            &env.current_contract_address(),
            &sponsor,
            &amount,
        );
        env.events().publish(
            (Symbol::new(&env, "sponsor_stake_withdrawn"), recruiter),
            (sponsor, token, amount),
        );
        amount
    }

    /// Every sponsor backing `recruiter`'s stake, with its record, in
    /// first-sponsored order. Empty when no one sponsors the recruiter.
    /// A sponsor's `amount` is included in the recruiter's
    /// `get_recruiter_stake` amount and tier bonus.
    pub fn get_stake_sponsors(env: Env, recruiter: Address) -> Vec<(Address, SponsorStake)> {
        let mut out = Vec::new(&env);
        for sponsor in Self::stake_sponsor_addresses(&env, &recruiter).iter() {
            if let Some(record) = env
                .storage()
                .persistent()
                .get::<DataKey4, SponsorStake>(&DataKey4::SponsorStake(
                    recruiter.clone(),
                    sponsor.clone(),
                ))
            {
                out.push_back((sponsor, record));
            }
        }
        out
    }

    /// The recruiter's stake record, or `None` if they have never staked (or
    /// have fully withdrawn).
    pub fn get_recruiter_stake(env: Env, recruiter: Address) -> Option<RecruiterStake> {
        env.storage()
            .persistent()
            .get(&DataKey3::RecruiterStake(recruiter))
    }

    /// Extra active slots the recruiter's current active stake earns; `0`
    /// with no qualifying stake.
    pub fn get_recruiter_stake_bonus(env: Env, recruiter: Address) -> u32 {
        match Self::get_recruiter_stake(env.clone(), recruiter) {
            Some(stake) => Self::stake_bonus_for(&env, &stake.token, stake.amount),
            None => 0,
        }
    }

    /// The active-engagement cap `create_engagement` enforces for this
    /// recruiter; `0` means unlimited.
    ///
    /// Effective cap = admin base cap (`get_max_active_per_recruiter`) + the
    /// stake tier bonus, further limited by the recruiter's own
    /// `set_recruiter_active_cap` when that is lower. With no admin base cap
    /// the admin side is unlimited and the bonus has no effect.
    pub fn get_recruiter_effective_cap(env: Env, recruiter: Address) -> u32 {
        Self::recruiter_effective_cap_internal(&env, &recruiter).unwrap_or(0)
    }

    /// Effective cap for the recruiter's current stake; `None` ⇒ unlimited.
    pub(crate) fn recruiter_effective_cap_internal(env: &Env, recruiter: &Address) -> Option<u32> {
        let bonus = match Self::get_recruiter_stake(env.clone(), recruiter.clone()) {
            Some(stake) => Self::stake_bonus_for(env, &stake.token, stake.amount),
            None => 0,
        };
        Self::combine_recruiter_caps(env, recruiter, bonus)
    }

    /// Effective cap the recruiter would have with `amount` staked in `token`.
    fn effective_cap_for_stake(
        env: &Env,
        recruiter: &Address,
        token: &Address,
        amount: i128,
    ) -> Option<u32> {
        let bonus = Self::stake_bonus_for(env, token, amount);
        Self::combine_recruiter_caps(env, recruiter, bonus)
    }

    /// `min(personal cap, admin cap + bonus)`, treating `0` / unset as no
    /// limit on either side.
    fn combine_recruiter_caps(env: &Env, recruiter: &Address, bonus: u32) -> Option<u32> {
        let personal_cap: u32 = env
            .storage()
            .persistent()
            .get(&DataKey2::RecruiterActiveCap(recruiter.clone()))
            .unwrap_or(0);
        let admin_cap: u32 = env
            .storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::MaxActivePerRecruiter))
            .unwrap_or(0);
        let admin_cap = if admin_cap == 0 {
            0
        } else {
            admin_cap.saturating_add(bonus)
        };
        match (personal_cap, admin_cap) {
            (0, 0) => None,
            (0, c) | (c, 0) => Some(c),
            (p, a) => Some(p.min(a)),
        }
    }

    /// Panics `UnstakeBelowActiveCount` when moving the recruiter's stake in
    /// `token` from `current` to `remaining` would shrink the effective cap
    /// below their active engagement count.
    fn ensure_unstake_keeps_cap(
        env: &Env,
        recruiter: &Address,
        token: &Address,
        current: i128,
        remaining: i128,
    ) {
        let old_cap = Self::effective_cap_for_stake(env, recruiter, token, current);
        let new_cap = Self::effective_cap_for_stake(env, recruiter, token, remaining);
        if let Some(cap) = new_cap {
            let shrinks = match old_cap {
                Some(old) => cap < old,
                None => true,
            };
            if shrinks && cap < Self::recruiter_active_count(env, recruiter) {
                panic!("UnstakeBelowActiveCount");
            }
        }
    }

    /// Sponsors backing `recruiter`'s stake, in first-sponsored order.
    fn stake_sponsor_addresses(env: &Env, recruiter: &Address) -> Vec<Address> {
        env.storage()
            .persistent()
            .get::<DataKey4, Vec<Address>>(&DataKey4::StakeSponsors(recruiter.clone()))
            .unwrap_or(Vec::new(env))
    }

    /// Store the sponsor list for `recruiter`, or remove it once empty.
    fn set_stake_sponsors(env: &Env, recruiter: &Address, sponsors: &Vec<Address>) {
        let key = DataKey4::StakeSponsors(recruiter.clone());
        if sponsors.is_empty() {
            env.storage().persistent().remove(&key);
        } else {
            env.storage().persistent().set(&key, sponsors);
            env.storage()
                .persistent()
                .extend_ttl(&key, 100_000, 6_300_000);
        }
    }

    /// Active stake behind `recruiter` that belongs to sponsors rather than
    /// the recruiter.
    fn sponsored_active_total(env: &Env, recruiter: &Address) -> i128 {
        let mut total = 0i128;
        for sponsor in Self::stake_sponsor_addresses(env, recruiter).iter() {
            if let Some(record) = env
                .storage()
                .persistent()
                .get::<DataKey4, SponsorStake>(&DataKey4::SponsorStake(recruiter.clone(), sponsor))
            {
                total += record.amount;
            }
        }
        total
    }

    /// Extra slots earned by `amount` staked in `token`: the highest tier met,
    /// or `0` when `token` is not the configured stake token.
    fn stake_bonus_for(env: &Env, token: &Address, amount: i128) -> u32 {
        let (stake_token, tiers) = match Self::get_recruiter_stake_tiers(env.clone()) {
            Some(cfg) => cfg,
            None => return 0,
        };
        if *token != stake_token {
            return 0;
        }
        let mut bonus = 0u32;
        for tier in tiers.iter() {
            if amount >= tier.min_stake {
                bonus = tier.extra_active_slots;
            }
        }
        bonus
    }

    // ----------------------------------------------------------
    // ISSUE #764 — RECRUITER STAKE SLASHING ON LOST DISPUTES
    // ----------------------------------------------------------

    /// Admin sets the share of a recruiter's own stake, in basis points, that
    /// is slashed to the company when a dispute resolves against the
    /// recruiter. Must be ≤ 10 000; `0` (the default) disables slashing.
    ///
    /// Covers the recruiter's own active and unbonding stake. Sponsored stake
    /// is never slashed. Applies to disputes resolved after the change.
    ///
    /// # Panics
    /// - `"InvalidStakeSlashBps"` — `bps` exceeds 10 000.
    ///
    /// # Events
    /// `("stake_slash_bps_set",)` with `bps`.
    pub fn set_stake_slash_bps(env: Env, admin: Address, bps: u32) {
        Self::assert_admin(&env, &admin);
        if bps > FULL_SPLIT_BPS {
            panic!("InvalidStakeSlashBps");
        }
        env.storage()
            .instance()
            .set(&DataKey3::StakeSlashBps, &bps);
        env.events()
            .publish((Symbol::new(&env, "stake_slash_bps_set"),), bps);
    }

    /// Stake slash share in basis points; `0` when slashing is disabled.
    pub fn get_stake_slash_bps(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey3::StakeSlashBps)
            .unwrap_or(0)
    }

    /// Slash the configured share of the recruiter's own active and unbonding
    /// stake to `company`. Reducing active stake lowers the stake tier at
    /// once. Called when a dispute resolves against the recruiter.
    ///
    /// # Events
    /// `("recruiter_stake_slashed", recruiter)` with
    /// `(company, token, slashed_active, slashed_unbonding, new_stake)`.
    pub(crate) fn slash_recruiter_stake(env: &Env, recruiter: &Address, company: &Address) {
        let bps = Self::get_stake_slash_bps(env.clone()) as i128;
        if bps == 0 {
            return;
        }
        let key = DataKey3::RecruiterStake(recruiter.clone());
        let mut stake: RecruiterStake = match env.storage().persistent().get(&key) {
            Some(stake) => stake,
            None => return,
        };
        let own_active = stake.amount - Self::sponsored_active_total(env, recruiter);
        let slashed_active = own_active * bps / (FULL_SPLIT_BPS as i128);
        let slashed_unbonding = stake.unbonding_amount * bps / (FULL_SPLIT_BPS as i128);
        let total = slashed_active + slashed_unbonding;
        if total <= 0 {
            return;
        }

        stake.amount -= slashed_active;
        stake.unbonding_amount -= slashed_unbonding;
        if stake.unbonding_amount == 0 {
            stake.unbonding_release_ledger = 0;
        }
        if stake.amount == 0 && stake.unbonding_amount == 0 {
            env.storage().persistent().remove(&key);
        } else {
            env.storage().persistent().set(&key, &stake);
            env.storage()
                .persistent()
                .extend_ttl(&key, 100_000, 6_300_000);
        }

        token::Client::new(env, &stake.token).transfer(
            &env.current_contract_address(),
            company,
            &total,
        );
        env.events().publish(
            (Symbol::new(env, "recruiter_stake_slashed"), recruiter.clone()),
            (
                company.clone(),
                stake.token.clone(),
                slashed_active,
                slashed_unbonding,
                stake.amount,
            ),
        );
    }
}
