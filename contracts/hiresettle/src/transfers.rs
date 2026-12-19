use soroban_sdk::{contractimpl, Address, Env, String, Symbol, Vec};
use crate::*;

#[contractimpl]
impl HireSettleContract {
    // ----------------------------------------------------------
    // ISSUE #43 — COMPANY TRANSFER

    // ----------------------------------------------------------
    // ISSUE #254 — COMPANY MULTI-SIGNER SUPPORT
    // ----------------------------------------------------------

    /// Register a co-signer address that is also authorized to perform
    /// company-gated actions (confirm, dispute, cancel, etc.) on behalf
    /// of this company. Only the company address itself can set the cosigner.
    pub fn set_company_cosigner(env: Env, company: Address, cosigner: Address) {
        company.require_auth();
        env.storage()
            .persistent()
            .set(&DataKey::CompanyCosigner(company.clone()), &cosigner);
        env.events().publish(
            (Symbol::new(&env, "company_cosigner_set"),),
            (company, cosigner),
        );
    }

    /// Return the registered co-signer for a company, or `None` if none set.
    pub fn get_company_cosigner(env: Env, company: Address) -> Option<Address> {
        env.storage()
            .persistent()
            .get(&DataKey::CompanyCosigner(company))
    }

    /// Register a co-signer address that is also authorized to perform
    /// recruiter-gated actions (submit proof, request exit, etc.) on behalf
    /// of this recruiter. Only the recruiter address itself can set the
    /// co-signer.
    pub fn set_recruiter_cosigner(env: Env, recruiter: Address, cosigner: Address) {
        recruiter.require_auth();
        env.storage()
            .persistent()
            .set(&DataKey::RecruiterCosigner(recruiter.clone()), &cosigner);
        env.events().publish(
            (Symbol::new(&env, "recruiter_cosigner_set"),),
            (recruiter, cosigner),
        );
    }

    /// Return the registered co-signer for a recruiter, or `None` if none set.
    pub fn get_recruiter_cosigner(env: Env, recruiter: Address) -> Option<Address> {
        env.storage()
            .persistent()
            .get(&DataKey::RecruiterCosigner(recruiter))
    }

    /// Internal helper: check if `caller` is either the engagement's company
    /// or the company's registered co-signer.
    pub(crate) fn is_authorized_company(env: &Env, caller: &Address, engagement_company: &Address) -> bool {
        if caller == engagement_company {
            return true;
        }
        let cosigner: Option<Address> = env
            .storage()
            .persistent()
            .get(&DataKey::CompanyCosigner(engagement_company.clone()));
        match cosigner {
            Some(c) => caller == &c,
            None => false,
        }
    }

    // ----------------------------------------------------------
    // ISSUE #575 — COMPANY TEAM MEMBERS
    // ----------------------------------------------------------

    /// Register a team member scoped to `company` with a role that grants a
    /// subset of company-gated actions on every engagement of that company:
    /// `Confirmer` may confirm milestones, `Disputer` may raise disputes.
    /// Cancellation, top-ups, transfers and amendments stay company-only.
    /// Only the company address itself may manage its members.
    ///
    /// `expires_at_ledger` is the first ledger at which the membership no
    /// longer applies (issue #781); `0` means no expiry. Re-adding a member
    /// overwrites the role, the expiry and the scope.
    ///
    /// `engagement_ids` restricts the member to the listed engagements
    /// (issue #779). `None` keeps company-wide access; `Some` must hold
    /// between 1 and `MAX_COMPANY_MEMBER_SCOPE` IDs.
    ///
    /// # Events
    /// `("company_member_added", company)` with `(member, role)`.
    pub fn add_company_member(
        env: Env,
        company: Address,
        member: Address,
        role: CompanyMemberRole,
        expires_at_ledger: u32,
        engagement_ids: Option<Vec<String>>,
    ) {
        company.require_auth();
        let key = DataKey::Config(ConfigKey::CompanyMember(company.clone(), member.clone()));
        let scope_key = DataKey::Config(ConfigKey::CompanyMemberScope(
            company.clone(),
            member.clone(),
        ));
        env.storage()
            .persistent()
            .set(&key, &(role.clone(), expires_at_ledger));
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
        match engagement_ids {
            Some(ids) => {
                if ids.is_empty() {
                    panic!("EmptyMemberScope");
                }
                if ids.len() > MAX_COMPANY_MEMBER_SCOPE {
                    panic!("MemberScopeTooLarge");
                }
                env.storage().persistent().set(&scope_key, &ids);
                env.storage()
                    .persistent()
                    .extend_ttl(&scope_key, 100_000, 6_300_000);
            }
            None => env.storage().persistent().remove(&scope_key),
        }
        env.events().publish(
            (Symbol::new(&env, "company_member_added"), company),
            (member, role),
        );
    }

    /// Remove a team member effective immediately: the address loses its
    /// delegated rights on every engagement of the company at once. Removing
    /// an address that is not a member is a no-op that still emits the event.
    ///
    /// # Events
    /// `("company_member_removed", company)` with `member`.
    pub fn remove_company_member(env: Env, company: Address, member: Address) {
        company.require_auth();
        env.storage().persistent().remove(&DataKey::Config(
            ConfigKey::CompanyMember(company.clone(), member.clone()),
        ));
        env.storage().persistent().remove(&DataKey::Config(
            ConfigKey::CompanyMemberScope(company.clone(), member.clone()),
        ));
        env.events().publish(
            (Symbol::new(&env, "company_member_removed"), company),
            member,
        );
    }

    /// Cap the gross a team member may confirm in a single milestone (issue
    /// #780). `Some(cap)` sets the cap; `None` removes it. The company and its
    /// co-signer are never capped.
    ///
    /// # Panics
    /// - `"amount must not be negative"` — `max_confirm_amount` is negative.
    ///
    /// # Events
    /// `("member_confirm_cap_set", company)` with `(member, max_confirm_amount)`.
    pub fn set_member_confirm_cap(
        env: Env,
        company: Address,
        member: Address,
        max_confirm_amount: Option<i128>,
    ) {
        company.require_auth();
        let key = DataKey4::MemberConfirmCap(company.clone(), member.clone());
        match max_confirm_amount {
            Some(cap) => {
                if cap < 0 {
                    panic!("amount must not be negative");
                }
                env.storage().persistent().set(&key, &cap);
                env.storage()
                    .persistent()
                    .extend_ttl(&key, 100_000, 6_300_000);
            }
            None => env.storage().persistent().remove(&key),
        }
        env.events().publish(
            (Symbol::new(&env, "member_confirm_cap_set"), company),
            (member, max_confirm_amount),
        );
    }

    /// Internal helper: reject a confirmation by a non-company caller whose
    /// milestone gross exceeds their `max_confirm_amount` cap (issue #780).
    /// The company and its co-signer bypass the cap.
    pub(crate) fn assert_member_confirm_cap(
        env: &Env,
        caller: &Address,
        engagement: &Engagement,
        milestone_index: u32,
    ) {
        if Self::is_authorized_company(env, caller, &engagement.company) {
            return;
        }
        let cap: Option<i128> = env.storage().persistent().get(&DataKey4::MemberConfirmCap(
            engagement.company.clone(),
            caller.clone(),
        ));
        if let Some(cap) = cap {
            if Self::milestone_gross_amount(env, engagement, milestone_index) > cap {
                panic!("{}", ERR_MEMBER_CONFIRM_CAP_EXCEEDED);
            }
        }
    }

    /// Return the team role of `member` under `company`, or `None` if the
    /// address is not a member or its membership has expired.
    pub fn get_company_member_role(
        env: Env,
        company: Address,
        member: Address,
    ) -> Option<CompanyMemberRole> {
        Self::company_member_role(&env, &company, &member)
    }

    /// Return the engagement IDs a team member is limited to (issue #779), or
    /// `None` if the member has company-wide access or is not a member.
    pub fn get_company_member_scope(
        env: Env,
        company: Address,
        member: Address,
    ) -> Option<Vec<String>> {
        env.storage().persistent().get(&DataKey::Config(
            ConfigKey::CompanyMemberScope(company, member),
        ))
    }

    /// Internal helper: whether `member` may act on `engagement_id` under
    /// `company`. Unscoped members pass for every engagement.
    pub(crate) fn company_member_in_scope(
        env: &Env,
        company: &Address,
        member: &Address,
        engagement_id: &String,
    ) -> bool {
        let scope: Option<Vec<String>> = env.storage().persistent().get(&DataKey::Config(
            ConfigKey::CompanyMemberScope(company.clone(), member.clone()),
        ));
        match scope {
            Some(ids) => ids.contains(engagement_id),
            None => true,
        }
    }

    /// Internal helper: the active team role of `member` under `company`.
    /// An expired membership (`env.ledger().sequence() >= expires_at_ledger`,
    /// with `0` meaning no expiry) is treated as absent.
    pub(crate) fn company_member_role(
        env: &Env,
        company: &Address,
        member: &Address,
    ) -> Option<CompanyMemberRole> {
        let (role, expires_at_ledger): (CompanyMemberRole, u32) =
            env.storage().persistent().get(&DataKey::Config(
                ConfigKey::CompanyMember(company.clone(), member.clone()),
            ))?;
        if expires_at_ledger == 0 || env.ledger().sequence() < expires_at_ledger {
            Some(role)
        } else {
            None
        }
    }

    /// Whether `caller` may confirm milestones: the company itself, its
    /// co-signer (full rights), or a team member with the `Confirmer` role.
    pub(crate) fn is_company_confirmer(
        env: &Env,
        caller: &Address,
        engagement_company: &Address,
        engagement_id: &String,
    ) -> bool {
        if Self::is_authorized_company(env, caller, engagement_company) {
            return true;
        }
        matches!(
            Self::company_member_role(env, engagement_company, caller),
            Some(CompanyMemberRole::Confirmer)
        ) && Self::company_member_in_scope(env, engagement_company, caller, engagement_id)
    }

    /// Whether `caller` may dispute milestones: the company itself, its
    /// co-signer (full rights), or a team member with the `Disputer` role
    /// whose scope (if any) includes `engagement_id`.
    pub(crate) fn is_company_disputer(
        env: &Env,
        caller: &Address,
        engagement_company: &Address,
        engagement_id: &String,
    ) -> bool {
        if Self::is_authorized_company(env, caller, engagement_company) {
            return true;
        }
        matches!(
            Self::company_member_role(env, engagement_company, caller),
            Some(CompanyMemberRole::Disputer)
        ) && Self::company_member_in_scope(env, engagement_company, caller, engagement_id)
    }

    // ----------------------------------------------------------
    // ISSUE #785 — TEMPORARY RECRUITER DELEGATE
    // ----------------------------------------------------------

    /// Let `delegate` submit and withdraw proofs on every engagement of
    /// `recruiter` until `until_ledger` (inclusive), e.g. while the recruiter
    /// is on leave. Replaces any previous delegate.
    ///
    /// The delegate cannot accept transfers, change payout settings or take
    /// any other recruiter action. Payouts still go to `recruiter`. The
    /// delegation lapses automatically once the ledger passes `until_ledger`,
    /// and [`Self::revoke_recruiter_delegate`] ends it earlier.
    ///
    /// # Caller
    /// `recruiter` — must sign the transaction.
    ///
    /// # Events
    /// `("recruiter_delegate_set",)` with `(recruiter, delegate, until_ledger)`.
    pub fn set_recruiter_delegate(
        env: Env,
        recruiter: Address,
        delegate: Address,
        until_ledger: u32,
    ) {
        recruiter.require_auth();
        let key = DataKey::Ext(ExtKey::RecruiterDelegate(recruiter.clone()));
        env.storage()
            .persistent()
            .set(&key, &(delegate.clone(), until_ledger));
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
        env.events().publish(
            (Symbol::new(&env, "recruiter_delegate_set"),),
            (recruiter, delegate, until_ledger),
        );
    }

    /// End the recruiter's delegation immediately. Revoking when no delegate
    /// is set is a no-op that still emits the event.
    ///
    /// # Caller
    /// `recruiter` — must sign the transaction.
    ///
    /// # Events
    /// `("recruiter_delegate_revoked",)` with `recruiter`.
    pub fn revoke_recruiter_delegate(env: Env, recruiter: Address) {
        recruiter.require_auth();
        env.storage()
            .persistent()
            .remove(&DataKey::Ext(ExtKey::RecruiterDelegate(recruiter.clone())));
        env.events().publish(
            (Symbol::new(&env, "recruiter_delegate_revoked"),),
            recruiter,
        );
    }

    /// The stored `(delegate, until_ledger)` for `recruiter`, or `None` if no
    /// delegation was ever set or it was revoked. An entry whose
    /// `until_ledger` is already past is returned as stored; it has no effect.
    pub fn get_recruiter_delegate(env: Env, recruiter: Address) -> Option<(Address, u32)> {
        env.storage()
            .persistent()
            .get(&DataKey::Ext(ExtKey::RecruiterDelegate(recruiter)))
    }

    /// Internal helper: the recruiter's delegate, if one is set and has not
    /// expired (the current ledger is at most `until_ledger`).
    pub(crate) fn active_recruiter_delegate(env: &Env, recruiter: &Address) -> Option<Address> {
        let (delegate, until_ledger) = env
            .storage()
            .persistent()
            .get::<DataKey, (Address, u32)>(&DataKey::Ext(ExtKey::RecruiterDelegate(
                recruiter.clone(),
            )))?;
        if env.ledger().sequence() <= until_ledger {
            Some(delegate)
        } else {
            None
        }
    }

    /// Internal helper: whether `caller` may submit or withdraw proofs for an
    /// engagement of `engagement_recruiter`. Accepts the recruiter, its
    /// co-signer, or the unexpired recruiter delegate. Deliberately narrower
    /// than [`Self::is_authorized_recruiter`], which also gates transfers and
    /// payout settings.
    pub(crate) fn is_proof_submitter(
        env: &Env,
        caller: &Address,
        engagement_recruiter: &Address,
    ) -> bool {
        if Self::is_authorized_recruiter(env, caller, engagement_recruiter) {
            return true;
        }
        Self::active_recruiter_delegate(env, engagement_recruiter).as_ref() == Some(caller)
    }

    /// Internal helper: check if `caller` is either the engagement's recruiter
    /// or the recruiter's registered co-signer.
    pub(crate) fn is_authorized_recruiter(
        env: &Env,
        caller: &Address,
        engagement_recruiter: &Address,
    ) -> bool {
        if caller == engagement_recruiter {
            return true;
        }
        let cosigner: Option<Address> = env
            .storage()
            .persistent()
            .get(&DataKey::RecruiterCosigner(engagement_recruiter.clone()));
        match cosigner {
            Some(c) => caller == &c,
            None => false,
        }
    }

    // ----------------------------------------------------------
    // ISSUE #43 — COMPANY TRANSFER
    // ----------------------------------------------------------

    /// Transfer the company role on an engagement to a new address, effective
    /// immediately (e.g. the company was acquired or restructured).
    ///
    /// # Caller
    /// `current_company` — must match `engagement.company` and sign the transaction.
    ///
    /// # Panics
    /// - `"unauthorized"` — caller is not the engagement's current company.
    /// - `"engagement is not active"` — engagement status is not `Active` or
    ///   `ReplacementRequested`.
    /// - `"DuplicateExternalRef"` — the engagement has an external reference
    ///   that `new_company` already uses (issue #572).
    /// - `"DuplicateInvoiceRef"` — likewise for an invoice reference (issue #790).
    ///
    /// The engagement's external reference, if any, is re-indexed under
    /// `new_company` (issue #572).
    ///
    /// # Events
    /// - `("company_transferred", engagement_id)` with `(old_company, new_company)`.
    pub fn transfer_company(
        env: Env,
        current_company: Address,
        engagement_id: String,
        new_company: Address,
    ) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        current_company.require_auth();

        let mut engagement = Self::get_engagement_internal(&env, &engagement_id);

        if current_company != engagement.company {
            panic!("{}", ERR_UNAUTHORIZED);
        }

        if engagement.status != EngagementStatus::Active
            && engagement.status != EngagementStatus::ReplacementRequested
        {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }

        let old_company = engagement.company.clone();
        // Issue #572: move the external reference to the new company's index.
        Self::reindex_external_ref(&env, &engagement_id, &old_company, &new_company);
        // Issue #790: same for milestone invoice references.
        Self::reindex_invoice_refs(&env, &engagement, &engagement_id, &old_company, &new_company);
        // Issue #791: the new company never agreed to a pending ref change.
        env.storage()
            .persistent()
            .remove(&DataKey4::ExternalRefChange(engagement_id.clone()));
        engagement.company = new_company.clone();
        engagement.last_activity_ledger = env.ledger().sequence();

        env.storage()
            .persistent()
            .set(&DataKey::Engagement(engagement_id.clone()), &engagement);
        Self::bump_engagement_ttl(&env, &engagement_id);

        env.events().publish(
            (
                Symbol::new(&env, "company_transferred"),
                engagement_id.clone(),
            ),
            (old_company, new_company),
        );
    }

    // ----------------------------------------------------------
    // ISSUE #44 — RECRUITER TRANSFER
    // ----------------------------------------------------------

    /// Propose a transfer of the recruiter role to a new address.
    ///
    /// The current recruiter initiates the transfer by specifying the
    /// `new_recruiter` address. The company must then call
    /// [`Self::accept_recruiter_transfer`] for the change to take effect.
    /// Until accepted, all payouts continue to go to the original recruiter.
    ///
    /// # Caller
    /// `recruiter` — must match `engagement.recruiter` and sign the transaction.
    ///
    /// # Panics
    /// - `"unauthorized"` — caller is not the engagement's current recruiter.
    /// - `"engagement is not active"` — engagement status is not `Active` or
    ///   `ReplacementRequested`.
    pub fn propose_recruiter_transfer(
        env: Env,
        recruiter: Address,
        engagement_id: String,
        new_recruiter: Address,
    ) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        recruiter.require_auth();

        let engagement = Self::get_engagement_internal(&env, &engagement_id);

        if !Self::is_authorized_recruiter(&env, &recruiter, &engagement.recruiter) {
            panic!("{}", ERR_UNAUTHORIZED);
        }

        if engagement.status != EngagementStatus::Active
            && engagement.status != EngagementStatus::ReplacementRequested
        {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }

        env.storage().persistent().set(
            &DataKey::ProposedRecruiterTransfer(engagement_id.clone()),
            &new_recruiter,
        );

        let extend_to = DEFAULT_STORAGE_TTL_EXTEND_TO;
        env.storage().persistent().extend_ttl(
            &DataKey::ProposedRecruiterTransfer(engagement_id),
            100_000,
            extend_to,
        );
    }

    /// Accept a pending recruiter transfer and update the engagement's recruiter.
    ///
    /// The company finalises the transfer that was proposed by the current
    /// recruiter. After this call, all future payouts go to the new recruiter
    /// (or the new recruiter's own payout destination, issue #548 — the old
    /// recruiter's destination is not carried over).
    ///
    /// # Caller
    /// `company` — must match `engagement.company` and sign the transaction.
    ///
    /// # Panics
    /// - `"unauthorized"` — caller is not the engagement's company.
    /// - `"engagement is not active"` — engagement status is not `Active` or
    ///   `ReplacementRequested`.
    /// - `"no pending recruiter transfer"` — there is no active proposal.
    ///
    /// # Events
    /// - `("recruiter_transferred", engagement_id)` with `(old_recruiter, new_recruiter)`.
    pub fn accept_recruiter_transfer(env: Env, company: Address, engagement_id: String) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        company.require_auth();

        let mut engagement = Self::get_engagement_internal(&env, &engagement_id);

        if !Self::is_authorized_company(&env, &company, &engagement.company) {
            panic!("{}", ERR_UNAUTHORIZED);
        }

        if engagement.status != EngagementStatus::Active
            && engagement.status != EngagementStatus::ReplacementRequested
        {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }

        let new_recruiter: Address = env
            .storage()
            .persistent()
            .get(&DataKey::ProposedRecruiterTransfer(engagement_id.clone()))
            .unwrap_or_else(|| panic!("no pending recruiter transfer"));

        let old_recruiter = engagement.recruiter.clone();
        engagement.recruiter = new_recruiter.clone();
        engagement.last_activity_ledger = env.ledger().sequence();

        env.storage()
            .persistent()
            .remove(&DataKey::ProposedRecruiterTransfer(engagement_id.clone()));

        env.storage()
            .persistent()
            .set(&DataKey::Engagement(engagement_id.clone()), &engagement);
        Self::bump_engagement_ttl(&env, &engagement_id);

        env.events().publish(
            (
                Symbol::new(&env, "recruiter_transferred"),
                engagement_id.clone(),
            ),
            (old_recruiter, new_recruiter),
        );
    }

    // ----------------------------------------------------------
    // ARBITER SUCCESSION
    // ----------------------------------------------------------

    /// Current arbiter nominates a successor. The successor must call `claim_arbiter`.
    /// Any arbiter in the engagement's arbiter list may initiate succession for their slot.
    ///
    /// # Panics
    /// - `"engagement is in a terminal state"` — the engagement is `Completed`,
    ///   `Cancelled`, or `Expired`. Arbiter succession has no practical function
    ///   once an engagement can no longer be disputed.
    pub fn nominate_arbiter_successor(
        env: Env,
        arbiter: Address,
        engagement_id: String,
        successor: Address,
    ) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        arbiter.require_auth();

        let engagement = Self::get_engagement_internal(&env, &engagement_id);

        if Self::is_terminal_status(&engagement.status) {
            panic!("engagement is in a terminal state");
        }

        let is_arbiter =
            (0..engagement.arbiters.len()).any(|i| engagement.arbiters.get(i).unwrap() == arbiter);
        if !is_arbiter {
            panic!("{}", ERR_UNAUTHORIZED);
        }

        let nomination = ArbiterNomination {
            current: arbiter.clone(),
            nominee: successor.clone(),
        };

        env.storage()
            .persistent()
            .set(&DataKey::PendingArbiter(engagement_id.clone()), &nomination);

        env.storage().persistent().extend_ttl(
            &DataKey::PendingArbiter(engagement_id.clone()),
            100_000,
            6_300_000,
        );

        env.events().publish(
            (
                Symbol::new(&env, "arbiter_nominated"),
                engagement_id.clone(),
            ),
            successor,
        );
    }

    /// Nominated successor claims the arbiter slot, replacing the nominating arbiter.
    ///
    /// # Panics
    /// - `"engagement is in a terminal state"` — the engagement reached `Completed`,
    ///   `Cancelled`, or `Expired` after the nomination was made; the seat can no
    ///   longer be claimed.
    pub fn claim_arbiter(env: Env, nominee: Address, engagement_id: String) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        nominee.require_auth();

        let nomination: ArbiterNomination = env
            .storage()
            .persistent()
            .get(&DataKey::PendingArbiter(engagement_id.clone()))
            .unwrap_or_else(|| panic!("no pending arbiter nomination"));

        if nominee != nomination.nominee {
            panic!("{}", ERR_UNAUTHORIZED);
        }

        let mut engagement = Self::get_engagement_internal(&env, &engagement_id);

        if Self::is_terminal_status(&engagement.status) {
            panic!("engagement is in a terminal state");
        }

        // Replace the nominating arbiter's slot with the nominee.
        for i in 0..engagement.arbiters.len() {
            if engagement.arbiters.get(i).unwrap() == nomination.current {
                engagement.arbiters.set(i, nominee.clone());
                break;
            }
        }

        // Migrate the seat's vote identity on any dispute currently in progress
        // (issue #178). Without this, the old arbiter's cast vote no longer
        // matches any address in `engagement.arbiters`, but the successor's
        // address also isn't in `voted`, so `cast_arbiter_vote`'s duplicate-vote
        // check would let the successor cast a second vote for the same seat.
        for i in 0..engagement.milestones.len() {
            if engagement.milestones.get(i).unwrap().status == MilestoneStatus::Disputed {
                let vote_key = DataKey::ArbiterVotes(engagement_id.clone(), i);
                if let Some(mut record) = env
                    .storage()
                    .persistent()
                    .get::<DataKey, ArbiterVoteRecord>(&vote_key)
                {
                    for j in 0..record.voted.len() {
                        if record.voted.get(j).unwrap() == nomination.current {
                            record.voted.set(j, nominee.clone());
                        }
                    }
                    // Issue #559: the seat keeps its used vote change too.
                    for j in 0..record.changed.len() {
                        if record.changed.get(j).unwrap() == nomination.current {
                            record.changed.set(j, nominee.clone());
                        }
                    }
                    env.storage().persistent().set(&vote_key, &record);
                }
                // Same seat migration for split votes (issue #462).
                let split_key = DataKey2::ArbiterSplitVotes(engagement_id.clone(), i);
                if let Some(mut record) = env
                    .storage()
                    .persistent()
                    .get::<DataKey2, ArbiterSplitVoteRecord>(&split_key)
                {
                    for j in 0..record.voters.len() {
                        if record.voters.get(j).unwrap() == nomination.current {
                            record.voters.set(j, nominee.clone());
                        }
                    }
                    env.storage().persistent().set(&split_key, &record);
                }
            }
        }

        // Issue #463: delegation belongs to the outgoing arbiter, not the
        // slot, so the new arbiter starts without one. Also drop any other
        // arbiter's delegation to the nominee — as an arbiter now, its votes
        // resolve to its own slot, so that delegation could never be used.
        env.storage()
            .persistent()
            .remove(&DataKey2::ArbiterVoteDelegate(
                engagement_id.clone(),
                nomination.current.clone(),
            ));
        for i in 0..engagement.arbiters.len() {
            let other = engagement.arbiters.get(i).unwrap();
            let key = DataKey2::ArbiterVoteDelegate(engagement_id.clone(), other);
            let delegate: Option<Address> = env.storage().persistent().get(&key);
            if delegate.as_ref() == Some(&nominee) {
                env.storage().persistent().remove(&key);
            }
        }

        env.storage()
            .persistent()
            .set(&DataKey::Engagement(engagement_id.clone()), &engagement);

        env.storage()
            .persistent()
            .remove(&DataKey::PendingArbiter(engagement_id.clone()));

        env.events().publish(
            (Symbol::new(&env, "arbiter_claimed"), engagement_id.clone()),
            nominee,
        );
    }

    // ----------------------------------------------------------
    // ADMIN ARBITER REPLACEMENT (issue #245)
    // ----------------------------------------------------------

    // ----------------------------------------------------------
    // ISSUE #507 — ADMIN ARBITER PANEL RESIZE
    // ----------------------------------------------------------

    /// Admin grows an engagement's arbiter panel by appending `new_arbiter`
    /// as a new slot. Quorum stays as it is unless `new_quorum` is given.
    /// On a weighted panel (issue #460) the new slot has weight 1, and quorum
    /// is measured in weight as usual.
    ///
    /// Allowed while the engagement is quarantined, like other admin panel
    /// repairs, but never while any milestone is `Disputed`, so a panel
    /// cannot change mid-vote.
    ///
    /// # Panics
    /// - `"unauthorized"` / `"NoAdmin"` — caller is not the admin.
    /// - `"engagement not found"` / `"engagement is in a terminal state"`.
    /// - `"PanelChangeDuringDispute"` — a milestone is currently `Disputed`.
    /// - `"DuplicateArbiter"` — `new_arbiter` is already on the panel.
    /// - `"CompanyArbiterCollision"` / `"RecruiterArbiterCollision"` —
    ///   `new_arbiter` is the company or the recruiter.
    /// - `"invalid quorum"` — `new_quorum` is 0 or exceeds the new panel's
    ///   total weight.
    ///
    /// # Events
    /// Emits `("arbiter_added", engagement_id)` with `(new_arbiter, quorum)`.
    pub fn admin_add_arbiter(
        env: Env,
        admin: Address,
        engagement_id: String,
        new_arbiter: Address,
        new_quorum: Option<u32>,
    ) {
        Self::assert_admin(&env, &admin);
        let mut engagement = Self::get_engagement_for_panel_change(&env, &engagement_id);

        if engagement.arbiters.contains(&new_arbiter) {
            panic!("DuplicateArbiter");
        }
        if new_arbiter == engagement.company {
            panic!("CompanyArbiterCollision");
        }
        if new_arbiter == engagement.recruiter {
            panic!("RecruiterArbiterCollision");
        }

        engagement.arbiters.push_back(new_arbiter.clone());
        if let Some(weights) = engagement.arbiter_weights.as_mut() {
            weights.push_back(1);
        }
        if let Some(q) = new_quorum {
            Self::assert_panel_quorum_valid(&engagement, q);
            engagement.quorum = q;
        }

        // As in `claim_arbiter`: a delegation to an address that is now an
        // arbiter could never be used, since its votes resolve to its own slot.
        for i in 0..engagement.arbiters.len() {
            let key = DataKey2::ArbiterVoteDelegate(
                engagement_id.clone(),
                engagement.arbiters.get(i).unwrap(),
            );
            let delegate: Option<Address> = env.storage().persistent().get(&key);
            if delegate.as_ref() == Some(&new_arbiter) {
                env.storage().persistent().remove(&key);
            }
        }

        env.storage()
            .persistent()
            .set(&DataKey::Engagement(engagement_id.clone()), &engagement);
        Self::bump_engagement_ttl(&env, &engagement_id);

        env.events().publish(
            (Symbol::new(&env, "arbiter_added"), engagement_id),
            (new_arbiter, engagement.quorum),
        );
    }

    /// Admin shrinks an engagement's arbiter panel by removing `arbiter`'s
    /// slot (and its weight, on a weighted panel). If the current quorum
    /// would exceed what the remaining panel can reach, the call panics
    /// unless `new_quorum` supplies a reachable one; `new_quorum` may also
    /// lower quorum when it would still be reachable.
    ///
    /// Clears the removed arbiter's vote delegation and any pending
    /// succession nomination it made. Same quarantine and dispute rules as
    /// [`Self::admin_add_arbiter`].
    ///
    /// # Panics
    /// - `"unauthorized"` / `"NoAdmin"` — caller is not the admin.
    /// - `"engagement not found"` / `"engagement is in a terminal state"`.
    /// - `"PanelChangeDuringDispute"` — a milestone is currently `Disputed`.
    /// - `"ArbiterNotFound"` — `arbiter` is not on the panel.
    /// - `"at least one arbiter required"` — `arbiter` is the last one.
    /// - `"QuorumUnreachable"` — no `new_quorum` given and the current quorum
    ///   exceeds the remaining panel's total weight.
    /// - `"invalid quorum"` — `new_quorum` is 0 or exceeds the remaining
    ///   panel's total weight.
    ///
    /// # Events
    /// Emits `("arbiter_removed", engagement_id)` with `(arbiter, quorum)`.
    pub fn admin_remove_arbiter(
        env: Env,
        admin: Address,
        engagement_id: String,
        arbiter: Address,
        new_quorum: Option<u32>,
    ) {
        Self::assert_admin(&env, &admin);
        let mut engagement = Self::get_engagement_for_panel_change(&env, &engagement_id);

        let slot = engagement
            .arbiters
            .first_index_of(&arbiter)
            .unwrap_or_else(|| panic!("ArbiterNotFound"));
        if engagement.arbiters.len() == 1 {
            panic!("at least one arbiter required");
        }

        engagement.arbiters.remove(slot);
        if let Some(weights) = engagement.arbiter_weights.as_mut() {
            weights.remove(slot);
        }
        match new_quorum {
            Some(q) => {
                Self::assert_panel_quorum_valid(&engagement, q);
                engagement.quorum = q;
            }
            None => {
                if engagement.quorum > Self::total_arbiter_weight(&engagement) {
                    panic!("QuorumUnreachable");
                }
            }
        }

        env.storage()
            .persistent()
            .remove(&DataKey2::ArbiterVoteDelegate(engagement_id.clone(), arbiter.clone()));
        let nomination_key = DataKey::PendingArbiter(engagement_id.clone());
        let nomination: Option<ArbiterNomination> = env.storage().persistent().get(&nomination_key);
        if nomination.is_some_and(|n| n.current == arbiter) {
            env.storage().persistent().remove(&nomination_key);
        }

        env.storage()
            .persistent()
            .set(&DataKey::Engagement(engagement_id.clone()), &engagement);
        Self::bump_engagement_ttl(&env, &engagement_id);

        env.events().publish(
            (Symbol::new(&env, "arbiter_removed"), engagement_id),
            (arbiter, engagement.quorum),
        );
    }

    /// Load an engagement whose panel is about to be resized, rejecting
    /// terminal engagements and ones with a dispute in progress.
    fn get_engagement_for_panel_change(env: &Env, engagement_id: &String) -> Engagement {
        let engagement = Self::get_engagement_internal(env, engagement_id);
        if Self::is_terminal_status(&engagement.status) {
            panic!("engagement is in a terminal state");
        }
        let disputed = (0..engagement.milestones.len())
            .any(|i| engagement.milestones.get(i).unwrap().status == MilestoneStatus::Disputed);
        if disputed {
            panic!("PanelChangeDuringDispute");
        }
        engagement
    }

    /// Panics `"invalid quorum"` unless `quorum` is reachable by the panel:
    /// at least 1 and at most its total weight (its size when unweighted).
    fn assert_panel_quorum_valid(engagement: &Engagement, quorum: u32) {
        if quorum == 0 || quorum > Self::total_arbiter_weight(engagement) {
            panic!("invalid quorum");
        }
    }
}
