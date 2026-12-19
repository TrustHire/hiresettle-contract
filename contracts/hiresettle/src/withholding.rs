//! Withholding split and payout fee quote views (issue #670), and
//! withholding totals and certificates for tax reporting (issue #803).

use soroban_sdk::{contractimpl, Address, BytesN, Env, String, Symbol};
use crate::*;

#[contractimpl]
impl HireSettleContract {
    /// Show how a gross milestone amount is split for an engagement: platform
    /// fee, withholding, and the net reaching the recruiter side.
    pub fn get_payout_breakdown(env: Env, engagement_id: String, gross: i128) -> PayoutBreakdown {
        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        let platform_bps = Self::payout_fee_bps(&env, &engagement_id, &engagement);
        let platform_fee = Self::platform_fee_amount(&env, &engagement_id, gross, platform_bps);
        let after_platform = gross - platform_fee;
        let withholding = if engagement.withholding_address.is_some() {
            after_platform
                .checked_mul(engagement.withholding_bps as i128)
                .map(|v| v / FULL_SPLIT_BPS as i128)
                .unwrap_or(0)
                .min(after_platform.max(0))
        } else {
            0
        };
        let withholding_bps = engagement.withholding_bps;
        let after_withholding = after_platform - withholding;
        let candidate_referral = match Self::candidate_referrer_of(&env, &engagement_id) {
            Some((_, bps)) => after_withholding
                .checked_mul(bps as i128)
                .map(|v| v / FULL_SPLIT_BPS as i128)
                .unwrap_or(0)
                .min(after_withholding.max(0)),
            None => 0,
        };
        PayoutBreakdown {
            gross,
            platform_fee,
            withholding,
            candidate_referral,
            net: after_withholding - candidate_referral,
            total_bps: platform_bps.saturating_add(withholding_bps),
        }
    }

    /// Configured withholding `(address, bps)` for an engagement, if any.
    pub fn get_withholding(env: Env, engagement_id: String) -> Option<(soroban_sdk::Address, u32)> {
        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        engagement
            .withholding_address
            .map(|address| (address, engagement.withholding_bps))
    }

    // ----------------------------------------------------------
    // ISSUE #803 — WITHHOLDING TOTALS & CERTIFICATES
    // ----------------------------------------------------------

    /// Cumulative withholding attributed to `recruiter` in `token`, across
    /// every engagement and year. Co-recruiter and N-way splits are
    /// attributed with the same shares the payout itself uses.
    pub fn get_withholding_totals(env: Env, recruiter: Address, token: Address) -> i128 {
        env.storage()
            .persistent()
            .get(&DataKey4::WithholdingTotal(recruiter, token))
            .unwrap_or(0)
    }

    /// Withholding attributed to `recruiter` in `token` during UTC calendar
    /// `year` (taken from the ledger timestamp at payout).
    pub fn get_withholding_period_total(
        env: Env,
        recruiter: Address,
        token: Address,
        year: u32,
    ) -> i128 {
        env.storage()
            .persistent()
            .get(&DataKey4::WithholdingPeriodTotal(recruiter, token, year))
            .unwrap_or(0)
    }

    /// Cumulative withholding transferred out of `engagement_id`; equals the
    /// sum of its `withholding_transferred` event amounts.
    pub fn get_engagement_withheld(env: Env, engagement_id: String) -> i128 {
        env.storage()
            .persistent()
            .get(&DataKey4::EngagementWithheld(engagement_id))
            .unwrap_or(0)
    }

    /// The withholding address attaches the hash of its withholding
    /// certificate for `recruiter`, `token` and UTC calendar `year`. The
    /// certificate records the amount this address withheld for that period
    /// at the time of attaching. Attaching again replaces the certificate
    /// (e.g. an amended one) and refreshes the amount.
    ///
    /// # Panics
    /// - `"NoWithholdingForPeriod"` — `withholder` has not received any
    ///   withholding for `recruiter` in `token` during `year`.
    ///
    /// # Events
    /// `("withholding_cert_attached", recruiter)` with
    /// `(withholder, token, year, certificate_hash, amount)`.
    pub fn attach_withholding_certificate(
        env: Env,
        withholder: Address,
        recruiter: Address,
        token: Address,
        year: u32,
        certificate_hash: BytesN<32>,
    ) {
        withholder.require_auth();
        let amount: i128 = env
            .storage()
            .persistent()
            .get(&DataKey4::WithheldBy(
                withholder.clone(),
                recruiter.clone(),
                token.clone(),
                year,
            ))
            .unwrap_or(0);
        if amount <= 0 {
            panic!("NoWithholdingForPeriod");
        }
        let key = DataKey4::WithholdingCertificate(
            withholder.clone(),
            recruiter.clone(),
            token.clone(),
            year,
        );
        let certificate = WithholdingCertificate {
            certificate_hash: certificate_hash.clone(),
            amount,
            attached_at_ledger: env.ledger().sequence(),
        };
        env.storage().persistent().set(&key, &certificate);
        env.storage().persistent().extend_ttl(&key, 100_000, 6_300_000);
        env.events().publish(
            (Symbol::new(&env, "withholding_cert_attached"), recruiter),
            (withholder, token, year, certificate_hash, amount),
        );
    }

    /// The certificate `withholder` attached for `recruiter`, `token` and
    /// `year`, if any.
    pub fn get_withholding_certificate(
        env: Env,
        withholder: Address,
        recruiter: Address,
        token: Address,
        year: u32,
    ) -> Option<WithholdingCertificate> {
        env.storage()
            .persistent()
            .get(&DataKey4::WithholdingCertificate(withholder, recruiter, token, year))
    }

    /// Record `amount` withheld from one payout of `engagement` and sent to
    /// `withholder`: the engagement total, and per-recruiter cumulative,
    /// yearly and per-withholder totals, split between recruiters exactly as
    /// the payout is (`recruiter_shares`).
    ///
    /// Emits `("withholding_attributed", engagement_id)` with
    /// `(recruiter, amount, year)` for each recruiter with a non-zero share.
    pub(crate) fn record_withholding(
        env: &Env,
        engagement: &Engagement,
        withholder: &Address,
        amount: i128,
    ) {
        if amount <= 0 {
            return;
        }
        Self::add_persistent_i128(
            env,
            &DataKey4::EngagementWithheld(engagement.id.clone()),
            amount,
        );
        let token = &engagement.token;
        let year = Self::utc_year(env.ledger().timestamp());
        for (recruiter, share) in Self::recruiter_shares(env, engagement, amount).iter() {
            if share <= 0 {
                continue;
            }
            Self::add_persistent_i128(
                env,
                &DataKey4::WithholdingTotal(recruiter.clone(), token.clone()),
                share,
            );
            Self::add_persistent_i128(
                env,
                &DataKey4::WithholdingPeriodTotal(recruiter.clone(), token.clone(), year),
                share,
            );
            Self::add_persistent_i128(
                env,
                &DataKey4::WithheldBy(withholder.clone(), recruiter.clone(), token.clone(), year),
                share,
            );
            env.events().publish(
                (Symbol::new(env, "withholding_attributed"), engagement.id.clone()),
                (recruiter, share, year),
            );
        }
    }

    fn add_persistent_i128(env: &Env, key: &DataKey4, delta: i128) {
        let current: i128 = env.storage().persistent().get(key).unwrap_or(0);
        env.storage().persistent().set(key, &(current + delta));
        env.storage().persistent().extend_ttl(key, 100_000, 6_300_000);
    }

    /// Proleptic Gregorian UTC calendar year of a Unix `timestamp`
    /// (days-to-civil conversion; exact across leap years).
    pub(crate) fn utc_year(timestamp: u64) -> u32 {
        let days = (timestamp / 86_400) as i64;
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let year = yoe + era * 400 + if mp >= 10 { 1 } else { 0 };
        year as u32
    }
}
