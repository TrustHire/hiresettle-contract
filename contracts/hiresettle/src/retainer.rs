//! Retained-search retainer milestones (issue #674).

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

        let gross = Self::milestone_gross_amount(&env, &engagement, milestone_index);
        let fee_bps = Self::payout_fee_bps(&env, &engagement_id, &engagement);
        let fee = Self::platform_fee_amount(&env, &engagement_id, gross, fee_bps);
        let net = gross - fee;
        engagement.released_amount += gross;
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
        let mut engagement = Self::get_engagement_internal(&env, &engagement_id);
        if engagement.company != company {
            panic!("unauthorized");
        }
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
            (Symbol::new(&env, "retainer_cancelled"), engagement_id),
            (milestone_index, cancel_at),
        );
    }

    // ----------------------------------------------------------
    // ISSUE #800 — CHANGE RETAINER PRICE BY MUTUAL CONSENT
    // ----------------------------------------------------------

    /// Company proposes a new instalment amount for a retainer milestone; the
    /// recruiter must accept it before the amendment TTL elapses.
    //
    // A new proposal replaces a pending one.
    //
    // For an increase, the proposal also approves the contract to draw the
    // difference (`new_amount - current amount`) from `company` in the
    // engagement token until the proposal expires; acceptance draws it.
    //
    // # Panics
    // - `"ContractPaused"` / `"EngagementPaused"` / `"MilestoneOnHold"`
    // - `"engagement is not active"` / `"unauthorized"` (only the engagement's
    //   company itself, since an increase is drawn from its balance)
    // - `"invalid milestone index"` / `"not a retainer milestone"` /
    //   `"RetainerCancelled"` / `"RetainerAlreadyClaimed"` (not `Pending`)
    // - `"InvalidRetainerAmount"` — `new_amount` is not positive or equals
    //   the current amount.
    //
    // # Events
    // `("retainer_change_proposed", engagement_id)` with
    // `(milestone_index, current_amount, new_amount, expires_at_ledger)`.
    pub fn propose_retainer_change(
        env: Env,
        company: Address,
        engagement_id: String,
        milestone_index: u32,
        new_amount: i128,
    ) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        Self::assert_milestone_not_on_hold(&env, &engagement_id, milestone_index);
        company.require_auth();

        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        if engagement.company != company {
            panic!("{}", ERR_UNAUTHORIZED);
        }
        let current_amount =
            Self::retainer_change_amount(&env, &engagement, &engagement_id, milestone_index);
        if new_amount <= 0 || new_amount == current_amount {
            panic!("InvalidRetainerAmount");
        }

        let expires_at_ledger = env
            .ledger()
            .sequence()
            .saturating_add(Self::get_amendment_ttl(env.clone()));
        if new_amount > current_amount {
            token::Client::new(&env, &engagement.token).approve(
                &company,
                &env.current_contract_address(),
                &(new_amount - current_amount),
                &expires_at_ledger,
            );
        }

        let key = DataKey4::RetainerChange(engagement_id.clone(), milestone_index);
        env.storage().persistent().set(
            &key,
            &RetainerChangeProposal {
                proposer: company,
                current_amount,
                new_amount,
                expires_at_ledger,
            },
        );
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
        env.events().publish(
            (Symbol::new(&env, "retainer_change_proposed"), engagement_id),
            (milestone_index, current_amount, new_amount, expires_at_ledger),
        );
    }

    /// Recruiter accepts a pending retainer change. It applies from the next
    /// instalment; instalments already claimed are untouched.
    //
    // The escrow moves by the difference: an increase is drawn from the
    // company under the allowance granted at proposal; a decrease is refunded
    // to the company out of the retainer's own unreleased escrow, never out of
    // escrow still owed to other unpaid milestones (so nothing is refunded
    // once the funded instalment has been claimed). Every other milestone's
    // gross amount is fixed at its current value, so the change in
    // `total_amount` does not shift their shares.
    //
    // # Panics
    // - `"ContractPaused"` / `"EngagementPaused"` / `"MilestoneOnHold"`
    // - `"engagement is not active"` / `"unauthorized"`
    // - `"NoRetainerChange"` — nothing pending for this milestone.
    // - `"RetainerChangeExpired"` — the amendment TTL has elapsed.
    // - `"RetainerChangeStale"` — the instalment amount changed since the
    //   proposal (e.g. an escrow top-up).
    // - The retainer checks of `propose_retainer_change`.
    //
    // # Events
    // `("retainer_change_accepted", engagement_id)` with
    // `(milestone_index, old_amount, new_amount)`.
    pub fn accept_retainer_change(
        env: Env,
        recruiter: Address,
        engagement_id: String,
        milestone_index: u32,
    ) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        Self::assert_milestone_not_on_hold(&env, &engagement_id, milestone_index);
        recruiter.require_auth();

        let mut engagement = Self::get_engagement_internal(&env, &engagement_id);
        if !Self::is_authorized_recruiter(&env, &recruiter, &engagement.recruiter) {
            panic!("{}", ERR_UNAUTHORIZED);
        }
        let key = DataKey4::RetainerChange(engagement_id.clone(), milestone_index);
        let proposal: RetainerChangeProposal = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| panic!("NoRetainerChange"));
        if env.ledger().sequence() > proposal.expires_at_ledger {
            panic!("RetainerChangeExpired");
        }
        let old_amount =
            Self::retainer_change_amount(&env, &engagement, &engagement_id, milestone_index);
        if old_amount != proposal.current_amount {
            panic!("RetainerChangeStale");
        }
        env.storage().persistent().remove(&key);

        // Freeze every milestone's gross amount, then set the new instalment.
        let amounts_key = DataKey3::AbsoluteMilestoneAmounts(engagement_id.clone());
        let mut amounts: Vec<i128> = match env.storage().persistent().get(&amounts_key) {
            Some(amounts) => amounts,
            None => {
                let mut amounts = Vec::new(&env);
                for i in 0..engagement.milestones.len() {
                    amounts.push_back(Self::milestone_gross_amount(&env, &engagement, i));
                }
                amounts
            }
        };
        amounts.set(milestone_index, proposal.new_amount);
        env.storage().persistent().set(&amounts_key, &amounts);
        env.storage()
            .persistent()
            .extend_ttl(&amounts_key, 100_000, 6_300_000);

        // Escrow still owed to the other unpaid milestones is not refundable.
        let mut owed_to_others: i128 = 0;
        for i in 0..engagement.milestones.len() {
            let m = engagement.milestones.get(i).unwrap();
            if i != milestone_index
                && m.status != MilestoneStatus::Confirmed
                && m.status != MilestoneStatus::Resolved
            {
                owed_to_others += amounts.get(i).unwrap() - m.replacement_paid_out;
            }
        }

        let delta = if proposal.new_amount > old_amount {
            let top_up = proposal.new_amount - old_amount;
            let contract = env.current_contract_address();
            token::Client::new(&env, &engagement.token).transfer_from(
                &contract,
                &engagement.company,
                &contract,
                &top_up,
            );
            top_up
        } else {
            let refund = (old_amount - proposal.new_amount)
                .min(engagement.total_amount - engagement.released_amount - owed_to_others)
                .max(0);
            if refund > 0 {
                Self::return_escrow_to_company(&env, &engagement, &engagement_id, refund);
            }
            -refund
        };
        if delta != 0 {
            // `total_amount - released_amount` stays the escrow balance.
            engagement.total_amount += delta;
            Self::adjust_escrow(&env, &engagement_id, &engagement.token, delta);
        }
        engagement.last_activity_ledger = env.ledger().sequence();
        env.storage()
            .persistent()
            .set(&DataKey::Engagement(engagement_id.clone()), &engagement);
        Self::bump_engagement_ttl(&env, &engagement_id);

        env.events().publish(
            (Symbol::new(&env, "retainer_change_accepted"), engagement_id),
            (milestone_index, old_amount, proposal.new_amount),
        );
    }

    /// The pending retainer change for a milestone, if any (including one
    /// that has expired but not been replaced).
    pub fn get_retainer_change(
        env: Env,
        engagement_id: String,
        milestone_index: u32,
    ) -> Option<RetainerChangeProposal> {
        env.storage()
            .persistent()
            .get(&DataKey4::RetainerChange(engagement_id, milestone_index))
    }

    /// Validate a retainer change target — an `Active` engagement's
    /// `Pending`, uncancelled retainer milestone — and return its current
    /// instalment amount.
    fn retainer_change_amount(
        env: &Env,
        engagement: &Engagement,
        engagement_id: &String,
        milestone_index: u32,
    ) -> i128 {
        if engagement.status != EngagementStatus::Active {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }
        let milestone = Self::get_milestone_or_panic(engagement, milestone_index);
        if !matches!(&milestone.kind, MilestoneKind::Retainer(_)) {
            panic!("not a retainer milestone");
        }
        if milestone.status != MilestoneStatus::Pending {
            panic!("RetainerAlreadyClaimed");
        }
        if env.storage().persistent().has(&DataKey4::RetainerCancelled(
            engagement_id.clone(),
            milestone_index,
        )) {
            panic!("RetainerCancelled");
        }
        Self::milestone_gross_amount(env, engagement, milestone_index)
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
