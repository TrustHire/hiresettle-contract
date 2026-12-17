//! Issue #792 — on-chain time-to-fill metrics.
//!
//! When a `Placement` milestone is confirmed, the ledgers from its clock start
//! to the confirmation are added to running totals for the engagement's
//! company and its recruiter. The clock starts at engagement creation; a
//! replacement request restarts it, but only for the placement it reopened.

use soroban_sdk::{contractimpl, Address, Env, String, Symbol};
use crate::*;

#[contractimpl]
impl HireSettleContract {
    /// Time-to-fill totals and averages across every placement confirmed on
    /// `company`'s engagements.
    pub fn get_company_time_to_fill(env: Env, company: Address) -> TimeToFill {
        Self::time_to_fill_stats(&env, &DataKey4::CompanyTimeToFill(company))
    }

    /// Time-to-fill totals and averages across every placement confirmed on
    /// engagements where `recruiter` was the primary recruiter at
    /// confirmation.
    pub fn get_recruiter_time_to_fill(env: Env, recruiter: Address) -> TimeToFill {
        Self::time_to_fill_stats(&env, &DataKey4::RecruiterTimeToFill(recruiter))
    }

    /// Ledger at which a `Placement` milestone was last confirmed, or `None`
    /// if it never was. A later confirmation after a replacement overwrites it.
    pub fn get_placed_at_ledger(
        env: Env,
        engagement_id: String,
        milestone_index: u32,
    ) -> Option<u32> {
        env.storage()
            .persistent()
            .get(&DataKey4::PlacedAt(engagement_id, milestone_index))
    }

    fn time_to_fill_stats(env: &Env, key: &DataKey4) -> TimeToFill {
        let (placements, total_ledgers): (u32, u64) =
            env.storage().persistent().get(key).unwrap_or((0, 0));
        let average_ledgers = total_ledgers.checked_div(placements as u64).unwrap_or(0);
        let lpd = Self::get_ledgers_per_day_internal(env) as u64;
        TimeToFill {
            placements,
            total_ledgers,
            average_ledgers,
            average_seconds: average_ledgers * (86_400u64 / lpd),
        }
    }

    /// Record a confirmed placement: call right after a milestone moves to
    /// `Confirmed`. A no-op for non-`Placement` milestones.
    pub(crate) fn record_placement_fill(env: &Env, engagement: &Engagement, milestone_index: u32) {
        if engagement.milestones.get(milestone_index).unwrap().kind != MilestoneKind::Placement {
            return;
        }
        let storage = env.storage().persistent();
        let now = env.ledger().sequence();
        let started_at: u32 = storage
            .get(&DataKey4::PlacementClock(engagement.id.clone(), milestone_index))
            .unwrap_or(engagement.created_at_ledger);
        let elapsed = now.saturating_sub(started_at) as u64;

        let placed_key = DataKey4::PlacedAt(engagement.id.clone(), milestone_index);
        storage.set(&placed_key, &now);
        storage.extend_ttl(&placed_key, 100_000, 6_300_000);
        for key in [
            DataKey4::CompanyTimeToFill(engagement.company.clone()),
            DataKey4::RecruiterTimeToFill(engagement.recruiter.clone()),
        ] {
            let (count, total): (u32, u64) = storage.get(&key).unwrap_or((0, 0));
            storage.set(&key, &(count + 1, total.saturating_add(elapsed)));
            storage.extend_ttl(&key, 100_000, 6_300_000);
        }

        env.events().publish(
            (Symbol::new(env, "placement_filled"), engagement.id.clone()),
            (milestone_index, elapsed),
        );
    }

    /// A replacement reopened this placement: its next time-to-fill runs from
    /// now. Other placements keep their clocks.
    pub(crate) fn restart_placement_clock(env: &Env, engagement_id: &String, milestone_index: u32) {
        let key = DataKey4::PlacementClock(engagement_id.clone(), milestone_index);
        env.storage().persistent().set(&key, &env.ledger().sequence());
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
    }
}
