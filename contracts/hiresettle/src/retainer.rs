//! Retained-search retainer milestones (issue #674), and auto-funded
//! retainers (issue #801).
//!
//! # Auto-funded retainers (issue #801)
//!
//! With `EngagementConfig::retainer_auto_fund`, the share of every
//! `Retainer` milestone is carved out at creation: only
//! `total_amount - carve_out` is escrowed, and the carve-out is recorded in
//! `released_amount` so every refund path (cancel, expire, withdraw,
//! emergency exit) returns exactly what was escrowed. The carve-out is
//! re-computed when a counter-offer is accepted.
//!
//! `claim_retainer_instalment` then debits each instalment from the
//! company's pooled balance, moves it into the engagement's escrow (so the
//! token TVL cap applies) and pays it out (so the outflow circuit breaker
//! applies). The escrow balance is unchanged by the round trip and
//! `released_amount` is not increased again. Extra panics on that path:
//! `InsufficientCompanyBalance` when the pool is short,
//! `TokenTvlCapExceeded` and `CircuitBreaker`. Each auto-funded claim emits
//! `("retainer_auto_funded", engagement_id)` with
//! `(company, milestone_index, gross)` before the usual
//! `retainer_instalment_claimed`.
//!
//! When the pool keeps coming up short, the recruiter (or its co-signer)
//! may stop the retainer with `recruiter_cancel_retainer`, which has the
//! same notice semantics as the company's `cancel_retainer_future` and
//! emits the same `retainer_cancelled` event. It panics with
//! `RetainerNotAutoFunded` on an engagement that is not auto-funded.

use soroban_sdk::{contractimpl, token, Address, Env, String, Symbol, Vec};
use crate::*;

#[contractimpl]
impl HireSettleContract {
    /// Claim one unlocked retainer instalment. Anyone may call on behalf of the
    /// engagement's recruiter; the funds always go to the recruiter side.
    ///
    /// # Panics
    /// - `"RetainerNotUnlocked"` before the next interval elapses.
    /// - `"RetainerCancelled"` once the company has cancelled future instalments.
    /// - `"RetainerAlreadyClaimed"` when the current instalment is still pending
    ///   proof-of-claim (the milestone stays `Pending` until the next interval).
    pub fn claim_retainer_instalment(
        env: Env,
        engagement_id: String,
        milestone_index: u32,
    ) -> i128 {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        Self::assert_milestone_not_on_hold(&env, &engagement_id, milestone_index);
        let mut engagement = Self::get_engagement_internal(&env, &engagement_id);
        if engagement.status != EngagementStatus::Active {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }
        let mut milestone = Self::get_milestone_or_panic(&engagement, milestone_index);
        let interval = match &milestone.kind {
            MilestoneKind::Retainer(interval_ledgers) => *interval_ledgers,
            _ => panic!("not a retainer milestone"),
        };
        if milestone.status != MilestoneStatus::Pending {
            panic!("RetainerAlreadyClaimed");
        }
        if env.storage().persistent().has(&DataKey4::RetainerCancelled(
            engagement_id.clone(),
            milestone_index,
        )) {
            panic!("RetainerCancelled");
        }
        // A paused engagement does not accrue unlocks: the clock restarts from
        // the unpause ledger, so no instalment unlocks while paused.
        let unlock_at = if let Some(paused_at) = env
            .storage()
            .persistent()
            .get::<_, u32>(&DataKey4::RetainerPausedAt(engagement_id.clone(), milestone_index))
        {
            paused_at.saturating_add(interval)
        } else {
            milestone.valid_after_ledger
        };
        let now = env.ledger().sequence();
        if now < unlock_at {
            panic!("RetainerNotUnlocked");
        }

        let gross = (engagement.total_amount * milestone.payment_percent as i128) / 100;
        let fee_bps = Self::payout_fee_bps(&env, &engagement_id, &engagement);
        let fee = Self::platform_fee_amount(&env, &engagement_id, gross, fee_bps);
        let net = gross - fee;
        // Issue #801: an auto-funded instalment is pulled from the company
        // pool now, through escrow, so the TVL cap and the outflow circuit
        // breaker apply to it as to any escrowed payout. It was carved out of
        // `released_amount` at creation, so it is not added again.
        let auto_funded = Self::is_retainer_auto_funded_internal(&env, &engagement_id);
        if auto_funded {
            Self::debit_company_pool(&env, &engagement.company, &engagement.token, gross);
            Self::adjust_escrow(&env, &engagement_id, &engagement.token, gross);
            let key = DataKey4::RetainerAutoFunded(engagement_id.clone());
            let pulled: i128 = env.storage().persistent().get(&key).unwrap_or(0);
            env.storage().persistent().set(&key, &(pulled + gross));
            env.storage()
                .persistent()
                .extend_ttl(&key, 100_000, 6_300_000);
        } else {
            engagement.released_amount += gross;
        }
        Self::adjust_escrow(&env, &engagement_id, &engagement.token, -gross);
        let token_client = token::Client::new(&env, &engagement.token);
        if fee > 0 {
            Self::collect_platform_fee(
                &env,
                &engagement,
                &engagement_id,
                milestone_index,
                fee,
            );
        }
        Self::distribute_recruiter_payout(&env, &engagement, net, &token_client, true);

        // Schedule the next instalment. The milestone never reaches a terminal
        // status on its own; the company may cancel future instalments.
        milestone.valid_after_ledger = now.saturating_add(interval);
        engagement
            .milestones
            .set(milestone_index, milestone.clone());
        env.storage()
            .persistent()
            .set(&DataKey::Engagement(engagement_id.clone()), &engagement);
        Self::bump_engagement_ttl(&env, &engagement_id);
        if auto_funded {
            env.events().publish(
                (
                    Symbol::new(&env, "retainer_auto_funded"),
                    engagement_id.clone(),
                ),
                (engagement.company.clone(), milestone_index, gross),
            );
        }
        env.events().publish(
            (
                Symbol::new(&env, "retainer_instalment_claimed"),
                engagement_id,
            ),
            (milestone_index, gross, net),
        );
        net
    }

    /// Company cancels all future instalments of a retainer milestone. With
    /// `notice_ledgers > 0` the milestone only becomes terminal after the notice
    /// period; with `0` it is terminal immediately.
    pub fn cancel_retainer_future(
        env: Env,
        company: Address,
        engagement_id: String,
        milestone_index: u32,
        notice_ledgers: u32,
    ) {
        company.require_auth();
        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        if engagement.company != company {
            panic!("unauthorized");
        }
        Self::cancel_retainer_internal(
            &env,
            engagement,
            engagement_id,
            milestone_index,
            notice_ledgers,
        );
    }

    /// Recruiter cancels an auto-funded retainer (issue #801).
    pub fn recruiter_cancel_retainer(
        env: Env,
        recruiter: Address,
        engagement_id: String,
        milestone_index: u32,
        notice_ledgers: u32,
    ) {
        recruiter.require_auth();
        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        if !Self::is_authorized_recruiter(&env, &recruiter, &engagement.recruiter) {
            panic!("{}", ERR_UNAUTHORIZED);
        }
        if !Self::is_retainer_auto_funded_internal(&env, &engagement_id) {
            panic!("RetainerNotAutoFunded");
        }
        Self::cancel_retainer_internal(
            &env,
            engagement,
            engagement_id,
            milestone_index,
            notice_ledgers,
        );
    }

    /// Pool total pulled by retainer claims; `None` if not auto-funded.
    pub fn get_retainer_auto_funded(env: Env, engagement_id: String) -> Option<i128> {
        if !Self::is_retainer_auto_funded_internal(&env, &engagement_id) {
            return None;
        }
        Some(
            env.storage()
                .persistent()
                .get(&DataKey4::RetainerAutoFunded(engagement_id))
                .unwrap_or(0),
        )
    }

    pub(crate) fn is_retainer_auto_funded_internal(env: &Env, engagement_id: &String) -> bool {
        env.storage()
            .persistent()
            .has(&DataKey4::RetainerAutoFund(engagement_id.clone()))
    }

    /// Retainer share carved out of an auto-funded engagement's escrow
    /// (issue #801); `0` for any other engagement.
    pub(crate) fn retainer_carve_out_internal(env: &Env, engagement_id: &String) -> i128 {
        env.storage()
            .persistent()
            .get(&DataKey4::RetainerAutoFund(engagement_id.clone()))
            .unwrap_or(0)
    }

    /// Retainer share to carve out of a new auto-funded engagement's escrow.
    ///
    /// # Panics
    /// - `"RetainerAutoFundWithoutRetainer"` — no `Retainer` milestone.
    pub(crate) fn auto_fund_carve_out(total_amount: i128, milestones: &Vec<Milestone>) -> i128 {
        if !milestones
            .iter()
            .any(|m| matches!(m.kind, MilestoneKind::Retainer(_)))
        {
            panic!("RetainerAutoFundWithoutRetainer");
        }
        Self::retainer_share(total_amount, milestones)
    }

    /// Sum of one instalment of every `Retainer` milestone at `total_amount`,
    /// rounded per milestone exactly as `claim_retainer_instalment` does.
    pub(crate) fn retainer_share(total_amount: i128, milestones: &Vec<Milestone>) -> i128 {
        let mut share: i128 = 0;
        for m in milestones.iter() {
            if matches!(m.kind, MilestoneKind::Retainer(_)) {
                share += (total_amount * m.payment_percent as i128) / 100;
            }
        }
        share
    }

    /// Shared body of `cancel_retainer_future` and `recruiter_cancel_retainer`.
    fn cancel_retainer_internal(
        env: &Env,
        mut engagement: Engagement,
        engagement_id: String,
        milestone_index: u32,
        notice_ledgers: u32,
    ) {
        let mut milestone = Self::get_milestone_or_panic(&engagement, milestone_index);
        if !matches!(&milestone.kind, MilestoneKind::Retainer(_)) {
            panic!("not a retainer milestone");
        }
        let cancel_at = env.ledger().sequence().saturating_add(notice_ledgers);
        milestone.valid_after_ledger = cancel_at;
        if notice_ledgers == 0 {
            milestone.status = MilestoneStatus::Confirmed;
        }
        engagement.milestones.set(milestone_index, milestone);
        env.storage()
            .persistent()
            .set(&DataKey4::RetainerCancelled(engagement_id.clone(), milestone_index), &cancel_at);
        env.storage()
            .persistent()
            .set(&DataKey::Engagement(engagement_id.clone()), &engagement);
        env.events().publish(
            (Symbol::new(env, "retainer_cancelled"), engagement_id),
            (milestone_index, cancel_at),
        );
    }

    /// Mark retainer clocks as paused so no instalment unlocks during a pause.
    pub(crate) fn pause_retainer_clocks(env: &Env, engagement: &Engagement) {
        let now = env.ledger().sequence();
        for i in 0..engagement.milestones.len() {
            let m = engagement.milestones.get(i).unwrap();
            if matches!(&m.kind, MilestoneKind::Retainer(_))
                && m.status == MilestoneStatus::Pending
            {
                env.storage().persistent().set(
                    &DataKey4::RetainerPausedAt(engagement.id.clone(), i),
                    &now,
                );
            }
        }
    }

    /// Unpausing shifts each pending instalment's unlock ledger forward by the
    /// length of the pause.
    pub(crate) fn unpause_retainer_clocks(env: &Env, mut engagement: Engagement) {
        let now = env.ledger().sequence();
        for i in 0..engagement.milestones.len() {
            let mut m = engagement.milestones.get(i).unwrap();
            if let Some(paused_at) = env
                .storage()
                .persistent()
                .get::<_, u32>(&DataKey4::RetainerPausedAt(engagement.id.clone(), i))
            {
                let paused_for = now.saturating_sub(paused_at);
                env.storage()
                    .persistent()
                    .remove(&DataKey4::RetainerPausedAt(engagement.id.clone(), i));
                if matches!(&m.kind, MilestoneKind::Retainer(_))
                    && m.status == MilestoneStatus::Pending
                {
                    m.valid_after_ledger = m.valid_after_ledger.saturating_add(paused_for);
                    engagement.milestones.set(i, m);
                }
            }
        }
        env.storage()
            .persistent()
            .set(&DataKey::Engagement(engagement.id.clone()), &engagement);
    }
}
