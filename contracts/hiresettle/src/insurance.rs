//! Issue #662 — optional per-engagement insurance pool.
//!
//! Premiums are an additive line item on insured payouts. They are never part
//! of the platform-fee base and are credited to a per-token pool held by the
//! contract. Claims are admin-controlled and capped by the premiums an
//! engagement has actually paid, multiplied by the configured multiplier.
//! Companies may also file a claim (issue #760) that the engagement's arbiter
//! panel approves by quorum; admin `pay_insurance_claim` remains as an override.

use soroban_sdk::{contractimpl, token, Address, BytesN, Env, String, Symbol, Vec};
use crate::*;

#[contractimpl]
impl HireSettleContract {
    /// Configure the premium rate (bps of each payout) and the claim cap as a
    /// multiple of premiums paid (10_000 = 1x).
    pub fn set_insurance_config(
        env: Env,
        admin: Address,
        premium_bps: u32,
        claim_multiplier_bps: u32,
    ) {
        Self::assert_admin(&env, &admin);
        if premium_bps > FULL_SPLIT_BPS || claim_multiplier_bps > 1_000_000 {
            panic!("InvalidInsuranceConfig");
        }
        env.storage()
            .instance()
            .set(&DataKey4::InsurancePremiumBps, &premium_bps);
        env.storage().instance().set(
            &DataKey4::InsuranceClaimMultiplierBps,
            &claim_multiplier_bps,
        );
        env.events().publish(
            (Symbol::new(&env, "insurance_config_set"),),
            (premium_bps, claim_multiplier_bps),
        );
    }

    /// `(premium_bps, claim_multiplier_bps)`, or `(0, 10_000)` by default.
    pub fn get_insurance_config(env: Env) -> (u32, u32) {
        let premium_bps = env
            .storage()
            .instance()
            .get(&DataKey4::InsurancePremiumBps)
            .unwrap_or(0);
        let multiplier = env
            .storage()
            .instance()
            .get(&DataKey4::InsuranceClaimMultiplierBps)
            .unwrap_or(10_000);
        (premium_bps, multiplier)
    }

    /// Insurance pool balance for a token, in that token's smallest unit.
    pub fn get_insurance_pool_balance(env: Env, token: Address) -> i128 {
        env.storage()
            .persistent()
            .get(&DataKey4::InsurancePool(token))
            .unwrap_or(0)
    }

    /// Issue #762: admin sets the maximum cumulative insurance payout a single
    /// company may draw from a token's pool. `0` means unlimited.
    pub fn set_max_coverage_per_company(
        env: Env,
        admin: Address,
        token: Address,
        max_coverage: i128,
    ) {
        Self::assert_admin(&env, &admin);
        if max_coverage < 0 {
            panic!("InvalidCoverageCap");
        }
        let key = DataKey4::MaxCoveragePerCompany(token.clone());
        env.storage().persistent().set(&key, &max_coverage);
        env.storage().persistent().extend_ttl(&key, 100_000, 6_300_000);
        env.events().publish(
            (Symbol::new(&env, "max_coverage_per_company_set"),),
            (token, max_coverage),
        );
    }

    /// Issue #762: cumulative insurance claim payouts made to a company in a token.
    pub fn get_company_insurance_usage(env: Env, company: Address, token: Address) -> i128 {
        env.storage()
            .persistent()
            .get(&DataKey4::CompanyInsuranceUsage(company, token))
            .unwrap_or(0)
    }

    /// Premiums paid by one engagement in its own token.
    pub fn get_engagement_insurance_premium(env: Env, engagement_id: String) -> i128 {
        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        env.storage()
            .persistent()
            .get(&DataKey4::EngagementInsurancePremiums(
                engagement_id,
                engagement.token,
            ))
            .unwrap_or(0)
    }

    /// Premium that would be charged on `gross_amount` for an engagement.
    /// Additive to fee quotes; it is not included in the platform fee.
    pub fn get_insurance_premium_quote(
        env: Env,
        engagement_id: String,
        gross_amount: i128,
    ) -> i128 {
        if !env
            .storage()
            .persistent()
            .get::<DataKey4, bool>(&DataKey4::EngagementInsured(engagement_id))
            .unwrap_or(false)
            || gross_amount <= 0
        {
            return 0;
        }
        let premium_bps: u32 = env
            .storage()
            .instance()
            .get(&DataKey4::InsurancePremiumBps)
            .unwrap_or(0);
        (gross_amount * premium_bps as i128) / 10_000
    }

    /// Pay a claim from a token's insurance pool. Capped by the premiums paid
    /// on that engagement times the configured multiplier; admin-only. This is
    /// the override path: it does not require a filed claim or an arbiter vote.
    pub fn pay_insurance_claim(
        env: Env,
        admin: Address,
        engagement_id: String,
        amount: i128,
        recipient: Address,
    ) {
        Self::assert_admin(&env, &admin);
        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        Self::settle_insurance_payout(&env, &engagement, &engagement_id, amount, &recipient, &admin);
    }

    /// Issue #760: company opens an insurance claim on an insured engagement,
    /// backed by `evidence_hash`. The engagement's arbiter panel then votes via
    /// [`Self::vote_insurance_claim`]; the claim lapses if quorum is not reached
    /// within `INSURANCE_CLAIM_VOTING_LEDGERS`. A new claim may be filed only
    /// after the previous one has lapsed, and never after one has been paid.
    ///
    /// # Panics
    /// - `"unauthorized"` — the caller is not the engagement's company.
    /// - `"NoInsuranceCoverage"` — the engagement has no premiums to claim against.
    /// - `"ClaimAlreadyOpen"` — an unlapsed claim is already filed.
    /// - `"ClaimAlreadyPaid"` — a claim on this engagement has already been paid.
    ///
    /// # Events
    /// Emits `("insurance_claim_filed", engagement_id)` with `(company, evidence_hash)`.
    pub fn file_insurance_claim(
        env: Env,
        company: Address,
        engagement_id: String,
        evidence_hash: BytesN<32>,
    ) {
        company.require_auth();
        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        if engagement.company != company {
            panic!("{}", ERR_UNAUTHORIZED);
        }
        if Self::insurance_claim_cap(&env, &engagement, &engagement_id) <= 0 {
            panic!("NoInsuranceCoverage");
        }
        let key = DataKey4::EngagementInsuranceClaim(engagement_id.clone());
        let now = env.ledger().sequence();
        if let Some(existing) = env.storage().persistent().get::<_, InsuranceClaim>(&key) {
            if existing.paid {
                panic!("ClaimAlreadyPaid");
            }
            if now <= existing.voting_deadline_ledger {
                panic!("ClaimAlreadyOpen");
            }
        }
        let claim = InsuranceClaim {
            evidence_hash: evidence_hash.clone(),
            filed_at_ledger: now,
            voting_deadline_ledger: now.saturating_add(INSURANCE_CLAIM_VOTING_LEDGERS),
            approvals: Vec::new(&env),
            paid: false,
        };
        env.storage().persistent().set(&key, &claim);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
        env.events().publish(
            (Symbol::new(&env, "insurance_claim_filed"), engagement_id),
            (company, evidence_hash),
        );
    }

    /// Issue #760: an arbiter on the engagement's panel approves the open
    /// insurance claim. Approvals are weighted like dispute votes. Once the
    /// approving weight reaches the engagement's quorum, the claim is paid out
    /// to the company for the amount [`Self::insurance_claim_payout`] allows,
    /// through the same checks as `pay_insurance_claim`. If the pool or the
    /// company's coverage cap has nothing to pay, the approval is recorded and
    /// the claim stays open.
    ///
    /// # Panics
    /// - `"unauthorized"` — the caller is not on the engagement's arbiter panel.
    /// - `"NoInsuranceClaim"` — no claim has been filed for the engagement.
    /// - `"ClaimAlreadyPaid"` — the claim has already been paid.
    /// - `"ClaimLapsed"` — the voting deadline has passed.
    /// - `"AlreadyVoted"` — this arbiter has already approved the claim.
    ///
    /// # Events
    /// Emits `("insurance_claim_voted", engagement_id)` with `(arbiter, approved_weight)`
    /// when quorum is not yet reached. Quorum emits `insurance_claim_paid` instead.
    pub fn vote_insurance_claim(env: Env, arbiter: Address, engagement_id: String) {
        arbiter.require_auth();
        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        if !engagement.arbiters.contains(&arbiter) {
            panic!("{}", ERR_UNAUTHORIZED);
        }
        let key = DataKey4::EngagementInsuranceClaim(engagement_id.clone());
        let mut claim: InsuranceClaim = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| panic!("NoInsuranceClaim"));
        if claim.paid {
            panic!("ClaimAlreadyPaid");
        }
        if env.ledger().sequence() > claim.voting_deadline_ledger {
            panic!("ClaimLapsed");
        }
        if claim.approvals.contains(&arbiter) {
            panic!("AlreadyVoted");
        }
        claim.approvals.push_back(arbiter.clone());

        let mut approved_weight: u32 = 0;
        for (slot, member) in engagement.arbiters.iter().enumerate() {
            if claim.approvals.contains(&member) {
                approved_weight += Self::arbiter_weight(&engagement, slot as u32);
            }
        }

        if approved_weight < engagement.quorum {
            env.storage().persistent().set(&key, &claim);
            env.storage()
                .persistent()
                .extend_ttl(&key, 100_000, 6_300_000);
            env.events().publish(
                (Symbol::new(&env, "insurance_claim_voted"), engagement_id),
                (arbiter, approved_weight),
            );
            return;
        }

        let amount = Self::insurance_claim_payout(&env, &engagement, &engagement_id);
        if amount <= 0 {
            env.storage().persistent().set(&key, &claim);
            env.storage()
                .persistent()
                .extend_ttl(&key, 100_000, 6_300_000);
            return;
        }
        claim.paid = true;
        env.storage().persistent().set(&key, &claim);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
        let recipient = engagement.company.clone();
        Self::settle_insurance_payout(&env, &engagement, &engagement_id, amount, &recipient, &arbiter);
    }

    /// Issue #760: the insurance claim filed on an engagement, if any. A claim
    /// is lapsed when it is unpaid and `env.ledger().sequence()` is past its
    /// `voting_deadline_ledger`.
    pub fn get_insurance_claim(env: Env, engagement_id: String) -> Option<InsuranceClaim> {
        env.storage()
            .persistent()
            .get(&DataKey4::EngagementInsuranceClaim(engagement_id))
    }

    /// Maximum amount an engagement's premiums allow in claims: premiums paid
    /// times the claim multiplier. Shared by both payout paths.
    pub(crate) fn insurance_claim_cap(
        env: &Env,
        engagement: &Engagement,
        engagement_id: &String,
    ) -> i128 {
        let premiums: i128 = env
            .storage()
            .persistent()
            .get(&DataKey4::EngagementInsurancePremiums(
                engagement_id.clone(),
                engagement.token.clone(),
            ))
            .unwrap_or(0);
        let multiplier: u32 = env
            .storage()
            .instance()
            .get(&DataKey4::InsuranceClaimMultiplierBps)
            .unwrap_or(10_000);
        (premiums * multiplier as i128) / 10_000
    }

    /// Issue #760: the largest payout a quorum-approved claim can take now:
    /// the claim cap, the pool balance, and the company's remaining per-token
    /// coverage (issue #762) when that cap is set.
    pub(crate) fn insurance_claim_payout(
        env: &Env,
        engagement: &Engagement,
        engagement_id: &String,
    ) -> i128 {
        let balance: i128 = env
            .storage()
            .persistent()
            .get(&DataKey4::InsurancePool(engagement.token.clone()))
            .unwrap_or(0);
        let mut amount = Self::insurance_claim_cap(env, engagement, engagement_id).min(balance);
        let max_coverage: i128 = env
            .storage()
            .persistent()
            .get(&DataKey4::MaxCoveragePerCompany(engagement.token.clone()))
            .unwrap_or(0);
        if max_coverage > 0 {
            let used: i128 = env
                .storage()
                .persistent()
                .get(&DataKey4::CompanyInsuranceUsage(
                    engagement.company.clone(),
                    engagement.token.clone(),
                ))
                .unwrap_or(0);
            amount = amount.min((max_coverage - used).max(0));
        }
        amount.max(0)
    }

    /// Shared payout path for `pay_insurance_claim` and quorum-approved claims.
    /// Enforces the pool balance, the claim multiplier cap, and the per-company
    /// coverage cap (issue #762) before transferring `amount` to `recipient`.
    pub(crate) fn settle_insurance_payout(
        env: &Env,
        engagement: &Engagement,
        engagement_id: &String,
        amount: i128,
        recipient: &Address,
        actor: &Address,
    ) {
        if amount <= 0 {
            panic!("InvalidAmount");
        }
        let pool_key = DataKey4::InsurancePool(engagement.token.clone());
        let balance: i128 = env.storage().persistent().get(&pool_key).unwrap_or(0);
        if amount > balance {
            panic!("InsurancePoolInsufficient");
        }
        let cap = Self::insurance_claim_cap(env, engagement, engagement_id);
        if amount > cap {
            panic!("InsuranceClaimCapExceeded");
        }
        // Issue #762: per-company cumulative cap per token. Usage is tracked
        // unconditionally; the cap is only enforced when non-zero.
        let usage_key = DataKey4::CompanyInsuranceUsage(
            engagement.company.clone(),
            engagement.token.clone(),
        );
        let used: i128 = env.storage().persistent().get(&usage_key).unwrap_or(0);
        let max_coverage: i128 = env
            .storage()
            .persistent()
            .get(&DataKey4::MaxCoveragePerCompany(engagement.token.clone()))
            .unwrap_or(0);
        if max_coverage > 0 && used + amount > max_coverage {
            panic!("CompanyCoverageCapExceeded");
        }
        env.storage().persistent().set(&usage_key, &(used + amount));
        env.storage()
            .persistent()
            .extend_ttl(&usage_key, 100_000, 6_300_000);
        env.storage().persistent().set(&pool_key, &(balance - amount));
        token::Client::new(env, &engagement.token).transfer(
            &env.current_contract_address(),
            recipient,
            &amount,
        );
        env.events().publish(
            (
                Symbol::new(env, "insurance_claim_paid"),
                engagement_id.clone(),
            ),
            (actor.clone(), amount, recipient.clone()),
        );
    }

    /// Issue #761: deposit `amount` of `token` into the insurance pool as an
    /// underwriter. Shares are minted at the current share price, so premiums
    /// already in the pool accrue to existing underwriters. Returns the shares
    /// minted.
    ///
    /// # Panics
    /// - `"InvalidAmount"` — `amount <= 0`, or it mints zero shares.
    pub fn underwrite(env: Env, provider: Address, token: Address, amount: i128) -> i128 {
        provider.require_auth();
        if amount <= 0 {
            panic!("InvalidAmount");
        }
        let pool_key = DataKey4::InsurancePool(token.clone());
        let total_key = DataKey4::UnderwriterTotalShares(token.clone());
        let pool: i128 = env.storage().persistent().get(&pool_key).unwrap_or(0);
        let total_shares: i128 = env.storage().persistent().get(&total_key).unwrap_or(0);
        let shares = Self::underwriter_shares_for_amount(amount, total_shares, pool);
        if shares <= 0 {
            panic!("InvalidAmount");
        }

        token::Client::new(&env, &token).transfer(
            &provider,
            &env.current_contract_address(),
            &amount,
        );
        env.storage().persistent().set(&pool_key, &(pool + amount));
        env.storage()
            .persistent()
            .set(&total_key, &(total_shares + shares));
        let shares_key = DataKey4::UnderwriterShares(provider.clone(), token.clone());
        let held: i128 = env.storage().persistent().get(&shares_key).unwrap_or(0);
        env.storage().persistent().set(&shares_key, &(held + shares));
        for key in [&pool_key, &total_key, &shares_key] {
            env.storage()
                .persistent()
                .extend_ttl(key, 100_000, 6_300_000);
        }
        env.events().publish(
            (Symbol::new(&env, "underwriting_deposited"), provider),
            (token, amount, shares),
        );
        shares
    }

    /// Issue #761: queue `shares` of an underwriter's active position for
    /// withdrawal. They stop being active immediately but remain outstanding
    /// (and keep absorbing claims) until [`Self::claim_underwriting_withdrawal`]
    /// is called after the unbonding delay. Re-queuing restarts the delay.
    ///
    /// # Panics
    /// - `"InvalidAmount"` — `shares <= 0`.
    /// - `"InsufficientUnderwriterShares"` — `shares` exceeds active shares.
    pub fn withdraw_underwriting(env: Env, provider: Address, token: Address, shares: i128) {
        provider.require_auth();
        if shares <= 0 {
            panic!("InvalidAmount");
        }
        let shares_key = DataKey4::UnderwriterShares(provider.clone(), token.clone());
        let held: i128 = env.storage().persistent().get(&shares_key).unwrap_or(0);
        if shares > held {
            panic!("InsufficientUnderwriterShares");
        }
        env.storage().persistent().set(&shares_key, &(held - shares));
        env.storage()
            .persistent()
            .extend_ttl(&shares_key, 100_000, 6_300_000);

        let unbond_key = DataKey4::UnderwriterUnbonding(provider.clone(), token.clone());
        let mut unbond: UnderwriterUnbond = env
            .storage()
            .persistent()
            .get(&unbond_key)
            .unwrap_or(UnderwriterUnbond {
                shares: 0,
                release_ledger: 0,
            });
        unbond.shares += shares;
        unbond.release_ledger = env
            .ledger()
            .sequence()
            .saturating_add(UNDERWRITING_UNBONDING_DELAY_LEDGERS);
        env.storage().persistent().set(&unbond_key, &unbond);
        env.storage()
            .persistent()
            .extend_ttl(&unbond_key, 100_000, 6_300_000);

        env.events().publish(
            (Symbol::new(&env, "underwriting_withdrawal_queued"), provider),
            (token, shares, unbond.release_ledger),
        );
    }

    /// Issue #761: pay out the queued underwriter shares once the unbonding
    /// delay has elapsed, at the share price current at claim time. Returns the
    /// amount transferred. The payout never exceeds the pool, so it cannot
    /// reach funds held by other underwriters' shares.
    ///
    /// # Panics
    /// - `"NoUnbondingUnderwriting"` — nothing is queued.
    /// - `"UnbondingNotElapsed"` — the unbonding delay has not elapsed yet.
    pub fn claim_underwriting_withdrawal(env: Env, provider: Address, token: Address) -> i128 {
        provider.require_auth();
        let unbond_key = DataKey4::UnderwriterUnbonding(provider.clone(), token.clone());
        let unbond: UnderwriterUnbond = env
            .storage()
            .persistent()
            .get(&unbond_key)
            .unwrap_or_else(|| panic!("NoUnbondingUnderwriting"));
        if unbond.shares <= 0 {
            panic!("NoUnbondingUnderwriting");
        }
        if env.ledger().sequence() < unbond.release_ledger {
            panic!("UnbondingNotElapsed");
        }

        let pool_key = DataKey4::InsurancePool(token.clone());
        let total_key = DataKey4::UnderwriterTotalShares(token.clone());
        let pool: i128 = env.storage().persistent().get(&pool_key).unwrap_or(0);
        let total_shares: i128 = env.storage().persistent().get(&total_key).unwrap_or(0);
        let amount = Self::underwriter_assets_for_shares(unbond.shares, total_shares, pool);

        env.storage().persistent().set(&pool_key, &(pool - amount));
        env.storage()
            .persistent()
            .set(&total_key, &(total_shares - unbond.shares));
        env.storage().persistent().remove(&unbond_key);
        env.storage()
            .persistent()
            .extend_ttl(&pool_key, 100_000, 6_300_000);
        env.storage()
            .persistent()
            .extend_ttl(&total_key, 100_000, 6_300_000);

        if amount > 0 {
            token::Client::new(&env, &token).transfer(
                &env.current_contract_address(),
                &provider,
                &amount,
            );
        }
        env.events().publish(
            (Symbol::new(&env, "underwriting_withdrawn"), provider),
            (token, unbond.shares, amount),
        );
        amount
    }

    /// Issue #761: active underwriter shares held by `provider` in `token`.
    pub fn get_underwriter_shares(env: Env, provider: Address, token: Address) -> i128 {
        env.storage()
            .persistent()
            .get(&DataKey4::UnderwriterShares(provider, token))
            .unwrap_or(0)
    }

    /// Issue #761: `(shares, release_ledger)` queued for withdrawal by
    /// `provider` in `token`, or `(0, 0)`.
    pub fn get_underwriting_unbond(env: Env, provider: Address, token: Address) -> (i128, u32) {
        let unbond: Option<UnderwriterUnbond> = env
            .storage()
            .persistent()
            .get(&DataKey4::UnderwriterUnbonding(provider, token));
        match unbond {
            Some(u) => (u.shares, u.release_ledger),
            None => (0, 0),
        }
    }

    /// Issue #761: total outstanding underwriter shares for a token.
    pub fn get_underwriting_total_shares(env: Env, token: Address) -> i128 {
        env.storage()
            .persistent()
            .get(&DataKey4::UnderwriterTotalShares(token))
            .unwrap_or(0)
    }

    /// Issue #761: current value, in `token`, of `provider`'s active and
    /// queued underwriter shares.
    pub fn get_underwriter_value(env: Env, provider: Address, token: Address) -> i128 {
        let active = Self::get_underwriter_shares(env.clone(), provider.clone(), token.clone());
        let (queued, _) = Self::get_underwriting_unbond(env.clone(), provider, token.clone());
        let pool: i128 = env
            .storage()
            .persistent()
            .get(&DataKey4::InsurancePool(token.clone()))
            .unwrap_or(0);
        let total = Self::get_underwriting_total_shares(env, token);
        Self::underwriter_assets_for_shares(active + queued, total, pool)
    }

    /// Issue #761: shares minted for depositing `amount` into a pool holding
    /// `pool` with `total_shares` outstanding. Rounds down. The +1 virtual
    /// share and +1 virtual asset keep the price defined for an empty pool and
    /// stop the first depositor from capturing a pre-existing balance.
    pub(crate) fn underwriter_shares_for_amount(
        amount: i128,
        total_shares: i128,
        pool: i128,
    ) -> i128 {
        amount
            .checked_mul(total_shares + 1)
            .expect("InsuranceMathOverflow")
            / (pool + 1)
    }

    /// Issue #761: assets redeemable for `shares` out of `total_shares`
    /// backed by `pool`. Rounds down, so the sum over all holders never
    /// exceeds `pool`.
    pub(crate) fn underwriter_assets_for_shares(
        shares: i128,
        total_shares: i128,
        pool: i128,
    ) -> i128 {
        shares
            .checked_mul(pool + 1)
            .expect("InsuranceMathOverflow")
            / (total_shares + 1)
    }

    /// Insured engagements in `token`, in creation order (issue #794), with
    /// each one's current status. Terminal engagements stay listed. `page` is
    /// 0-indexed; `page_size` is clamped to 100, and a `page_size` of 0 or a
    /// page past the end returns an empty vector.
    pub fn get_insured_engagements(
        env: Env,
        token: Address,
        page: u32,
        page_size: u32,
    ) -> Vec<InsuredEngagement> {
        let mut result = Vec::new(&env);
        let size = page_size.min(MAX_INSURED_PAGE_SIZE);
        let total = Self::get_insured_engagement_count(env.clone(), token.clone());
        let start = page.saturating_mul(size);
        let end = start.saturating_add(size).min(total);
        let storage = env.storage().persistent();
        for i in start..end {
            let engagement_id: String =
                storage.get(&DataKey4::InsuredAt(token.clone(), i)).unwrap();
            let status = Self::get_engagement_internal(&env, &engagement_id).status;
            result.push_back(InsuredEngagement {
                engagement_id,
                status,
            });
        }
        result
    }

    /// Number of insured engagements ever created in `token` (issue #794).
    pub fn get_insured_engagement_count(env: Env, token: Address) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey4::InsuredCount(token))
            .unwrap_or(0)
    }

    /// Append `engagement_id` to `token`'s insured index (issue #794). One
    /// entry per engagement, so pages read only the entries they return.
    pub(crate) fn index_insured_engagement(env: &Env, token: &Address, engagement_id: &String) {
        let count_key = DataKey4::InsuredCount(token.clone());
        let count: u32 = env.storage().persistent().get(&count_key).unwrap_or(0);
        let entry_key = DataKey4::InsuredAt(token.clone(), count);
        env.storage().persistent().set(&entry_key, engagement_id);
        env.storage().persistent().set(&count_key, &(count + 1));
        for key in [entry_key, count_key] {
            env.storage()
                .persistent()
                .extend_ttl(&key, 100_000, 6_300_000);
        }
    }

    /// Credit a premium on an insured payout. Funds stay in the contract and
    /// are tracked per token; the premium is excluded from platform fee math.
    pub(crate) fn collect_insurance_premium(
        env: &Env,
        engagement: &Engagement,
        engagement_id: &String,
        gross_amount: i128,
    ) -> i128 {
        let premium = Self::get_insurance_premium_quote(
            env.clone(),
            engagement_id.clone(),
            gross_amount,
        );
        if premium <= 0 {
            return 0;
        }
        let pool_key = DataKey4::InsurancePool(engagement.token.clone());
        let balance: i128 = env.storage().persistent().get(&pool_key).unwrap_or(0);
        env.storage().persistent().set(&pool_key, &(balance + premium));
        env.storage()
            .persistent()
            .extend_ttl(&pool_key, 100_000, 6_300_000);

        let premiums_key = DataKey4::EngagementInsurancePremiums(
            engagement_id.clone(),
            engagement.token.clone(),
        );
        let paid: i128 = env.storage().persistent().get(&premiums_key).unwrap_or(0);
        env.storage().persistent().set(&premiums_key, &(paid + premium));
        env.storage()
            .persistent()
            .extend_ttl(&premiums_key, 100_000, 6_300_000);

        env.events().publish(
            (
                Symbol::new(env, "insurance_premium_collected"),
                engagement_id.clone(),
            ),
            (engagement.token.clone(), premium),
        );
        premium
    }
}
