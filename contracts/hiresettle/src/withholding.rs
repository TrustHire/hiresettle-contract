//! Withholding split and payout fee quote views (issue #670).

use soroban_sdk::{contractimpl, Env, String};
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
}
