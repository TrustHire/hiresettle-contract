use crate::*;
use soroban_sdk::{contractimpl, token, Address, Bytes, BytesN, Env, String, Symbol, Vec};

#[contractimpl]
impl HireSettleContract {
    // ----------------------------------------------------------
    // RAISE DISPUTE
    // ----------------------------------------------------------

    /// Raise a dispute on a milestone whose proof has been submitted by the
    /// recruiter, moving it into `Disputed` status so that the contract's
    /// arbiters can vote on the outcome.
    ///
    /// # Caller
    /// `company`: must be the engagement's company address or its registered
    /// company co-signer, and must sign the transaction.
    ///
    /// # Behaviour
    /// - The engagement must be `Active`.
    /// - The target milestone must be in `ProofSubmitted` status.
    /// - The dispute must be raised within the dispute window
    ///   (default 51 840 ledgers ≈ 3 days, or the engagement's agreed
    ///   override — see [`Self::get_engagement_dispute_window`]) counted from
    ///   `proof_submitted_at`.
    /// - The milestone transitions to `Disputed` and the supplied `reason`
    ///   (max 128 bytes) is stored for arbiter review.
    /// - After this call the arbiter-vote flow can begin:
    ///   see [`Self::cast_arbiter_vote`].
    ///
    /// # Panics
    /// - `"EngagementPaused"`: the engagement has been paused by the admin.
    /// - Authentication fails for `company` when `company.require_auth()` is
    ///   evaluated.
    /// - `"ReasonTooLong"`: `reason` is longer than 128 bytes.
    /// - `"engagement not found"`: no engagement exists for `engagement_id`.
    /// - `"engagement is not active"`: the engagement is not in `Active` status.
    /// - `"unauthorized"`: the authenticated caller is neither the engagement's
    ///   company nor its registered company co-signer.
    /// - `"invalid milestone index"`: `milestone_index` does not identify a
    ///   milestone in the engagement.
    /// - `"can only dispute a submitted proof"`: the milestone is not in
    ///   `ProofSubmitted` status.
    /// - `"DisputeWindowClosed"`: the current ledger is after the dispute
    ///   window calculated from `proof_submitted_at`.
    ///
    /// # Events
    /// Emits `("dispute_raised", engagement_id)` with
    /// `(milestone_index, reason)`.
    pub fn raise_dispute(
        env: Env,
        company: Address,
        engagement_id: String,
        milestone_index: u32,
        reason: String,
        category: DisputeCategory,
    ) {
        Self::assert_engagement_not_paused(&env, &engagement_id);
        Self::assert_function_not_paused(&env, FN_RAISE_DISPUTE);
        Self::assert_milestone_not_on_hold(&env, &engagement_id, milestone_index);
        company.require_auth();

        if reason.len() > 128 {
            panic!("ReasonTooLong");
        }

        let mut engagement = Self::get_engagement_internal(&env, &engagement_id);

        if engagement.status != EngagementStatus::Active {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }

        if !Self::is_company_disputer(&env, &company, &engagement.company, &engagement_id) {
            panic!("{}", ERR_UNAUTHORIZED);
        }

        Self::assert_milestone_disputable(&env, &engagement, &engagement_id, milestone_index);
        let company_party = engagement.company.clone();
        Self::apply_dispute_raised(
            &env,
            &mut engagement,
            &engagement_id,
            milestone_index,
            &company,
            &company_party,
            &reason,
            &category,
        );

        engagement.last_activity_ledger = env.ledger().sequence();
        env.storage()
            .persistent()
            .set(&DataKey::Engagement(engagement_id.clone()), &engagement);
        Self::bump_engagement_ttl(&env, &engagement_id);
        // Issue #575: identify the team member when the disputer is not the
        // company itself.
        if Self::company_member_role(&env, &engagement.company, &company).is_some() {
            env.events().publish(
                (
                    Symbol::new(&env, "dispute_raised_by_member"),
                    engagement_id.clone(),
                ),
                (milestone_index, company.clone()),
            );
        }
    }

    // ----------------------------------------------------------
    // RECRUITER-INITIATED DISPUTE
    // ----------------------------------------------------------

    /// Raise a dispute as the recruiter, so that the arbiter panel can decide
    /// whether the milestone should be paid. Two situations are eligible:
    ///
    /// - The milestone is `ProofSubmitted` and the company has left it
    ///   unconfirmed past the confirm window (`ConfirmWindowNotElapsed`
    ///   otherwise).
    /// - The milestone is `Pending` again because an earlier dispute on it was
    ///   rejected, i.e. it has at least one dispute cycle on record.
    ///
    /// From there the flow is the same as a company dispute: the milestone
    /// becomes `Disputed`, the panel votes, and the result can escalate. The
    /// per-milestone dispute cycle cap applies, and the raise counts toward the
    /// recruiter's party dispute stats.
    ///
    /// # Caller
    /// `recruiter`: must be the engagement's recruiter or its registered
    /// co-signer, and must sign the transaction.
    ///
    /// # Panics
    /// - `"EngagementPaused"`, `"MilestoneOnHold"`, `"ContractPaused"` — frozen.
    /// - `"ReasonTooLong"` — `reason` is longer than 128 bytes.
    /// - `"engagement not found"` / `"engagement is not active"` — as for
    ///   `raise_dispute`.
    /// - `"unauthorized"` — caller is neither the recruiter nor its co-signer.
    /// - `"RetainerNotDisputable"` — the milestone is a retainer.
    /// - `"ConfirmWindowNotElapsed"` — `ProofSubmitted` and the confirm window
    ///   has not yet passed since `proof_submitted_at`.
    /// - `"can only dispute a submitted proof"` — the milestone is `Disputed`,
    ///   or is `Pending` without a rejected dispute on record.
    /// - `"MaxDisputeCyclesReached"` — the milestone hit its dispute cycle cap.
    ///
    /// # Events
    /// Same as `raise_dispute`, with category `Other`.
    pub fn raise_recruiter_dispute(
        env: Env,
        recruiter: Address,
        engagement_id: String,
        milestone_index: u32,
        reason: String,
    ) {
        Self::assert_engagement_not_paused(&env, &engagement_id);
        Self::assert_function_not_paused(&env, FN_RAISE_DISPUTE);
        Self::assert_milestone_not_on_hold(&env, &engagement_id, milestone_index);
        recruiter.require_auth();

        if reason.len() > 128 {
            panic!("ReasonTooLong");
        }

        let mut engagement = Self::get_engagement_internal(&env, &engagement_id);

        if engagement.status != EngagementStatus::Active {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }

        if !Self::is_authorized_recruiter(&env, &recruiter, &engagement.recruiter) {
            panic!("{}", ERR_UNAUTHORIZED);
        }

        Self::assert_milestone_recruiter_disputable(
            &env,
            &engagement,
            &engagement_id,
            milestone_index,
        );
        let recruiter_party = engagement.recruiter.clone();
        Self::apply_dispute_raised(
            &env,
            &mut engagement,
            &engagement_id,
            milestone_index,
            &recruiter,
            &recruiter_party,
            &reason,
            &DisputeCategory::Other,
        );

        engagement.last_activity_ledger = env.ledger().sequence();
        env.storage()
            .persistent()
            .set(&DataKey::Engagement(engagement_id.clone()), &engagement);
        Self::bump_engagement_ttl(&env, &engagement_id);
    }

    /// Panic unless the recruiter may dispute `milestone_index` right now. See
    /// [`Self::raise_recruiter_dispute`] for the eligible states.
    fn assert_milestone_recruiter_disputable(
        env: &Env,
        engagement: &Engagement,
        engagement_id: &String,
        milestone_index: u32,
    ) {
        let milestone = Self::get_milestone_or_panic(engagement, milestone_index);

        if matches!(&milestone.kind, MilestoneKind::Retainer(_)) {
            panic!("RetainerNotDisputable");
        }

        match milestone.status {
            MilestoneStatus::ProofSubmitted => {
                let window: u32 = env
                    .storage()
                    .instance()
                    .get(&DataKey::Config(ConfigKey::ConfirmWindow))
                    .unwrap_or(DEFAULT_CONFIRM_WINDOW_LEDGERS);
                if env.ledger().sequence() <= milestone.proof_submitted_at + window {
                    panic!("ConfirmWindowNotElapsed");
                }
            }
            MilestoneStatus::Pending => {
                // Pending with a dispute cycle on record means an earlier
                // dispute was rejected back to Pending.
                if Self::get_dispute_cycles(
                    env.clone(),
                    engagement_id.clone(),
                    milestone_index,
                ) == 0
                {
                    panic!("can only dispute a submitted proof");
                }
            }
            _ => panic!("can only dispute a submitted proof"),
        }
    }

    // ----------------------------------------------------------
    // ISSUE #659 — DISPUTES BY CATEGORY
    // ----------------------------------------------------------

    /// Raise a dispute and tag it with `category` for category-indexed queries.
    /// The category is durable: it stays in the index after the dispute is
    /// resolved, so dashboards can list historical disputes too.
    pub fn raise_dispute_with_category(
        env: Env,
        company: Address,
        engagement_id: String,
        milestone_index: u32,
        reason: String,
        category: String,
    ) {
        env.storage().persistent().set(
            &DataKey3::DisputeCategory(engagement_id.clone(), milestone_index),
            &category,
        );
        Self::raise_dispute(
            env,
            company,
            engagement_id,
            milestone_index,
            reason,
            DisputeCategory::Other,
        );
    }

    /// Add a newly raised dispute to its category index (idempotent).
    pub(crate) fn record_dispute_category(env: &Env, engagement_id: &String, milestone_index: u32) {
        let Some(category) =
            env.storage()
                .persistent()
                .get::<DataKey3, String>(&DataKey3::DisputeCategory(
                    engagement_id.clone(),
                    milestone_index,
                ))
        else {
            return;
        };
        let key = DataKey3::DisputesByCategory(category);
        let mut entries: Vec<(String, u32)> = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| Vec::new(env));
        let entry = (engagement_id.clone(), milestone_index);
        if !(0..entries.len()).any(|i| entries.get(i).unwrap() == entry) {
            entries.push_back(entry);
            env.storage().persistent().set(&key, &entries);
            env.storage()
                .persistent()
                .extend_ttl(&key, 100_000, 6_300_000);
        }
    }

    // ----------------------------------------------------------
    // ISSUE #498 — BATCH RAISE DISPUTE
    // ----------------------------------------------------------

    /// Raise a dispute on several `ProofSubmitted` milestones of the same
    /// engagement in one call, all sharing `reason`. All-or-nothing, like
    /// `batch_confirm_milestones`: every index is validated before any
    /// milestone is touched, so one bad index rejects the whole batch.
    ///
    /// Each milestone ends up in exactly the state a separate `raise_dispute`
    /// call would leave it in (same `DisputeReason`, `DisputeRaisedAt`,
    /// dispute-history entry and arbiter-assignment count), because both
    /// paths share the same helpers.
    ///
    /// # Panics
    /// - `"EngagementPaused"` — the engagement has been paused by the admin.
    /// - `"EmptyIndices"` — `milestone_indices` is empty.
    /// - `"ReasonTooLong"` — `reason` is longer than 128 bytes.
    /// - `"DuplicateMilestoneIndex"` — an index appears more than once.
    /// - `"engagement not found"` / `"engagement is not active"` /
    ///   `"unauthorized"` — same as `raise_dispute`.
    /// - `"invalid milestone index"` / `"can only dispute a submitted proof"` /
    ///   `"DisputeWindowClosed"` — any single index fails the `raise_dispute`
    ///   preconditions.
    ///
    /// # Events
    /// One `("dispute_raised", engagement_id)` with `(milestone_index, reason)`
    /// per milestone (plus its `milestone_status_changed`), then one
    /// `("disputes_batch_raised", engagement_id)` with
    /// `(milestone_indices, reason)` for the batch.
    pub fn batch_raise_dispute(
        env: Env,
        company: Address,
        engagement_id: String,
        milestone_indices: Vec<u32>,
        reason: String,
        category: DisputeCategory,
    ) {
        Self::assert_engagement_not_paused(&env, &engagement_id);
        Self::assert_function_not_paused(&env, FN_RAISE_DISPUTE);
        company.require_auth();

        if milestone_indices.is_empty() {
            panic!("EmptyIndices");
        }
        if reason.len() > 128 {
            panic!("ReasonTooLong");
        }

        let mut engagement = Self::get_engagement_internal(&env, &engagement_id);

        if engagement.status != EngagementStatus::Active {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }

        if !Self::is_company_disputer(&env, &company, &engagement.company, &engagement_id) {
            panic!("{}", ERR_UNAUTHORIZED);
        }

        // Validate every index before mutating anything (atomic rejection).
        for i in 0..milestone_indices.len() {
            let idx = milestone_indices.get(i).unwrap();
            for j in (i + 1)..milestone_indices.len() {
                if milestone_indices.get(j).unwrap() == idx {
                    panic!("DuplicateMilestoneIndex");
                }
            }
            Self::assert_milestone_disputable(&env, &engagement, &engagement_id, idx);
        }

        let company_party = engagement.company.clone();
        for i in 0..milestone_indices.len() {
            let idx = milestone_indices.get(i).unwrap();
            Self::apply_dispute_raised(
                &env,
                &mut engagement,
                &engagement_id,
                idx,
                &company,
                &company_party,
                &reason,
                &category,
            );
        }

        engagement.last_activity_ledger = env.ledger().sequence();
        env.storage()
            .persistent()
            .set(&DataKey::Engagement(engagement_id.clone()), &engagement);
        Self::bump_engagement_ttl(&env, &engagement_id);

        env.events().publish(
            (
                Symbol::new(&env, "disputes_batch_raised"),
                engagement_id.clone(),
            ),
            (milestone_indices, reason, category),
        );
    }

    /// Panic unless `milestone_index` can be disputed right now: it must exist,
    /// be `ProofSubmitted`, and still be inside the dispute window. Shared by
    /// `raise_dispute` and `batch_raise_dispute` so both reject with the same
    /// messages.
    fn assert_milestone_disputable(
        env: &Env,
        engagement: &Engagement,
        engagement_id: &String,
        milestone_index: u32,
    ) {
        let milestone = Self::get_milestone_or_panic(engagement, milestone_index);

        if milestone.kind.is_retainer() {
            panic!("RetainerNotDisputable");
        }
        if milestone.status != MilestoneStatus::ProofSubmitted {
            panic!("can only dispute a submitted proof");
        }

        let current_ledger = env.ledger().sequence();
        let dispute_window = Self::engagement_dispute_window_internal(env, engagement_id);

        if current_ledger > milestone.proof_submitted_at + dispute_window {
            panic!("DisputeWindowClosed");
        }
    }

    /// Move an already-validated milestone to `Disputed`: store the reason and
    /// raise ledger, update arbiter stats and the dispute timeline, and emit
    /// `milestone_status_changed` + `dispute_raised`. Only mutates the
    /// in-memory `engagement`; the caller persists it.
    ///
    /// `disputer` is the address that raised the dispute (for the timeline);
    /// `stats_party` is the party whose dispute counter is incremented.
    fn apply_dispute_raised(
        env: &Env,
        engagement: &mut Engagement,
        engagement_id: &String,
        milestone_index: u32,
        disputer: &Address,
        stats_party: &Address,
        reason: &String,
        category: &DisputeCategory,
    ) {
        let current_ledger = env.ledger().sequence();
        let mut milestone = engagement.milestones.get(milestone_index).unwrap();

        // Issue #481: bound how many times a milestone can be re-disputed.
        let cycles_key = DataKey2::DisputeCycles(engagement_id.clone(), milestone_index);
        let cycles: u32 = env.storage().persistent().get(&cycles_key).unwrap_or(0);
        if cycles >= Self::get_max_dispute_cycles(env.clone()) {
            panic!("MaxDisputeCyclesReached");
        }
        env.storage().persistent().set(&cycles_key, &(cycles + 1));
        env.storage()
            .persistent()
            .extend_ttl(&cycles_key, 100_000, 6_300_000);

        let old_status = milestone.status.clone();
        milestone.status = MilestoneStatus::Disputed;
        engagement.milestones.set(milestone_index, milestone);

        env.storage().persistent().set(
            &DataKey::DisputeReason(engagement_id.clone(), milestone_index),
            reason,
        );

        // Issue #501: durable record for the engagement timeline;
        // `DisputeReason` above is cleared once the dispute resolves.
        Self::record_dispute_raised(
            env,
            engagement_id,
            milestone_index,
            disputer,
            reason,
            category,
        );

        // Issue #468: every panel member is now on the hook for a vote.
        Self::record_arbiter_assignments(env, &engagement.arbiters);

        // Recusals are per dispute; drop any left over from an earlier
        // dispute on this milestone that was settled by escalation.
        Self::clear_recused_arbiters(env, engagement_id, milestone_index);

        // Issue #246: record when the dispute was raised so `escalate_dispute`
        // can measure elapsed time against the dispute window.
        env.storage().persistent().set(
            &DataKey::DisputeRaisedAt(engagement_id.clone(), milestone_index),
            &current_ledger,
        );

        Self::emit_milestone_status_changed(
            env,
            engagement_id,
            milestone_index,
            old_status,
            MilestoneStatus::Disputed,
        );

        env.events().publish(
            (Symbol::new(env, "dispute_raised"), engagement_id.clone()),
            (milestone_index, reason.clone(), category.clone()),
        );

        // Issue #581: count the newly raised dispute against the raising party.
        Self::record_dispute_raised_party(env, stats_party);
        // Issue #659: maintain the category index on raise. Resolution paths
        // deliberately leave this index untouched.
        Self::record_dispute_category(env, engagement_id, milestone_index);

        // Issue #656: a new dispute starts with no hidden votes, even if an
        // earlier dispute on this milestone was never fully revealed.
        for slot in engagement.arbiters.iter() {
            env.storage().persistent().remove(&DataKey3::VoteCommit(
                engagement_id.clone(),
                milestone_index,
                slot,
            ));
        }
    }

    // ----------------------------------------------------------
    // ISSUE #656 — COMMIT-REVEAL ARBITER VOTING
    // ----------------------------------------------------------

    /// Admin toggle for commit-reveal voting. Enabled globally; each dispute's
    /// commit phase runs for `commit_phase_ledgers` ledgers from the moment the
    /// dispute is raised.
    pub fn set_commit_reveal_voting(env: Env, admin: Address, enabled: bool) {
        Self::assert_admin(&env, &admin);
        env.storage()
            .instance()
            .set(&DataKey::Config(ConfigKey::CommitRevealVoting), &enabled);
        env.events()
            .publish((Symbol::new(&env, "commit_reveal_voting_set"),), enabled);
    }

    /// Whether commit-reveal voting is currently enabled (default `false`).
    pub fn is_commit_reveal_voting_enabled(env: Env) -> bool {
        Self::commit_reveal_enabled(&env)
    }

    /// Set the commit-phase length in ledgers. `0` is rejected: an instant
    /// commit phase cannot hide votes at all.
    pub fn set_commit_phase_ledgers(env: Env, admin: Address, ledgers: u32) {
        Self::assert_admin(&env, &admin);
        if ledgers == 0 {
            panic!("InvalidCommitPhaseLedgers");
        }
        env.storage()
            .instance()
            .set(&DataKey::Config(ConfigKey::CommitPhaseLedgers), &ledgers);
        env.events()
            .publish((Symbol::new(&env, "commit_phase_ledgers_set"),), ledgers);
    }

    /// Length of the commit phase in ledgers (default `DEFAULT_COMMIT_PHASE_LEDGERS`).
    pub fn get_commit_phase_ledgers(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::CommitPhaseLedgers))
            .unwrap_or(DEFAULT_COMMIT_PHASE_LEDGERS)
    }

    pub(crate) fn commit_reveal_enabled(env: &Env) -> bool {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::CommitRevealVoting))
            .unwrap_or(false)
    }

    /// Hash a binary vote and salt exactly as `commit_vote` expects.
    /// `vote` is one byte (`0x01` approve, `0x00` reject), followed verbatim by
    /// the salt bytes: `sha256(vote || salt)`.
    pub fn hash_vote_commitment(env: Env, vote: bool, salt: BytesN<32>) -> BytesN<32> {
        let mut preimage = Bytes::new(&env);
        preimage.push_back(if vote { 1 } else { 0 });
        preimage.extend_from_array(&salt.to_array());
        env.crypto().sha256(&preimage).to_bytes()
    }

    /// Commit a hidden vote during the commit phase. The commitment is
    /// `sha256(vote || salt)` (see [`Self::hash_vote_commitment`]); it is stored
    /// without revealing either input. Votes are only counted on reveal, so an
    /// unrevealed commitment is automatically a non-vote.
    pub fn commit_vote(
        env: Env,
        arbiter: Address,
        engagement_id: String,
        milestone_index: u32,
        commitment: BytesN<32>,
    ) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        Self::assert_milestone_not_on_hold(&env, &engagement_id, milestone_index);
        arbiter.require_auth();
        if !Self::commit_reveal_enabled(&env) {
            panic!("CommitRevealDisabled");
        }

        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        if engagement.status != EngagementStatus::Active {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }
        let caller = arbiter;
        let (arbiter, _slot_index) =
            Self::resolve_voting_arbiter(&env, &engagement, &engagement_id, &caller);
        let milestone = Self::get_milestone_or_panic(&engagement, milestone_index);
        if milestone.status != MilestoneStatus::Disputed {
            panic!("milestone is not in disputed status");
        }
        Self::assert_evidence_window_closed(&env, &engagement_id, milestone_index);
        if Self::is_arbiter_recused(&env, &engagement_id, milestone_index, &arbiter) {
            panic!("ArbiterRecused");
        }
        if env.storage().persistent().has(&DataKey2::ArbiterSplitVotes(
            engagement_id.clone(),
            milestone_index,
        )) {
            panic!("MixedVoteModes");
        }

        let raised_at: u32 = env
            .storage()
            .persistent()
            .get(&DataKey::DisputeRaisedAt(
                engagement_id.clone(),
                milestone_index,
            ))
            .unwrap_or_else(|| panic!("no dispute in progress"));
        let commit_end = raised_at.saturating_add(Self::get_commit_phase_ledgers(env.clone()));
        if env.ledger().sequence() > commit_end {
            panic!("CommitPhaseClosed");
        }

        let key = DataKey3::VoteCommit(engagement_id.clone(), milestone_index, arbiter.clone());
        if env.storage().persistent().has(&key) {
            panic!("AlreadyCommitted");
        }
        let record = VoteCommitment {
            commitment,
            committed_at_ledger: env.ledger().sequence(),
            revealed: false,
            rationale_hash: String::from_str(&env, ""),
        };
        env.storage().persistent().set(&key, &record);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
        env.events().publish(
            (Symbol::new(&env, "vote_committed"), engagement_id),
            (milestone_index, caller),
        );
    }

    /// Reveal a previously committed vote. Recomputes `sha256(vote || salt)`
    /// and rejects a wrong vote or salt with `"InvalidVoteReveal"`. Reveals are
    /// accepted only after the commit phase closes; unrevealed commitments do
    /// not contribute to the tally.
    pub fn reveal_vote(
        env: Env,
        arbiter: Address,
        engagement_id: String,
        milestone_index: u32,
        vote: bool,
        salt: BytesN<32>,
        rationale_hash: Option<String>,
    ) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        Self::assert_milestone_not_on_hold(&env, &engagement_id, milestone_index);
        arbiter.require_auth();
        if !Self::commit_reveal_enabled(&env) {
            panic!("CommitRevealDisabled");
        }

        let mut engagement = Self::get_engagement_internal(&env, &engagement_id);
        if engagement.status != EngagementStatus::Active {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }
        let caller = arbiter;
        let (arbiter, slot_index) =
            Self::resolve_voting_arbiter(&env, &engagement, &engagement_id, &caller);
        let milestone = Self::get_milestone_or_panic(&engagement, milestone_index);
        if milestone.status != MilestoneStatus::Disputed {
            panic!("milestone is not in disputed status");
        }
        Self::assert_evidence_window_closed(&env, &engagement_id, milestone_index);
        if Self::is_arbiter_recused(&env, &engagement_id, milestone_index, &arbiter) {
            panic!("ArbiterRecused");
        }

        let raised_at: u32 = env
            .storage()
            .persistent()
            .get(&DataKey::DisputeRaisedAt(
                engagement_id.clone(),
                milestone_index,
            ))
            .unwrap_or_else(|| panic!("no dispute in progress"));
        let commit_end = raised_at.saturating_add(Self::get_commit_phase_ledgers(env.clone()));
        if env.ledger().sequence() <= commit_end {
            panic!("RevealPhaseNotOpen");
        }

        let key = DataKey3::VoteCommit(engagement_id.clone(), milestone_index, arbiter.clone());
        let mut commitment: VoteCommitment = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| panic!("NoVoteCommitted"));
        if commitment.revealed {
            panic!("AlreadyRevealed");
        }
        let expected = Self::hash_vote_commitment(env.clone(), vote, salt);
        if expected != commitment.commitment {
            panic!("InvalidVoteReveal");
        }
        commitment.revealed = true;
        env.storage().persistent().set(&key, &commitment);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);

        let vote_key = DataKey::ArbiterVotes(engagement_id.clone(), milestone_index);
        let mut record: ArbiterVoteRecord = env
            .storage()
            .persistent()
            .get(&vote_key)
            .unwrap_or_else(|| Self::empty_vote_record(&env));
        for i in 0..record.voted.len() {
            if record.voted.get(i).unwrap() == arbiter {
                panic!("duplicate vote");
            }
        }
        let weight = Self::arbiter_weight(&engagement, slot_index);
        record.voted.push_back(arbiter.clone());
        record.approvals.push_back(vote);
        record
            .rationale_hashes
            .push_back(rationale_hash.unwrap_or(String::from_str(&env, "")));
        Self::record_arbiter_vote(&env, &arbiter, &engagement_id, milestone_index);
        if vote {
            record.approve_votes += 1;
            record.approve_weight += weight;
        } else {
            record.reject_votes += 1;
            record.reject_weight += weight;
        }

        env.events().publish(
            (Symbol::new(&env, "vote_revealed"), engagement_id.clone()),
            (milestone_index, arbiter.clone(), vote),
        );
        Self::settle_binary_vote(
            &env,
            &mut engagement,
            &engagement_id,
            milestone_index,
            &record,
            &arbiter,
            &caller,
        );
        engagement.last_activity_ledger = env.ledger().sequence();
        env.storage()
            .persistent()
            .set(&DataKey::Engagement(engagement_id.clone()), &engagement);
        Self::bump_engagement_ttl(&env, &engagement_id);
    }

    // ----------------------------------------------------------
    // ISSUE #657 — DISPUTE EVIDENCE WINDOW
    // ----------------------------------------------------------

    /// Set the ledger length of the post-dispute evidence window. `0` (the
    /// default) keeps the legacy behaviour: arbiters may vote immediately.
    pub fn set_evidence_window(env: Env, admin: Address, ledgers: u32) {
        Self::assert_admin(&env, &admin);
        env.storage()
            .instance()
            .set(&DataKey::Config(ConfigKey::EvidenceWindowLedgers), &ledgers);
        env.events()
            .publish((Symbol::new(&env, "evidence_window_set"),), ledgers);
    }

    /// Evidence-window length in ledgers (default `0`).
    pub fn get_evidence_window(env: Env) -> u32 {
        Self::evidence_window_internal(&env)
    }

    pub(crate) fn evidence_window_internal(env: &Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::EvidenceWindowLedgers))
            .unwrap_or(DEFAULT_EVIDENCE_WINDOW_LEDGERS)
    }

    /// Last ledger of the evidence window for an active dispute.
    fn evidence_window_end(env: &Env, engagement_id: &String, milestone_index: u32) -> u32 {
        let raised_at: u32 = env
            .storage()
            .persistent()
            .get(&DataKey::DisputeRaisedAt(
                engagement_id.clone(),
                milestone_index,
            ))
            .unwrap_or_else(|| panic!("no dispute in progress"));
        raised_at.saturating_add(Self::evidence_window_internal(env))
    }

    /// Panic while the dispute's evidence window is open.
    fn assert_evidence_window_closed(env: &Env, engagement_id: &String, milestone_index: u32) {
        if env.ledger().sequence() < Self::evidence_window_end(env, engagement_id, milestone_index)
        {
            panic!("EvidenceWindowOpen");
        }
        Self::assert_mediation_period_elapsed(env, engagement_id, milestone_index);
    }

    fn assert_mediation_period_elapsed(env: &Env, engagement_id: &String, milestone_index: u32) {
        let (mediator, mediation_ledgers) = Self::mediation_config(env, engagement_id);
        if mediator.is_none() || mediation_ledgers == 0 {
            return;
        }
        let raised_at: u32 = env
            .storage()
            .persistent()
            .get(&DataKey::DisputeRaisedAt(
                engagement_id.clone(),
                milestone_index,
            ))
            .unwrap_or_else(|| panic!("no dispute in progress"));
        if env.ledger().sequence() < raised_at.saturating_add(mediation_ledgers) {
            panic!("MediationInProgress");
        }
    }

    fn assert_mediation_period_open(env: &Env, engagement_id: &String, milestone_index: u32) {
        let (mediator, mediation_ledgers) = Self::mediation_config(env, engagement_id);
        if mediator.is_none() || mediation_ledgers == 0 {
            panic!("MediationUnavailable");
        }
        let raised_at: u32 = env
            .storage()
            .persistent()
            .get(&DataKey::DisputeRaisedAt(
                engagement_id.clone(),
                milestone_index,
            ))
            .unwrap_or_else(|| panic!("no dispute in progress"));
        if env.ledger().sequence() >= raised_at.saturating_add(mediation_ledgers) {
            panic!("MediationWindowClosed");
        }
    }

    fn mediation_config(env: &Env, engagement_id: &String) -> (Option<Address>, u32) {
        env.storage()
            .persistent()
            .get(&DataKey4::EngagementMediation(engagement_id.clone()))
            .unwrap_or((None, 0))
    }

    pub fn get_engagement_mediation(env: Env, engagement_id: String) -> (Option<Address>, u32) {
        Self::mediation_config(&env, &engagement_id)
    }

    pub fn get_mediator_acceptances(
        env: Env,
        engagement_id: String,
        milestone_index: u32,
    ) -> (bool, bool) {
        env.storage()
            .persistent()
            .get(&DataKey4::MediatorSettlementAcceptances(
                engagement_id,
                milestone_index,
            ))
            .unwrap_or((false, false))
    }

    /// Attach an evidence hash (e.g. an IPFS CID or proof URI) while a
    /// dispute's evidence window is open. Either the company side (including
    /// a registered disputer) or the recruiter side may attach one hash.
    pub fn attach_dispute_evidence(
        env: Env,
        party: Address,
        engagement_id: String,
        milestone_index: u32,
        evidence_hash: String,
    ) {
        Self::assert_engagement_not_paused(&env, &engagement_id);
        party.require_auth();
        if evidence_hash.is_empty() {
            panic!("InvalidEvidenceHash");
        }
        if evidence_hash.len() > Self::get_max_proof_hash_length_internal(&env) {
            panic!("EvidenceHashTooLong");
        }

        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        let milestone = Self::get_milestone_or_panic(&engagement, milestone_index);
        if milestone.status != MilestoneStatus::Disputed {
            panic!("milestone is not in disputed status");
        }
        if env.ledger().sequence()
            >= Self::evidence_window_end(&env, &engagement_id, milestone_index)
        {
            panic!("EvidenceWindowClosed");
        }

        let company_side =
            Self::is_company_disputer(&env, &party, &engagement.company, &engagement_id);
        let recruiter_side = Self::is_authorized_recruiter(&env, &party, &engagement.recruiter);
        if !company_side && !recruiter_side {
            panic!("{}", ERR_UNAUTHORIZED);
        }

        let key = DataKey3::DisputeEvidence(engagement_id.clone(), milestone_index);
        let mut evidence: DisputeEvidence = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or(DisputeEvidence {
                company_hash: None,
                recruiter_hash: None,
                candidate_hash: None,
            });
        if company_side {
            evidence.company_hash = Some(evidence_hash.clone());
        }
        if recruiter_side {
            evidence.recruiter_hash = Some(evidence_hash.clone());
        }
        env.storage().persistent().set(&key, &evidence);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
        env.events().publish(
            (
                Symbol::new(&env, "dispute_evidence_attached"),
                engagement_id,
            ),
            (milestone_index, party, evidence_hash),
        );
    }

    /// Attach the engagement candidate's evidence hash while a dispute's
    /// evidence window is open (issue #774). Only the candidate configured on
    /// the engagement may call this; it occupies a single slot per dispute,
    /// so a later call replaces the earlier hash. Engagements without a
    /// candidate can never use it.
    pub fn attach_candidate_evidence(
        env: Env,
        candidate: Address,
        engagement_id: String,
        milestone_index: u32,
        evidence_hash: String,
    ) {
        Self::assert_engagement_not_paused(&env, &engagement_id);
        candidate.require_auth();
        if evidence_hash.is_empty() {
            panic!("InvalidEvidenceHash");
        }
        if evidence_hash.len() > Self::get_max_proof_hash_length_internal(&env) {
            panic!("EvidenceHashTooLong");
        }

        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        let configured = engagement
            .candidate
            .clone()
            .unwrap_or_else(|| panic!("NoCandidateConfigured"));
        if candidate != configured {
            panic!("{}", ERR_UNAUTHORIZED);
        }
        let milestone = Self::get_milestone_or_panic(&engagement, milestone_index);
        if milestone.status != MilestoneStatus::Disputed {
            panic!("milestone is not in disputed status");
        }
        if env.ledger().sequence() >= Self::evidence_window_end(&env, &engagement_id, milestone_index) {
            panic!("EvidenceWindowClosed");
        }

        let key = DataKey3::DisputeEvidence(engagement_id.clone(), milestone_index);
        let mut evidence: DisputeEvidence = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or(DisputeEvidence {
                company_hash: None,
                recruiter_hash: None,
                candidate_hash: None,
            });
        evidence.candidate_hash = Some(evidence_hash.clone());
        env.storage().persistent().set(&key, &evidence);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
        env.events().publish(
            (
                Symbol::new(&env, "dispute_evidence_attached"),
                engagement_id,
            ),
            (milestone_index, candidate, evidence_hash),
        );
    }

    /// Read the evidence hashes attached during an open (or past) window.
    pub fn get_dispute_evidence(
        env: Env,
        engagement_id: String,
        milestone_index: u32,
    ) -> Option<DisputeEvidence> {
        env.storage()
            .persistent()
            .get(&DataKey3::DisputeEvidence(engagement_id, milestone_index))
    }

    // ----------------------------------------------------------
    // ISSUE #581 — DISPUTE STATISTICS PER PARTY
    // ----------------------------------------------------------

    /// Load a party's dispute counters, defaulting to all zeros.
    fn load_party_dispute_stats(env: &Env, party: &Address) -> DisputeStats {
        env.storage()
            .persistent()
            .get(&DataKey3::PartyDisputeStats(party.clone()))
            .unwrap_or(DisputeStats {
                disputes_raised: 0,
                disputes_won: 0,
                disputes_lost: 0,
                escalations: 0,
            })
    }

    fn store_party_dispute_stats(env: &Env, party: &Address, stats: &DisputeStats) {
        let key = DataKey3::PartyDisputeStats(party.clone());
        env.storage().persistent().set(&key, stats);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
    }

    /// Record a win (`won == true`) or loss for one party.
    fn record_party_result(env: &Env, party: &Address, won: bool) {
        let mut stats = Self::load_party_dispute_stats(env, party);
        if won {
            stats.disputes_won = stats.disputes_won.saturating_add(1);
        } else {
            stats.disputes_lost = stats.disputes_lost.saturating_add(1);
        }
        Self::store_party_dispute_stats(env, party, &stats);
    }

    /// Record a dispute outcome for both sides of an engagement.
    /// `recruiter_won == true` means the milestone paid out (approve path);
    /// `false` means it was withheld (reject path). The co-recruiter, when
    /// present, is counted alongside the primary recruiter.
    pub(crate) fn record_dispute_outcome(env: &Env, engagement: &Engagement, recruiter_won: bool) {
        Self::record_party_result(env, &engagement.company, !recruiter_won);
        Self::record_party_result(env, &engagement.recruiter, recruiter_won);
        if let Some(co) = &engagement.co_recruiter {
            Self::record_party_result(env, co, recruiter_won);
        }
        // Issue #764: a lost dispute slashes the recruiter's stake to the company.
        if !recruiter_won {
            Self::slash_recruiter_stake(env, &engagement.recruiter, &engagement.company);
        }
    }

    /// Count a newly raised dispute against the party that raised it.
    pub(crate) fn record_dispute_raised_party(env: &Env, party: &Address) {
        let mut stats = Self::load_party_dispute_stats(env, party);
        stats.disputes_raised = stats.disputes_raised.saturating_add(1);
        Self::store_party_dispute_stats(env, party, &stats);
    }

    /// Count an escalation against every party to the engagement.
    pub(crate) fn record_dispute_escalation(env: &Env, engagement: &Engagement) {
        for party in [&engagement.company, &engagement.recruiter] {
            let mut stats = Self::load_party_dispute_stats(env, party);
            stats.escalations = stats.escalations.saturating_add(1);
            Self::store_party_dispute_stats(env, party, &stats);
        }
        if let Some(co) = &engagement.co_recruiter {
            let mut stats = Self::load_party_dispute_stats(env, co);
            stats.escalations = stats.escalations.saturating_add(1);
            Self::store_party_dispute_stats(env, co, &stats);
        }
    }

    /// Each arbiter calls this to cast their vote on a Disputed milestone.
    /// The dispute resolves automatically once either:
    ///   - `approve_weight >= quorum`  → payment released, milestone → Resolved
    ///   - `reject_weight > total_weight - quorum`  → proof cleared, milestone → Pending
    ///
    /// Without `arbiter_weights` every arbiter weighs 1, so these reduce to
    /// `approve_votes >= quorum` and `reject_votes > arbiters.len() - quorum`
    /// (issue #460).
    ///
    /// `arbiter` may be the arbiter themself or the vote delegate they set via
    /// [`Self::set_arbiter_vote_delegate`] (issue #463); either way the vote is
    /// recorded against the arbiter's slot.
    ///
    /// Duplicate votes for the same arbiter slot are rejected.
    ///
    /// `rationale_hash` (optional) may contain an IPFS CID or other URI
    /// documenting the arbiter's reasoning. Empty string is stored if `None`.
    ///
    /// # Panics
    /// - `"MixedVoteModes"` — split votes have already been cast on this dispute
    ///   (issue #462).
    pub fn cast_arbiter_vote(
        env: Env,
        arbiter: Address,
        engagement_id: String,
        milestone_index: u32,
        approve: bool,
        rationale_hash: Option<String>,
    ) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        Self::assert_milestone_not_on_hold(&env, &engagement_id, milestone_index);
        arbiter.require_auth();
        if Self::commit_reveal_enabled(&env) {
            panic!("CommitRevealRequired");
        }

        let mut engagement = Self::get_engagement_internal(&env, &engagement_id);

        if engagement.status != EngagementStatus::Active {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }

        let caller = arbiter;
        let (arbiter, slot_index) =
            Self::resolve_voting_arbiter(&env, &engagement, &engagement_id, &caller);

        let milestone = Self::get_milestone_or_panic(&engagement, milestone_index);

        if milestone.status != MilestoneStatus::Disputed {
            panic!("milestone is not in disputed status");
        }
        Self::assert_evidence_window_closed(&env, &engagement_id, milestone_index);

        if Self::is_arbiter_recused(&env, &engagement_id, milestone_index, &arbiter) {
            panic!("ArbiterRecused");
        }

        // Issue #462: a dispute is decided by binary or split votes, never both.
        if env.storage().persistent().has(&DataKey2::ArbiterSplitVotes(
            engagement_id.clone(),
            milestone_index,
        )) {
            panic!("MixedVoteModes");
        }

        let vote_key = DataKey::ArbiterVotes(engagement_id.clone(), milestone_index);
        let mut record: ArbiterVoteRecord = env
            .storage()
            .persistent()
            .get(&vote_key)
            .unwrap_or_else(|| Self::empty_vote_record(&env));

        // Reject duplicate votes.
        for i in 0..record.voted.len() {
            if record.voted.get(i).unwrap() == arbiter {
                panic!("duplicate vote");
            }
        }

        let weight = Self::arbiter_weight(&engagement, slot_index);
        record.voted.push_back(arbiter.clone());
        record.approvals.push_back(approve);
        record
            .rationale_hashes
            .push_back(rationale_hash.unwrap_or(String::from_str(&env, "")));
        Self::record_arbiter_vote(&env, &arbiter, &engagement_id, milestone_index);
        if approve {
            record.approve_votes += 1;
            record.approve_weight += weight;
        } else {
            record.reject_votes += 1;
            record.reject_weight += weight;
        }

        env.events().publish(
            (Symbol::new(&env, "arbiter_voted"), engagement_id.clone()),
            (milestone_index, approve),
        );

        Self::settle_binary_vote(
            &env,
            &mut engagement,
            &engagement_id,
            milestone_index,
            &record,
            &arbiter,
            &caller,
        );

        engagement.last_activity_ledger = env.ledger().sequence();
        env.storage()
            .persistent()
            .set(&DataKey::Engagement(engagement_id.clone()), &engagement);
        Self::bump_engagement_ttl(&env, &engagement_id);
    }

    /// Resolve the dispute if `record` has reached either quorum, otherwise
    /// persist the updated tally. Shared by `cast_arbiter_vote` and
    /// `change_arbiter_vote` so a changed vote that reaches quorum resolves
    /// exactly like a fresh one. The caller persists `engagement`.
    fn settle_binary_vote(
        env: &Env,
        engagement: &mut Engagement,
        engagement_id: &String,
        milestone_index: u32,
        record: &ArbiterVoteRecord,
        arbiter: &Address,
        caller: &Address,
    ) {
        let total_weight =
            Self::active_arbiter_weight(env, engagement, engagement_id, milestone_index);
        let quorum = engagement.quorum;

        if record.approve_weight >= quorum {
            let milestone = engagement.milestones.get(milestone_index).unwrap();
            let payment = (engagement.total_amount * milestone.payment_percent as i128) / 100;
            Self::score_panel_votes(env, engagement_id, milestone_index, record, true);
            Self::release_dispute_payout(
                env,
                engagement,
                engagement_id,
                milestone_index,
                payment,
                Some(arbiter),
                Some(Self::matching_binary_voters(record, true, env)),
                record.voted.len(),
                true,
                None,
            );
            Self::finish_dispute_resolved(env, engagement, engagement_id, milestone_index, caller);
            // Issue #581: approve pays out — recruiter side wins.
            Self::record_dispute_outcome(env, engagement, true);
        } else if record.reject_weight > total_weight - quorum {
            Self::score_panel_votes(env, engagement_id, milestone_index, record, false);
            Self::finish_dispute_rejected(env, engagement, engagement_id, milestone_index);
            // Issue #581: reject withholds — company wins.
            Self::record_dispute_outcome(env, engagement, false);
        } else {
            let vote_key = DataKey::ArbiterVotes(engagement_id.clone(), milestone_index);
            env.storage().persistent().set(&vote_key, record);
            env.storage()
                .persistent()
                .extend_ttl(&vote_key, 100_000, 6_300_000);
        }
    }

    // ----------------------------------------------------------
    // ISSUE #559 — ARBITER VOTE CHANGE
    // ----------------------------------------------------------

    /// An arbiter (or their vote delegate, issue #463) flips the binary vote
    /// they already cast on a still-`Disputed` milestone, moving their weight
    /// from one side of the tally to the other. Each arbiter slot may change
    /// its vote at most once per dispute.
    ///
    /// If the change brings either side to quorum, the dispute resolves
    /// exactly as it would have on a fresh `cast_arbiter_vote` (payout, fees,
    /// storage cleanup and events).
    ///
    /// `rationale_hash` (optional) may update the arbiter's rationale
    /// documentation. If `None`, the existing rationale is preserved.
    ///
    /// # Panics
    /// - `"engagement is not active"` / `"milestone is not in disputed status"`.
    /// - `"unauthorized"` — caller is neither an arbiter nor an arbiter's delegate.
    /// - `"ArbiterRecused"` — the arbiter recused from this dispute.
    /// - `"NotVoted"` — the arbiter has not cast a binary vote on this dispute.
    /// - `"VoteUnchanged"` — `approve` matches the arbiter's current vote.
    /// - `"VoteAlreadyChanged"` — the arbiter already changed their vote once.
    ///
    /// # Events
    /// Emits `("arbiter_vote_changed", engagement_id)` with
    /// `(milestone_index, arbiter, approve)`.
    pub fn change_arbiter_vote(
        env: Env,
        arbiter: Address,
        engagement_id: String,
        milestone_index: u32,
        approve: bool,
        rationale_hash: Option<String>,
    ) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        Self::assert_milestone_not_on_hold(&env, &engagement_id, milestone_index);
        arbiter.require_auth();
        if Self::commit_reveal_enabled(&env) {
            panic!("CommitRevealRequired");
        }

        let mut engagement = Self::get_engagement_internal(&env, &engagement_id);

        if engagement.status != EngagementStatus::Active {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }

        let caller = arbiter;
        let (arbiter, slot_index) =
            Self::resolve_voting_arbiter(&env, &engagement, &engagement_id, &caller);

        let milestone = Self::get_milestone_or_panic(&engagement, milestone_index);

        if milestone.status != MilestoneStatus::Disputed {
            panic!("milestone is not in disputed status");
        }
        Self::assert_evidence_window_closed(&env, &engagement_id, milestone_index);

        if Self::is_arbiter_recused(&env, &engagement_id, milestone_index, &arbiter) {
            panic!("ArbiterRecused");
        }

        let vote_key = DataKey::ArbiterVotes(engagement_id.clone(), milestone_index);
        let mut record: ArbiterVoteRecord = env
            .storage()
            .persistent()
            .get(&vote_key)
            .unwrap_or_else(|| panic!("NotVoted"));

        let mut position: Option<u32> = None;
        for i in 0..record.voted.len() {
            if record.voted.get(i).unwrap() == arbiter {
                position = Some(i);
                break;
            }
        }
        let position = position.unwrap_or_else(|| panic!("NotVoted"));
        let previous = record
            .approvals
            .get(position)
            .unwrap_or_else(|| panic!("NotVoted"));

        if previous == approve {
            panic!("VoteUnchanged");
        }
        if record.changed.contains(&arbiter) {
            panic!("VoteAlreadyChanged");
        }

        let weight = Self::arbiter_weight(&engagement, slot_index);
        if approve {
            record.reject_votes -= 1;
            record.reject_weight -= weight;
            record.approve_votes += 1;
            record.approve_weight += weight;
        } else {
            record.approve_votes -= 1;
            record.approve_weight -= weight;
            record.reject_votes += 1;
            record.reject_weight += weight;
        }
        record.approvals.set(position, approve);
        record.changed.push_back(arbiter.clone());

        // Update rationale hash if provided
        if let Some(hash) = rationale_hash {
            record.rationale_hashes.set(position, hash);
        }

        env.events().publish(
            (
                Symbol::new(&env, "arbiter_vote_changed"),
                engagement_id.clone(),
            ),
            (milestone_index, arbiter.clone(), approve),
        );

        Self::settle_binary_vote(
            &env,
            &mut engagement,
            &engagement_id,
            milestone_index,
            &record,
            &arbiter,
            &caller,
        );

        engagement.last_activity_ledger = env.ledger().sequence();
        env.storage()
            .persistent()
            .set(&DataKey::Engagement(engagement_id.clone()), &engagement);
        Self::bump_engagement_ttl(&env, &engagement_id);
    }

    /// Pay `payment` of escrow out on a dispute resolved by arbiter vote:
    /// platform fee to treasury, arbiter fee to `arbiter`, remainder to the
    /// recruiter(s). Adds `payment` to `released_amount`.
    ///
    /// With `arbiter == None` (a dispute settled by `enforce_vote_deadline`,
    /// where no single vote decided it, issue #560) no arbiter fee is taken.
    pub(crate) fn release_dispute_payout(
        env: &Env,
        engagement: &mut Engagement,
        engagement_id: &String,
        milestone_index: u32,
        payment: i128,
        arbiter: Option<&Address>,
        matching_voters: Option<Vec<Address>>,
        total_voters: u32,
        recruiter_won: bool,
        mediator: Option<&Address>,
    ) {
        engagement.released_amount += payment;
        // Issue #578: dispute payout releases escrow.
        Self::adjust_escrow(env, engagement_id, &engagement.token, -payment);

        let effective_bps = Self::payout_fee_bps(env, engagement_id, engagement);
        let platform_fee_amount =
            Self::platform_fee_amount(env, engagement_id, payment, effective_bps);
        let after_platform_fee = payment - platform_fee_amount;

        let mediator_fee_amount = mediator
            .map(|_| {
                Self::basis_points_amount(
                    after_platform_fee,
                    Self::get_mediator_fee_bps(env.clone()),
                )
            })
            .unwrap_or(0);
        let after_mediator_fee = after_platform_fee - mediator_fee_amount;
        let arbiter_fee_bps: u32 = match arbiter {
            Some(_) => env
                .storage()
                .instance()
                .get(&DataKey::Config(ConfigKey::ArbiterFee))
                .unwrap_or(0u32),
            None => 0,
        };
        let arbiter_fee_amount = Self::basis_points_amount(after_mediator_fee, arbiter_fee_bps);

        let token_client = token::Client::new(env, &engagement.token);
        if platform_fee_amount > 0 {
            Self::collect_platform_fee(
                env,
                engagement,
                engagement_id,
                milestone_index,
                platform_fee_amount,
            );
        }
        if let (Some(mediator), true) = (mediator, mediator_fee_amount > 0) {
            token_client.transfer(
                &env.current_contract_address(),
                mediator,
                &mediator_fee_amount,
            );
            env.events().publish(
                (Symbol::new(env, "mediator_fee_paid"), engagement_id.clone()),
                (milestone_index, mediator.clone(), mediator_fee_amount),
            );
        }
        let mut net_payment = after_mediator_fee - arbiter_fee_amount;
        let majority_only = Self::get_arbiter_fee_majority_only(env.clone());
        let mut paid_arbiters = Vec::new(env);
        let mut allocated_arbiter_fee = 0i128;
        let mut fee_remainder_to_company = 0i128;
        if majority_only && arbiter_fee_amount > 0 {
            let voters = matching_voters.unwrap_or_else(|| {
                let mut voters = Vec::new(env);
                if let Some(arbiter) = arbiter {
                    voters.push_back(arbiter.clone());
                }
                voters
            });
            let voter_count = total_voters.max(voters.len());
            if voter_count > 0 {
                let per_voter = arbiter_fee_amount / i128::from(voter_count);
                for voter in voters.iter() {
                    if per_voter > 0 {
                        token_client.transfer(&env.current_contract_address(), &voter, &per_voter);
                        paid_arbiters.push_back(voter);
                        allocated_arbiter_fee += per_voter;
                    }
                }
                let remainder = arbiter_fee_amount - allocated_arbiter_fee;
                if recruiter_won {
                    net_payment += remainder;
                } else {
                    fee_remainder_to_company = remainder;
                }
            }
            if !paid_arbiters.is_empty() {
                env.events().publish(
                    (Symbol::new(env, "arbiter_fees_paid"), engagement_id.clone()),
                    (milestone_index, paid_arbiters, allocated_arbiter_fee),
                );
            }
        } else if let (Some(arbiter), true) = (arbiter, arbiter_fee_amount > 0) {
            token_client.transfer(
                &env.current_contract_address(),
                arbiter,
                &arbiter_fee_amount,
            );
            paid_arbiters.push_back(arbiter.clone());
            allocated_arbiter_fee = arbiter_fee_amount;
            env.events().publish(
                (Symbol::new(env, "arbiter_fees_paid"), engagement_id.clone()),
                (milestone_index, paid_arbiters, allocated_arbiter_fee),
            );
        }
        if fee_remainder_to_company > 0 {
            token_client.transfer(
                &env.current_contract_address(),
                &engagement.company,
                &fee_remainder_to_company,
            );
        }
        Self::distribute_recruiter_payout(env, engagement, net_payment, &token_client, false);
    }

    fn basis_points_amount(amount: i128, bps: u32) -> i128 {
        let bps = i128::from(bps);
        (amount / 10_000) * bps + ((amount % 10_000) * bps) / 10_000
    }

    fn matching_binary_voters(
        record: &ArbiterVoteRecord,
        approve: bool,
        env: &Env,
    ) -> Vec<Address> {
        let mut matching = Vec::new(env);
        for i in 0..record.voted.len() {
            if record.approvals.get(i) == Some(approve) {
                matching.push_back(record.voted.get(i).unwrap());
            }
        }
        matching
    }

    /// Reject a disputed milestone's proof after an arbiter vote: the
    /// milestone returns to `Pending` with its proof cleared, the dispute's
    /// storage is cleared, and the resolution events are emitted. The caller
    /// persists `engagement`.
    pub(crate) fn finish_dispute_rejected(
        env: &Env,
        engagement: &mut Engagement,
        engagement_id: &String,
        milestone_index: u32,
    ) {
        let mut milestone = engagement.milestones.get(milestone_index).unwrap();
        let old_status = milestone.status.clone();
        milestone.status = MilestoneStatus::Pending;
        milestone.proof_hash = String::from_str(env, "");
        milestone.proof_submitted_at = 0;
        // Issue #465: a rejected proof reopens the milestone, so the
        // recruiter's no-show clock restarts from here.
        if matches!(milestone.kind, MilestoneKind::Placement | MilestoneKind::Shortlist(_)) {
            Self::mark_milestone_pending_since(env, engagement_id, milestone_index);
        }
        engagement.milestones.set(milestone_index, milestone);
        Self::bond_record_rejection(env, engagement_id, milestone_index);

        env.storage().persistent().remove(&DataKey::ArbiterVotes(
            engagement_id.clone(),
            milestone_index,
        ));
        // Issue #564: a vote outcome invalidates any pending settlement.
        env.storage()
            .persistent()
            .remove(&DataKey2::DisputeSettlementProposal(
                engagement_id.clone(),
                milestone_index,
            ));
        env.storage()
            .persistent()
            .remove(&DataKey4::MediatorSettlementAcceptances(
                engagement_id.clone(),
                milestone_index,
            ));
        // A rejected proof starts a new submission round, so do not make
        // the recruiter wait for the cooldown before replacing it.
        env.storage().persistent().remove(&DataKey::LastProofAt(
            engagement_id.clone(),
            milestone_index,
        ));
        env.storage().persistent().remove(&DataKey::DisputeReason(
            engagement_id.clone(),
            milestone_index,
        ));
        env.storage().persistent().remove(&DataKey::DisputeRaisedAt(
            engagement_id.clone(),
            milestone_index,
        ));
        env.storage()
            .persistent()
            .remove(&DataKey::EscalatedDispute(
                engagement_id.clone(),
                milestone_index,
            ));
        Self::clear_recused_arbiters(env, engagement_id, milestone_index);

        env.events().publish(
            (Symbol::new(env, "dispute_resolved"), engagement_id.clone()),
            (milestone_index, false),
        );
        Self::emit_milestone_status_changed(
            env,
            engagement_id,
            milestone_index,
            old_status,
            MilestoneStatus::Pending,
        );
    }

    /// Move a disputed milestone to `Resolved` after an arbiter-vote payout,
    /// complete the engagement if every milestone is now done, clear the
    /// dispute's storage, and emit the resolution events. The caller persists
    /// `engagement`.
    pub(crate) fn finish_dispute_resolved(
        env: &Env,
        engagement: &mut Engagement,
        engagement_id: &String,
        milestone_index: u32,
        actor: &Address,
    ) {
        let mut milestone = engagement.milestones.get(milestone_index).unwrap();
        let old_status = milestone.status.clone();
        milestone.status = MilestoneStatus::Resolved;
        engagement.milestones.set(milestone_index, milestone);
        Self::bond_clear_rejection(env, engagement_id, milestone_index);

        let all_done = (0..engagement.milestones.len()).all(|i| {
            let s = engagement.milestones.get(i).unwrap().status;
            s == MilestoneStatus::Confirmed || s == MilestoneStatus::Resolved
        });
        let old_engagement_status = engagement.status.clone();
        if all_done {
            engagement.status = EngagementStatus::Completed;
            Self::sweep_dust_on_completion(env, &mut *engagement);
            Self::settle_bonds(env, engagement);
            Self::decrement_company_active_count(env, &engagement.company);
            Self::refund_split_withheld(env, engagement_id, engagement);
        }

        env.storage().persistent().remove(&DataKey::ArbiterVotes(
            engagement_id.clone(),
            milestone_index,
        ));
        env.storage()
            .persistent()
            .remove(&DataKey2::ArbiterSplitVotes(
                engagement_id.clone(),
                milestone_index,
            ));
        env.storage()
            .persistent()
            .remove(&DataKey2::DisputeSettlementProposal(
                engagement_id.clone(),
                milestone_index,
            ));
        env.storage()
            .persistent()
            .remove(&DataKey4::MediatorSettlementAcceptances(
                engagement_id.clone(),
                milestone_index,
            ));
        env.storage().persistent().remove(&DataKey::DisputeReason(
            engagement_id.clone(),
            milestone_index,
        ));
        env.storage().persistent().remove(&DataKey::DisputeRaisedAt(
            engagement_id.clone(),
            milestone_index,
        ));
        env.storage()
            .persistent()
            .remove(&DataKey::EscalatedDispute(
                engagement_id.clone(),
                milestone_index,
            ));
        Self::clear_recused_arbiters(env, engagement_id, milestone_index);

        env.events().publish(
            (Symbol::new(env, "dispute_resolved"), engagement_id.clone()),
            (milestone_index, true),
        );
        Self::emit_milestone_status_changed(
            env,
            engagement_id,
            milestone_index,
            old_status,
            MilestoneStatus::Resolved,
        );
        Self::emit_engagement_status_changed(
            env,
            engagement_id,
            old_engagement_status,
            engagement.status.clone(),
            Some(actor.clone()),
        );
    }

    // ----------------------------------------------------------
    // ISSUE #564 — MUTUAL DISPUTE SETTLEMENT
    // ----------------------------------------------------------

    /// Company or recruiter side proposes settling a dispute without the
    /// arbiters: `recruiter_bps` of the milestone goes to the recruiter, the
    /// rest back to the company. The other side accepts with
    /// [`Self::accept_dispute_settlement`]. A new proposal on the same dispute
    /// replaces the pending one.
    ///
    /// `proposer` may be the company or its co-signer, or the recruiter or
    /// its co-signer. The proposal only applies to the current dispute: it is
    /// dropped when the dispute resolves by vote first, and can never settle
    /// a later dispute on the same milestone.
    ///
    /// # Panics
    /// - `"InvalidRecruiterBps"` — `recruiter_bps` exceeds 10 000.
    /// - `"engagement is not active"` — engagement status is not `Active`.
    /// - `"unauthorized"` — caller is on neither side of the engagement.
    /// - `"milestone is not in disputed status"` — the milestone isn't `Disputed`.
    /// - `"DisputeEscalated"` — the dispute has been escalated to the super arbiter.
    ///
    /// # Events
    /// `("dispute_settlement_proposed", engagement_id)` with
    /// `(milestone_index, proposer, recruiter_bps)`.
    pub fn propose_dispute_settlement(
        env: Env,
        proposer: Address,
        engagement_id: String,
        milestone_index: u32,
        recruiter_bps: u32,
    ) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        Self::assert_milestone_not_on_hold(&env, &engagement_id, milestone_index);
        proposer.require_auth();

        if recruiter_bps > FULL_SPLIT_BPS {
            panic!("InvalidRecruiterBps");
        }

        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        if engagement.status != EngagementStatus::Active {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }
        let (mediator, _) = Self::mediation_config(&env, &engagement_id);
        let mediator_proposed = mediator.as_ref() == Some(&proposer);
        let proposed_by_company = if mediator_proposed {
            Self::assert_mediation_period_open(&env, &engagement_id, milestone_index);
            false
        } else if Self::is_authorized_company(&env, &proposer, &engagement.company) {
            true
        } else if Self::is_authorized_recruiter(&env, &proposer, &engagement.recruiter) {
            false
        } else {
            panic!("{}", ERR_UNAUTHORIZED);
        };
        Self::assert_dispute_settleable(&env, &engagement, &engagement_id, milestone_index);

        let proposal = DisputeSettlementProposal {
            proposer: proposer.clone(),
            proposed_by_company,
            recruiter_bps,
            dispute_cycle: Self::get_dispute_cycles(
                env.clone(),
                engagement_id.clone(),
                milestone_index,
            ),
            proposed_at_ledger: env.ledger().sequence(),
        };
        let key = DataKey2::DisputeSettlementProposal(engagement_id.clone(), milestone_index);
        env.storage().persistent().set(&key, &proposal);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
        let acceptance_key =
            DataKey4::MediatorSettlementAcceptances(engagement_id.clone(), milestone_index);
        if mediator_proposed {
            env.storage()
                .persistent()
                .set(&acceptance_key, &(false, false));
            env.storage()
                .persistent()
                .extend_ttl(&acceptance_key, 100_000, 6_300_000);
        } else {
            env.storage().persistent().remove(&acceptance_key);
        }

        env.events().publish(
            (
                Symbol::new(&env, "dispute_settlement_proposed"),
                engagement_id,
            ),
            (milestone_index, proposer, recruiter_bps),
        );
    }

    /// The other side accepts a pending dispute settlement. `recruiter_bps`
    /// of the milestone's share is paid to the recruiter(s) through the fee
    /// pipeline with no arbiter fee, the remainder is refunded to the company,
    /// the dispute's votes are cleared and the milestone becomes `Resolved`.
    ///
    /// # Panics
    /// - `"engagement is not active"` — engagement status is not `Active`.
    /// - `"no pending dispute settlement"` — nothing to accept, or the dispute
    ///   it was proposed for has since been resolved by vote.
    /// - `"unauthorized"` — caller is not on the side opposite the proposer.
    /// - `"milestone is not in disputed status"` / `"DisputeEscalated"` — the
    ///   dispute is no longer open to settlement.
    ///
    /// # Events
    /// - `("dispute_settled", engagement_id)` with
    ///   `(milestone_index, recruiter_bps, released, refunded)`.
    /// - The usual `dispute_resolved` / status-change events.
    pub fn accept_dispute_settlement(
        env: Env,
        acceptor: Address,
        engagement_id: String,
        milestone_index: u32,
    ) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        Self::assert_milestone_not_on_hold(&env, &engagement_id, milestone_index);
        acceptor.require_auth();

        let mut engagement = Self::get_engagement_internal(&env, &engagement_id);
        if engagement.status != EngagementStatus::Active {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }

        let key = DataKey2::DisputeSettlementProposal(engagement_id.clone(), milestone_index);
        let proposal: DisputeSettlementProposal = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| panic!("no pending dispute settlement"));

        let (mediator, _) = Self::mediation_config(&env, &engagement_id);
        let mediator_proposed = mediator.as_ref() == Some(&proposal.proposer);
        let is_company = Self::is_authorized_company(&env, &acceptor, &engagement.company);
        let is_recruiter = Self::is_authorized_recruiter(&env, &acceptor, &engagement.recruiter);
        let is_counterparty = if mediator_proposed {
            is_company || is_recruiter
        } else if proposal.proposed_by_company {
            is_recruiter
        } else {
            is_company
        };
        if !is_counterparty {
            panic!("{}", ERR_UNAUTHORIZED);
        }

        Self::assert_dispute_settleable(&env, &engagement, &engagement_id, milestone_index);
        if proposal.dispute_cycle
            != Self::get_dispute_cycles(env.clone(), engagement_id.clone(), milestone_index)
        {
            panic!("no pending dispute settlement");
        }
        if mediator_proposed {
            Self::assert_mediation_period_open(&env, &engagement_id, milestone_index);
            if mediator.as_ref() == Some(&acceptor) {
                panic!("MediatorCannotAccept");
            }
            let acceptance_key =
                DataKey4::MediatorSettlementAcceptances(engagement_id.clone(), milestone_index);
            let (mut accepted_by_company, mut accepted_by_recruiter) = env
                .storage()
                .persistent()
                .get(&acceptance_key)
                .unwrap_or((false, false));
            if is_company {
                if accepted_by_company {
                    panic!("SettlementAlreadyAccepted");
                }
                accepted_by_company = true;
            } else {
                if accepted_by_recruiter {
                    panic!("SettlementAlreadyAccepted");
                }
                accepted_by_recruiter = true;
            }
            if !accepted_by_company || !accepted_by_recruiter {
                env.storage().persistent().set(
                    &acceptance_key,
                    &(accepted_by_company, accepted_by_recruiter),
                );
                env.storage()
                    .persistent()
                    .extend_ttl(&acceptance_key, 100_000, 6_300_000);
                engagement.last_activity_ledger = env.ledger().sequence();
                env.storage()
                    .persistent()
                    .set(&DataKey::Engagement(engagement_id.clone()), &engagement);
                Self::bump_engagement_ttl(&env, &engagement_id);
                env.events().publish(
                    (
                        Symbol::new(&env, "dispute_settlement_accepted"),
                        engagement_id,
                    ),
                    (milestone_index, acceptor, is_company, false),
                );
                return;
            }
        }

        let share = Self::milestone_gross_amount(&env, &engagement, milestone_index);
        let released = (share * proposal.recruiter_bps as i128) / (FULL_SPLIT_BPS as i128);
        let refunded = share - released;

        if released > 0 {
            // `None`: no arbiter decided this, so no arbiter fee is charged.
            Self::release_dispute_payout(
                &env,
                &mut engagement,
                &engagement_id,
                milestone_index,
                released,
                None,
                None,
                0,
                true,
                mediator.as_ref().filter(|_| mediator_proposed),
            );
        }
        if refunded > 0 {
            engagement.released_amount += refunded;
            Self::adjust_escrow(&env, &engagement_id, &engagement.token, -refunded);
            token::Client::new(&env, &engagement.token).transfer(
                &env.current_contract_address(),
                &engagement.company,
                &refunded,
            );
        }

        env.events().publish(
            (Symbol::new(&env, "dispute_settled"), engagement_id.clone()),
            (milestone_index, proposal.recruiter_bps, released, refunded),
        );
        // Clears the vote tallies and the settlement proposal.
        Self::finish_dispute_resolved(
            &env,
            &mut engagement,
            &engagement_id,
            milestone_index,
            &acceptor,
        );

        engagement.last_activity_ledger = env.ledger().sequence();
        env.storage()
            .persistent()
            .set(&DataKey::Engagement(engagement_id.clone()), &engagement);
        Self::bump_engagement_ttl(&env, &engagement_id);
    }

    /// Return the pending settlement proposal for a disputed milestone, or
    /// `None` if there is none or the dispute it was made for is over.
    pub fn get_pending_dispute_settlement(
        env: Env,
        engagement_id: String,
        milestone_index: u32,
    ) -> Option<DisputeSettlementProposal> {
        let proposal: DisputeSettlementProposal =
            env.storage()
                .persistent()
                .get(&DataKey2::DisputeSettlementProposal(
                    engagement_id.clone(),
                    milestone_index,
                ))?;
        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        let disputed = engagement
            .milestones
            .get(milestone_index)
            .is_some_and(|m| m.status == MilestoneStatus::Disputed);
        let cycle = Self::get_dispute_cycles(env.clone(), engagement_id.clone(), milestone_index);
        if !disputed || proposal.dispute_cycle != cycle {
            return None;
        }
        let (mediator, mediation_ledgers) = Self::mediation_config(&env, &engagement_id);
        if mediator.as_ref() == Some(&proposal.proposer) {
            let raised_at: u32 = env.storage().persistent().get(&DataKey::DisputeRaisedAt(
                engagement_id.clone(),
                milestone_index,
            ))?;
            if mediation_ledgers == 0
                || env.ledger().sequence() >= raised_at.saturating_add(mediation_ledgers)
            {
                return None;
            }
        }
        Some(proposal)
    }

    /// Panics unless the milestone is `Disputed` and the dispute has not been
    /// escalated to the super arbiter (issue #564).
    fn assert_dispute_settleable(
        env: &Env,
        engagement: &Engagement,
        engagement_id: &String,
        milestone_index: u32,
    ) {
        let milestone = Self::get_milestone_or_panic(engagement, milestone_index);
        if milestone.status != MilestoneStatus::Disputed {
            panic!("milestone is not in disputed status");
        }
        if Self::is_dispute_escalated(env.clone(), engagement_id.clone(), milestone_index) {
            panic!("DisputeEscalated");
        }
    }

    // ----------------------------------------------------------
    // SPLIT-VOTE DISPUTE RESOLUTION (issue #462)
    // ----------------------------------------------------------

    /// Admin enables or disables percentage-split dispute voting for an
    /// engagement. Disabled by default, so binary `cast_arbiter_vote` is the
    /// only way to decide a dispute unless this is turned on.
    pub fn set_split_voting_enabled(
        env: Env,
        admin: Address,
        engagement_id: String,
        enabled: bool,
    ) {
        Self::assert_admin(&env, &admin);
        Self::get_engagement_internal(&env, &engagement_id);
        let key = DataKey2::SplitVotingEnabled(engagement_id.clone());
        if enabled {
            env.storage().persistent().set(&key, &true);
            env.storage()
                .persistent()
                .extend_ttl(&key, 100_000, 6_300_000);
        } else {
            env.storage().persistent().remove(&key);
        }
        env.events().publish(
            (Symbol::new(&env, "split_voting_set"), engagement_id),
            enabled,
        );
    }

    /// Whether split dispute voting is enabled for an engagement.
    pub fn is_split_voting_enabled(env: Env, engagement_id: String) -> bool {
        env.storage()
            .persistent()
            .get(&DataKey2::SplitVotingEnabled(engagement_id))
            .unwrap_or(false)
    }

    /// An arbiter (or their vote delegate, issue #463) votes for the
    /// percentage (0-100) of a disputed milestone's share that should be paid
    /// to the recruiter — an alternative to the binary `cast_arbiter_vote`.
    ///
    /// Once the cumulative weight of split voters reaches `quorum`, the
    /// dispute resolves at the **lower weighted median** of the submitted
    /// percentages: sort the votes ascending and take the first percentage at
    /// which the cumulative voter weight reaches at least half the total
    /// weight cast. Unweighted, that is the middle vote for an odd count and
    /// the lower of the two middle votes for an even count (e.g. votes of 30
    /// and 70 settle at 30).
    ///
    /// On resolution, `share * split / 100` (where `share = total_amount *
    /// payment_percent / 100`) is paid out exactly like an approved dispute —
    /// platform fee, arbiter fee to the arbiter whose vote reached quorum, net
    /// to the recruiter(s). The remainder is not released: it stays in escrow,
    /// is included in any cancel/expiry refund, and is refunded to the company
    /// when the engagement completes. The milestone moves to `Resolved`.
    ///
    /// # Panics
    /// - `"SplitVotingDisabled"` — split voting is not enabled for this engagement.
    /// - `"InvalidSplitPercent"` — `split_percent` is greater than 100.
    /// - `"engagement is not active"` / `"milestone is not in disputed status"`.
    /// - `"unauthorized"` — caller is neither an arbiter nor an arbiter's delegate.
    /// - `"MixedVoteModes"` — binary votes have already been cast on this dispute.
    /// - `"duplicate vote"` — this arbiter slot has already voted.
    ///
    /// # Events
    /// - `("arbiter_split_voted", engagement_id)` with `(milestone_index, split_percent)`.
    /// - On resolution, `("dispute_split_resolved", engagement_id)` with
    ///   `(milestone_index, split_percent, released, withheld)`, followed by the
    ///   usual `dispute_resolved` / status-change events.
    pub fn cast_arbiter_split_vote(
        env: Env,
        arbiter: Address,
        engagement_id: String,
        milestone_index: u32,
        split_percent: u32,
    ) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        Self::assert_milestone_not_on_hold(&env, &engagement_id, milestone_index);
        arbiter.require_auth();
        // Issue #656: split voting is explicitly not supported in
        // commit-reveal mode; binary weighted votes are supported.
        if Self::commit_reveal_enabled(&env) {
            panic!("CommitRevealSplitUnsupported");
        }

        if !Self::is_split_voting_enabled(env.clone(), engagement_id.clone()) {
            panic!("SplitVotingDisabled");
        }
        if split_percent > 100 {
            panic!("InvalidSplitPercent");
        }

        let mut engagement = Self::get_engagement_internal(&env, &engagement_id);

        if engagement.status != EngagementStatus::Active {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }

        let caller = arbiter;
        let (arbiter, slot_index) =
            Self::resolve_voting_arbiter(&env, &engagement, &engagement_id, &caller);

        let milestone = Self::get_milestone_or_panic(&engagement, milestone_index);

        if milestone.status != MilestoneStatus::Disputed {
            panic!("milestone is not in disputed status");
        }
        Self::assert_evidence_window_closed(&env, &engagement_id, milestone_index);

        if Self::is_arbiter_recused(&env, &engagement_id, milestone_index, &arbiter) {
            panic!("ArbiterRecused");
        }

        if env.storage().persistent().has(&DataKey::ArbiterVotes(
            engagement_id.clone(),
            milestone_index,
        )) {
            panic!("MixedVoteModes");
        }

        let split_key = DataKey2::ArbiterSplitVotes(engagement_id.clone(), milestone_index);
        let mut record: ArbiterSplitVoteRecord = env
            .storage()
            .persistent()
            .get(&split_key)
            .unwrap_or(ArbiterSplitVoteRecord {
                voters: Vec::new(&env),
                splits: Vec::new(&env),
                cast_weight: 0,
            });

        for i in 0..record.voters.len() {
            if record.voters.get(i).unwrap() == arbiter {
                panic!("duplicate vote");
            }
        }

        record.voters.push_back(arbiter.clone());
        record.splits.push_back(split_percent);
        record.cast_weight += Self::arbiter_weight(&engagement, slot_index);

        env.events().publish(
            (
                Symbol::new(&env, "arbiter_split_voted"),
                engagement_id.clone(),
            ),
            (milestone_index, split_percent),
        );
        if caller != arbiter {
            env.events().publish(
                (
                    Symbol::new(&env, "arbiter_vote_delegated"),
                    engagement_id.clone(),
                ),
                (milestone_index, arbiter.clone(), caller.clone()),
            );
        }

        if record.cast_weight >= engagement.quorum {
            Self::resolve_split_dispute(
                &env,
                &mut engagement,
                &engagement_id,
                milestone_index,
                &record,
                Some(&arbiter),
                &caller,
            );
        } else {
            env.storage().persistent().set(&split_key, &record);
            env.storage()
                .persistent()
                .extend_ttl(&split_key, 100_000, 6_300_000);
        }

        engagement.last_activity_ledger = env.ledger().sequence();
        env.storage()
            .persistent()
            .set(&DataKey::Engagement(engagement_id.clone()), &engagement);
        Self::bump_engagement_ttl(&env, &engagement_id);
    }

    /// Settle a split-voted dispute at the weighted median of `record`: pay
    /// out that percentage of the milestone's share (arbiter fee to
    /// `fee_arbiter`, if any), withhold the rest, and resolve the milestone.
    /// The caller persists `engagement`.
    pub(crate) fn resolve_split_dispute(
        env: &Env,
        engagement: &mut Engagement,
        engagement_id: &String,
        milestone_index: u32,
        record: &ArbiterSplitVoteRecord,
        fee_arbiter: Option<&Address>,
        actor: &Address,
    ) {
        let settled = Self::weighted_median_split(engagement, record);
        let share = Self::milestone_gross_amount(env, engagement, milestone_index);
        let released = (share * settled as i128) / 100;
        let withheld = share - released;

        Self::release_dispute_payout(
            env,
            engagement,
            engagement_id,
            milestone_index,
            released,
            fee_arbiter,
            Some(Self::matching_split_voters(
                record,
                settled,
                Self::get_arbiter_split_fee_tolerance(env.clone()),
                env,
            )),
            record.voters.len(),
            settled >= 50,
            None,
        );
        if withheld > 0 {
            let withheld_key = DataKey2::SplitWithheld(engagement_id.clone());
            let prior: i128 = env.storage().persistent().get(&withheld_key).unwrap_or(0);
            env.storage()
                .persistent()
                .set(&withheld_key, &(prior + withheld));
            env.storage()
                .persistent()
                .extend_ttl(&withheld_key, 100_000, 6_300_000);
        }
        env.events().publish(
            (
                Symbol::new(env, "dispute_split_resolved"),
                engagement_id.clone(),
            ),
            (milestone_index, settled, released, withheld),
        );
        // Issue #581: a majority-recruiter median counts as a recruiter win.
        Self::record_dispute_outcome(env, engagement, settled >= 50);
        Self::finish_dispute_resolved(env, engagement, engagement_id, milestone_index, actor);
    }

    /// Lower weighted median of the submitted split percentages — see
    /// `cast_arbiter_split_vote` for the exact definition.
    pub(crate) fn weighted_median_split(
        engagement: &Engagement,
        record: &ArbiterSplitVoteRecord,
    ) -> u32 {
        let n = record.voters.len();
        let weight_of = |i: u32| -> u64 {
            let voter = record.voters.get(i).unwrap();
            let slot = (0..engagement.arbiters.len())
                .find(|&j| engagement.arbiters.get(j).unwrap() == voter)
                .unwrap_or_else(|| panic!("{}", ERR_UNAUTHORIZED));
            Self::arbiter_weight(engagement, slot) as u64
        };
        let total: u64 = (0..n).map(weight_of).sum();

        // The answer is the smallest submitted percentage whose at-or-below
        // cumulative weight reaches half the total. n is the arbiter count,
        // so the quadratic scan is cheap and avoids a sort buffer.
        let mut best: Option<u32> = None;
        for i in 0..n {
            let candidate = record.splits.get(i).unwrap();
            if best.is_some_and(|b| candidate >= b) {
                continue;
            }
            let at_or_below: u64 = (0..n)
                .filter(|&j| record.splits.get(j).unwrap() <= candidate)
                .map(weight_of)
                .sum();
            if at_or_below * 2 >= total {
                best = Some(candidate);
            }
        }
        best.unwrap()
    }

    fn matching_split_voters(
        record: &ArbiterSplitVoteRecord,
        settled: u32,
        tolerance: u32,
        env: &Env,
    ) -> Vec<Address> {
        let mut matching = Vec::new(env);
        for i in 0..record.voters.len() {
            if record.splits.get(i).unwrap().abs_diff(settled) <= tolerance {
                matching.push_back(record.voters.get(i).unwrap());
            }
        }
        matching
    }

    /// Individual split percentages submitted so far on a disputed milestone,
    /// in submission order, before aggregation (issue #462). Empty once the
    /// dispute resolves or if no split votes have been cast.
    pub fn get_dispute_split_votes(
        env: Env,
        engagement_id: String,
        milestone_index: u32,
    ) -> Vec<u32> {
        env.storage()
            .persistent()
            .get::<DataKey2, ArbiterSplitVoteRecord>(&DataKey2::ArbiterSplitVotes(
                engagement_id,
                milestone_index,
            ))
            .map(|record| record.splits)
            .unwrap_or_else(|| Vec::new(&env))
    }

    // ----------------------------------------------------------
    // ARBITER VOTE DELEGATION (issue #463)
    // ----------------------------------------------------------

    /// An arbiter authorizes `delegate` to cast votes (binary or split) on
    /// their behalf for this engagement only, or revokes delegation with
    /// `None`. Delegated votes count against the arbiter's own slot, so they
    /// share its weight and duplicate-vote protection. Delegation is cleared
    /// when the slot changes hands via `claim_arbiter`.
    ///
    /// # Panics
    /// - `"engagement is in a terminal state"` — engagement is completed, cancelled, or expired.
    /// - `"unauthorized"` — `arbiter` is not an arbiter on this engagement.
    /// - `"InvalidDelegate"` — `delegate` is the arbiter, another arbiter, the
    ///   company, or the recruiter on this engagement.
    /// - `"DelegateAlreadyAssigned"` — `delegate` already acts for another
    ///   arbiter on this engagement (a delegate must map to exactly one slot).
    ///
    /// # Events
    /// Emits `("arbiter_delegate_set", engagement_id)` with `(arbiter, delegate)`.
    pub fn set_arbiter_vote_delegate(
        env: Env,
        arbiter: Address,
        engagement_id: String,
        delegate: Option<Address>,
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

        let key = DataKey2::ArbiterVoteDelegate(engagement_id.clone(), arbiter.clone());
        match &delegate {
            Some(d) => {
                let is_party = *d == engagement.company
                    || *d == engagement.recruiter
                    || (0..engagement.arbiters.len())
                        .any(|i| engagement.arbiters.get(i).unwrap() == *d);
                if is_party {
                    panic!("InvalidDelegate");
                }
                for i in 0..engagement.arbiters.len() {
                    let other = engagement.arbiters.get(i).unwrap();
                    if other == arbiter {
                        continue;
                    }
                    let existing: Option<Address> = env
                        .storage()
                        .persistent()
                        .get(&DataKey2::ArbiterVoteDelegate(engagement_id.clone(), other));
                    if existing.as_ref() == Some(d) {
                        panic!("DelegateAlreadyAssigned");
                    }
                }
                env.storage().persistent().set(&key, d);
                env.storage()
                    .persistent()
                    .extend_ttl(&key, 100_000, 6_300_000);
            }
            None => env.storage().persistent().remove(&key),
        }

        env.events().publish(
            (Symbol::new(&env, "arbiter_delegate_set"), engagement_id),
            (arbiter, delegate),
        );
    }

    /// The vote delegate currently set by `arbiter` on this engagement, if any.
    pub fn get_arbiter_vote_delegate(
        env: Env,
        engagement_id: String,
        arbiter: Address,
    ) -> Option<Address> {
        env.storage()
            .persistent()
            .get(&DataKey2::ArbiterVoteDelegate(engagement_id, arbiter))
    }

    // ----------------------------------------------------------
    // DISPUTE AUTO-ESCALATION TO SUPER ARBITER (issue #246)
    // ----------------------------------------------------------

    /// Admin sets (or replaces) the super-arbiter address used to break ties
    /// on escalated disputes.
    pub fn set_super_arbiter(env: Env, admin: Address, super_arbiter: Address) {
        Self::assert_admin(&env, &admin);
        env.storage()
            .instance()
            .remove(&DataKey2::SuperArbiterPanel);
        env.storage()
            .instance()
            .set(&DataKey::SuperArbiter, &super_arbiter);
        env.events()
            .publish((Symbol::new(&env, "super_arbiter_set"),), super_arbiter);
    }

    /// Return the currently configured super-arbiter address, if any.
    pub fn get_super_arbiter(env: Env) -> Option<Address> {
        env.storage().instance().get(&DataKey::SuperArbiter)
    }

    /// Admin configures an M-of-N super arbiter panel (issue #483). Clears
    /// any single address set via `set_super_arbiter`, and vice versa.
    ///
    /// # Panics
    /// - `"InvalidSuperArbiterPanel"` — `members` is empty, contains
    ///   duplicates, or `quorum` is 0 or exceeds the member count.
    pub fn set_super_arbiter_panel(env: Env, admin: Address, members: Vec<Address>, quorum: u32) {
        Self::assert_admin(&env, &admin);
        if members.is_empty() || quorum == 0 || quorum > members.len() {
            panic!("InvalidSuperArbiterPanel");
        }
        for i in 0..members.len() {
            if members.first_index_of(members.get(i).unwrap()) != Some(i) {
                panic!("InvalidSuperArbiterPanel");
            }
        }
        env.storage().instance().remove(&DataKey::SuperArbiter);
        env.storage()
            .instance()
            .set(&DataKey2::SuperArbiterPanel, &(members.clone(), quorum));
        env.events().publish(
            (Symbol::new(&env, "super_arbiter_panel_set"),),
            (members, quorum),
        );
    }

    /// Return the configured super arbiter panel `(members, quorum)`, if any.
    pub fn get_super_arbiter_panel(env: Env) -> Option<(Vec<Address>, u32)> {
        env.storage().instance().get(&DataKey2::SuperArbiterPanel)
    }

    /// Admin sets the maximum number of disputes that may be raised on a
    /// single milestone (issue #481). `0` restores unlimited cycles.
    pub fn set_max_dispute_cycles(env: Env, admin: Address, count: u32) {
        Self::assert_admin(&env, &admin);
        let key = DataKey::Config(ConfigKey::MaxDisputeCycles);
        if count == 0 {
            env.storage().instance().remove(&key);
        } else {
            env.storage().instance().set(&key, &count);
        }
        env.events()
            .publish((Symbol::new(&env, "max_dispute_cycles_set"),), count);
    }

    /// Maximum disputes per milestone; `u32::MAX` when unlimited (issue #481).
    pub fn get_max_dispute_cycles(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::MaxDisputeCycles))
            .unwrap_or(u32::MAX)
    }

    /// Number of disputes raised so far on a milestone (issue #481).
    pub fn get_dispute_cycles(env: Env, engagement_id: String, milestone_index: u32) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey2::DisputeCycles(engagement_id, milestone_index))
            .unwrap_or(0)
    }

    /// Return whether a disputed milestone has been auto-escalated to the
    /// super arbiter.
    pub fn is_dispute_escalated(env: Env, engagement_id: String, milestone_index: u32) -> bool {
        env.storage()
            .persistent()
            .get(&DataKey::EscalatedDispute(engagement_id, milestone_index))
            .unwrap_or(false)
    }

    /// Permissionlessly escalate a disputed milestone to the configured
    /// super arbiter once arbiter votes remain split (neither quorum nor the
    /// rejection threshold reached) past the dispute window, measured from
    /// when the dispute was raised. Mirrors the permissionless shape of
    /// `unlock_milestone` — anyone can trigger it once the condition holds.
    ///
    /// # Panics
    /// - `"engagement is not active"` — engagement status is not `Active`.
    /// - `"milestone is not in disputed status"` — the milestone isn't `Disputed`.
    /// - `"DisputeWindowNotElapsed"` — the dispute window has not yet elapsed
    ///   since the dispute was raised. Not raised once `enforce_vote_deadline`
    ///   has run on the dispute (issue #560).
    /// - `"dispute already resolvable without escalation"` — votes already
    ///   satisfy the quorum or rejection threshold; call `cast_arbiter_vote`
    ///   (any further vote) to resolve normally instead.
    /// - `"no super arbiter configured"` — the admin has not set a super arbiter.
    pub fn escalate_dispute(env: Env, engagement_id: String, milestone_index: u32) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        Self::assert_milestone_not_on_hold(&env, &engagement_id, milestone_index);

        let engagement = Self::get_engagement_internal(&env, &engagement_id);

        if engagement.status != EngagementStatus::Active {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }

        let milestone = Self::get_milestone_or_panic(&engagement, milestone_index);

        if milestone.status != MilestoneStatus::Disputed {
            panic!("milestone is not in disputed status");
        }

        let raised_at: u32 = env
            .storage()
            .persistent()
            .get(&DataKey::DisputeRaisedAt(
                engagement_id.clone(),
                milestone_index,
            ))
            .unwrap_or_else(|| panic!("no dispute in progress"));

        let dispute_window = Self::engagement_dispute_window_internal(&env, &engagement_id);

        let current_ledger = env.ledger().sequence();
        // Issue #481: a milestone at its dispute-cycle cap can be escalated
        // immediately instead of waiting out the dispute window.
        let cycles: u32 = env
            .storage()
            .persistent()
            .get(&DataKey2::DisputeCycles(
                engagement_id.clone(),
                milestone_index,
            ))
            .unwrap_or(0);
        let cap_reached = cycles >= Self::get_max_dispute_cycles(env.clone());
        // Issue #560: once `enforce_vote_deadline` has left the dispute
        // undecided, it can be escalated without waiting out the window.
        let deadline_enforced = env
            .storage()
            .persistent()
            .has(&DataKey2::VoteDeadlineEnforced(
                engagement_id.clone(),
                milestone_index,
            ));
        Self::assert_mediation_period_elapsed(&env, &engagement_id, milestone_index);
        // The voting window starts after both the evidence window and any
        // configured mediation period.
        let (_, mediation_ledgers) = Self::mediation_config(&env, &engagement_id);
        let voting_opens_at = raised_at
            .saturating_add(Self::evidence_window_internal(&env))
            .max(raised_at.saturating_add(mediation_ledgers));
        if !cap_reached
            && !deadline_enforced
            && current_ledger <= voting_opens_at.saturating_add(dispute_window)
        {
            panic!("DisputeWindowNotElapsed");
        }

        let vote_key = DataKey::ArbiterVotes(engagement_id.clone(), milestone_index);
        let record: ArbiterVoteRecord = env
            .storage()
            .persistent()
            .get(&vote_key)
            .unwrap_or_else(|| Self::empty_vote_record(&env));

        let total_weight = Self::total_arbiter_weight(&engagement);
        let quorum = engagement.quorum;
        if record.approve_weight >= quorum || record.reject_weight > total_weight - quorum {
            panic!("dispute already resolvable without escalation");
        }

        // Issue #483: with a panel configured, the event carries the contract
        // address in place of a single super arbiter.
        let super_arbiter: Address = match env.storage().instance().get(&DataKey::SuperArbiter) {
            Some(addr) => addr,
            None if env.storage().instance().has(&DataKey2::SuperArbiterPanel) => {
                env.current_contract_address()
            }
            None => panic!("no super arbiter configured"),
        };

        env.storage().persistent().set(
            &DataKey::EscalatedDispute(engagement_id.clone(), milestone_index),
            &true,
        );
        // Issue #772: escalated votes are scored against the majority that
        // stood now, so later votes cannot move the reference. A tie has none.
        if record.approve_weight != record.reject_weight {
            let majority_key = DataKey3::EscalatedMajority(engagement_id.clone(), milestone_index);
            env.storage()
                .persistent()
                .set(&majority_key, &(record.approve_weight > record.reject_weight));
            env.storage()
                .persistent()
                .extend_ttl(&majority_key, 100_000, 6_300_000);
        }
        // Issue #581: count the escalation against every party.
        Self::record_dispute_escalation(&env, &engagement);
        env.storage().persistent().extend_ttl(
            &DataKey::EscalatedDispute(engagement_id.clone(), milestone_index),
            100_000,
            6_300_000,
        );

        // Issue #318: record the escalation ledger so `resolve_escalation_timeout`
        // can measure the super-arbiter response deadline from this point.
        env.storage().persistent().set(
            &DataKey::EscalatedAt(engagement_id.clone(), milestone_index),
            &current_ledger,
        );
        env.storage().persistent().extend_ttl(
            &DataKey::EscalatedAt(engagement_id.clone(), milestone_index),
            100_000,
            6_300_000,
        );

        env.events().publish(
            (
                Symbol::new(&env, "dispute_escalated"),
                engagement_id.clone(),
            ),
            (milestone_index, super_arbiter),
        );
    }

    /// The configured super arbiter casts a tie-breaking resolution on an
    /// escalated dispute. `approve` mirrors `cast_arbiter_vote`'s semantics:
    /// `true` releases payment to the recruiter (milestone → `Resolved`);
    /// `false` clears the proof and returns the milestone to `Pending`.
    ///
    /// # Panics
    /// - `"unauthorized"` — caller is not the configured super arbiter.
    /// - `"engagement is not active"` — engagement status is not `Active`.
    /// - `"milestone is not in disputed status"` — the milestone isn't `Disputed`.
    /// - `"dispute has not been escalated"` — `escalate_dispute` has not been
    ///   called for this milestone yet.
    pub fn super_arbiter_resolve(
        env: Env,
        super_arbiter: Address,
        engagement_id: String,
        milestone_index: u32,
        approve: bool,
    ) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        Self::assert_milestone_not_on_hold(&env, &engagement_id, milestone_index);
        super_arbiter.require_auth();

        let panel: Option<(Vec<Address>, u32)> =
            env.storage().instance().get(&DataKey2::SuperArbiterPanel);
        match &panel {
            Some((members, _)) => {
                if !members.contains(&super_arbiter) {
                    panic!("{}", ERR_UNAUTHORIZED);
                }
            }
            None => {
                let configured: Address = env
                    .storage()
                    .instance()
                    .get(&DataKey::SuperArbiter)
                    .unwrap_or_else(|| panic!("no super arbiter configured"));
                if super_arbiter != configured {
                    panic!("{}", ERR_UNAUTHORIZED);
                }
            }
        }

        let mut engagement = Self::get_engagement_internal(&env, &engagement_id);

        if engagement.status != EngagementStatus::Active {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }

        let mut milestone = Self::get_milestone_or_panic(&engagement, milestone_index);

        if milestone.status != MilestoneStatus::Disputed {
            panic!("milestone is not in disputed status");
        }

        let escalated_key = DataKey::EscalatedDispute(engagement_id.clone(), milestone_index);
        let escalated: bool = env
            .storage()
            .persistent()
            .get(&escalated_key)
            .unwrap_or(false);
        if !escalated {
            panic!("dispute has not been escalated");
        }

        // Issue #483: a panel resolves only once `quorum` members agree.
        let panel_votes_key = DataKey2::SuperArbiterVotes(engagement_id.clone(), milestone_index);
        if let Some((_, quorum)) = panel {
            let (mut approvers, mut rejecters): (Vec<Address>, Vec<Address>) = env
                .storage()
                .persistent()
                .get(&panel_votes_key)
                .unwrap_or((Vec::new(&env), Vec::new(&env)));
            if approvers.contains(&super_arbiter) || rejecters.contains(&super_arbiter) {
                panic!("AlreadyVoted");
            }
            let tally = if approve {
                approvers.push_back(super_arbiter.clone());
                approvers.len()
            } else {
                rejecters.push_back(super_arbiter.clone());
                rejecters.len()
            };
            if tally < quorum {
                env.storage()
                    .persistent()
                    .set(&panel_votes_key, &(approvers, rejecters));
                env.events().publish(
                    (Symbol::new(&env, "super_arbiter_vote"), engagement_id),
                    (milestone_index, super_arbiter, approve),
                );
                return;
            }
        }
        env.storage().persistent().remove(&panel_votes_key);

        // Issue #317: this call always concludes an escalated dispute (either
        // branch below), so it always counts toward the resolution total.
        Self::increment_super_arbiter_resolution_count(&env);

        let vote_key = DataKey::ArbiterVotes(engagement_id.clone(), milestone_index);
        let escalated_at_key = DataKey::EscalatedAt(engagement_id.clone(), milestone_index);
        let panel_record: ArbiterVoteRecord = env
            .storage()
            .persistent()
            .get(&vote_key)
            .unwrap_or_else(|| Self::empty_vote_record(&env));
        Self::score_panel_votes(&env, &engagement_id, milestone_index, &panel_record, approve);
        env.storage()
            .persistent()
            .remove(&DataKey2::ArbiterSplitVotes(
                engagement_id.clone(),
                milestone_index,
            ));

        if approve {
            let payment = Self::milestone_gross_amount(&env, &engagement, milestone_index);
            engagement.released_amount += payment;
            // Issue #578: dispute payout releases escrow.
            Self::adjust_escrow(&env, &engagement_id, &engagement.token, -payment);

            let effective_bps = Self::payout_fee_bps(&env, &engagement_id, &engagement);
            let platform_fee_amount =
                Self::platform_fee_amount(&env, &engagement_id, payment, effective_bps);
            let after_platform_fee = payment - platform_fee_amount;

            let arbiter_fee_bps: u32 = env
                .storage()
                .instance()
                .get(&DataKey::Config(ConfigKey::ArbiterFee))
                .unwrap_or(0u32);
            let arbiter_fee_amount = (after_platform_fee * arbiter_fee_bps as i128) / 10_000;
            let net_payment = after_platform_fee - arbiter_fee_amount;

            let token_client = token::Client::new(&env, &engagement.token);
            if platform_fee_amount > 0 {
                Self::collect_platform_fee(
                    &env,
                    &engagement,
                    &engagement_id,
                    milestone_index,
                    platform_fee_amount,
                );
            }
            if arbiter_fee_amount > 0 {
                token_client.transfer(
                    &env.current_contract_address(),
                    &super_arbiter,
                    &arbiter_fee_amount,
                );
            }
            Self::distribute_recruiter_payout(&env, &engagement, net_payment, &token_client, false);

            let old_status = milestone.status.clone();
            milestone.status = MilestoneStatus::Resolved;
            engagement.milestones.set(milestone_index, milestone);
            Self::bond_clear_rejection(&env, &engagement_id, milestone_index);

            let all_done = (0..engagement.milestones.len()).all(|i| {
                let s = engagement.milestones.get(i).unwrap().status;
                s == MilestoneStatus::Confirmed || s == MilestoneStatus::Resolved
            });
            let old_engagement_status = engagement.status.clone();
            if all_done {
                engagement.status = EngagementStatus::Completed;
                Self::sweep_dust_on_completion(&env, &mut engagement);
                Self::settle_bonds(&env, &engagement);
                Self::refund_no_show_forfeit(&env, &engagement_id, &engagement);
                Self::decrement_company_active_count(&env, &engagement.company);
                Self::refund_split_withheld(&env, &engagement_id, &mut engagement);
            }

            env.storage().persistent().remove(&vote_key);
            env.storage().persistent().remove(&DataKey::DisputeReason(
                engagement_id.clone(),
                milestone_index,
            ));
            env.storage().persistent().remove(&DataKey::DisputeRaisedAt(
                engagement_id.clone(),
                milestone_index,
            ));
            env.storage().persistent().remove(&escalated_key);
            env.storage().persistent().remove(&escalated_at_key);

            env.events().publish(
                (Symbol::new(&env, "dispute_resolved"), engagement_id.clone()),
                (milestone_index, true),
            );
            env.events().publish(
                (
                    Symbol::new(&env, "dispute_escalation_resolved"),
                    engagement_id.clone(),
                ),
                (milestone_index, super_arbiter.clone(), true),
            );
            // Issue #581: super arbiter approved — recruiter side wins.
            Self::record_dispute_outcome(&env, &engagement, true);
            Self::emit_milestone_status_changed(
                &env,
                &engagement_id,
                milestone_index,
                old_status,
                MilestoneStatus::Resolved,
            );
            Self::emit_engagement_status_changed(
                &env,
                &engagement_id,
                old_engagement_status,
                engagement.status.clone(),
                Some(super_arbiter.clone()),
            );
        } else {
            let old_status = milestone.status.clone();
            milestone.status = MilestoneStatus::Pending;
            milestone.proof_hash = String::from_str(&env, "");
            milestone.proof_submitted_at = 0;
            // Issue #465: a rejected proof reopens the milestone, so the
            // recruiter's no-show clock restarts from here.
            if matches!(milestone.kind, MilestoneKind::Placement | MilestoneKind::Shortlist(_)) {
                Self::mark_milestone_pending_since(&env, &engagement_id, milestone_index);
            }
            engagement.milestones.set(milestone_index, milestone);
            Self::bond_record_rejection(&env, &engagement_id, milestone_index);

            env.storage().persistent().remove(&vote_key);
            env.storage().persistent().remove(&DataKey::LastProofAt(
                engagement_id.clone(),
                milestone_index,
            ));
            env.storage().persistent().remove(&DataKey::DisputeReason(
                engagement_id.clone(),
                milestone_index,
            ));
            env.storage().persistent().remove(&DataKey::DisputeRaisedAt(
                engagement_id.clone(),
                milestone_index,
            ));
            env.storage().persistent().remove(&escalated_key);
            env.storage().persistent().remove(&escalated_at_key);

            env.events().publish(
                (Symbol::new(&env, "dispute_resolved"), engagement_id.clone()),
                (milestone_index, false),
            );
            env.events().publish(
                (
                    Symbol::new(&env, "dispute_escalation_resolved"),
                    engagement_id.clone(),
                ),
                (milestone_index, super_arbiter.clone(), false),
            );
            // Issue #581: super arbiter rejected — company wins.
            Self::record_dispute_outcome(&env, &engagement, false);
            Self::emit_milestone_status_changed(
                &env,
                &engagement_id,
                milestone_index,
                old_status,
                MilestoneStatus::Pending,
            );
        }

        engagement.last_activity_ledger = env.ledger().sequence();
        env.storage()
            .persistent()
            .set(&DataKey::Engagement(engagement_id.clone()), &engagement);
        Self::bump_engagement_ttl(&env, &engagement_id);
    }

    /// Admin sets how many ledgers the super-arbiter has to resolve an
    /// escalated dispute (via `super_arbiter_resolve`) before
    /// `resolve_escalation_timeout` can be called to auto-favor the recruiter
    /// (issue #318). Must be at least 1.
    pub fn set_super_arbiter_deadline(env: Env, admin: Address, ledgers: u32) {
        Self::assert_admin(&env, &admin);
        if ledgers == 0 {
            panic!("InvalidSuperArbiterResponseWindow");
        }
        env.storage().instance().set(
            &DataKey::Config(ConfigKey::SuperArbiterResponseWindow),
            &ledgers,
        );
        env.events()
            .publish((Symbol::new(&env, "super_arbiter_deadline_set"),), ledgers);
    }

    /// Return the currently configured super-arbiter response window in
    /// ledgers (default `DEFAULT_SUPER_ARBITER_RESPONSE_WINDOW_LEDGERS`).
    pub fn get_super_arbiter_deadline(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::SuperArbiterResponseWindow))
            .unwrap_or(DEFAULT_SUPER_ARBITER_RESPONSE_WINDOW_LEDGERS)
    }

    /// Permissionlessly conclude an escalated dispute in the recruiter's
    /// favor once the super arbiter has failed to call `super_arbiter_resolve`
    /// within the configured response window (issue #318). Mirrors the
    /// `approve = true` outcome of `super_arbiter_resolve`, except no arbiter
    /// fee is deducted — the super arbiter did not act, so it earns no fee.
    ///
    /// # Panics
    /// - `"engagement is not active"` — engagement status is not `Active`.
    /// - `"milestone is not in disputed status"` — the milestone isn't `Disputed`.
    /// - `"dispute has not been escalated"` — `escalate_dispute` has not been
    ///   called for this milestone yet.
    /// - `"SuperArbiterResponseWindowNotElapsed"` — the super arbiter still
    ///   has time left to resolve the dispute.
    pub fn resolve_escalation_timeout(env: Env, engagement_id: String, milestone_index: u32) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        Self::assert_milestone_not_on_hold(&env, &engagement_id, milestone_index);

        let mut engagement = Self::get_engagement_internal(&env, &engagement_id);

        if engagement.status != EngagementStatus::Active {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }

        let mut milestone = Self::get_milestone_or_panic(&engagement, milestone_index);

        if milestone.status != MilestoneStatus::Disputed {
            panic!("milestone is not in disputed status");
        }

        let escalated_key = DataKey::EscalatedDispute(engagement_id.clone(), milestone_index);
        let escalated: bool = env
            .storage()
            .persistent()
            .get(&escalated_key)
            .unwrap_or(false);
        if !escalated {
            panic!("dispute has not been escalated");
        }

        let escalated_at_key = DataKey::EscalatedAt(engagement_id.clone(), milestone_index);
        let escalated_at: u32 = env
            .storage()
            .persistent()
            .get(&escalated_at_key)
            .unwrap_or_else(|| panic!("no escalation timestamp recorded"));

        let response_window = Self::get_super_arbiter_deadline(env.clone());
        let current_ledger = env.ledger().sequence();
        if current_ledger <= escalated_at + response_window {
            panic!("SuperArbiterResponseWindowNotElapsed");
        }

        Self::increment_super_arbiter_resolution_count(&env);

        let vote_key = DataKey::ArbiterVotes(engagement_id.clone(), milestone_index);
        let panel_record: ArbiterVoteRecord = env
            .storage()
            .persistent()
            .get(&vote_key)
            .unwrap_or_else(|| Self::empty_vote_record(&env));
        // Issue #772: the timeout's recruiter win is scored against the
        // majority that stood at escalation, not against the timeout itself.
        Self::score_panel_votes(&env, &engagement_id, milestone_index, &panel_record, true);
        env.storage()
            .persistent()
            .remove(&DataKey2::ArbiterSplitVotes(
                engagement_id.clone(),
                milestone_index,
            ));
        // Issue #483: an insufficient panel tally is discarded on timeout.
        env.storage()
            .persistent()
            .remove(&DataKey2::SuperArbiterVotes(
                engagement_id.clone(),
                milestone_index,
            ));

        let payment = Self::milestone_gross_amount(&env, &engagement, milestone_index);
        engagement.released_amount += payment;
        // Issue #578: dispute payout releases escrow.
        Self::adjust_escrow(&env, &engagement_id, &engagement.token, -payment);

        let effective_bps = Self::payout_fee_bps(&env, &engagement_id, &engagement);
        let platform_fee_amount =
            Self::platform_fee_amount(&env, &engagement_id, payment, effective_bps);
        let net_payment = payment - platform_fee_amount;

        let token_client = token::Client::new(&env, &engagement.token);
        if platform_fee_amount > 0 {
            Self::collect_platform_fee(
                &env,
                &engagement,
                &engagement_id,
                milestone_index,
                platform_fee_amount,
            );
        }
        Self::distribute_recruiter_payout(&env, &engagement, net_payment, &token_client, false);

        let old_status = milestone.status.clone();
        milestone.status = MilestoneStatus::Resolved;
        engagement.milestones.set(milestone_index, milestone);
        Self::bond_clear_rejection(&env, &engagement_id, milestone_index);

        let all_done = (0..engagement.milestones.len()).all(|i| {
            let s = engagement.milestones.get(i).unwrap().status;
            s == MilestoneStatus::Confirmed || s == MilestoneStatus::Resolved
        });
        let old_engagement_status = engagement.status.clone();
        if all_done {
            engagement.status = EngagementStatus::Completed;
            Self::sweep_dust_on_completion(&env, &mut engagement);
            Self::settle_bonds(&env, &engagement);
            Self::refund_no_show_forfeit(&env, &engagement_id, &engagement);
            Self::decrement_company_active_count(&env, &engagement.company);
            Self::refund_split_withheld(&env, &engagement_id, &mut engagement);
        }

        env.storage().persistent().remove(&vote_key);
        env.storage().persistent().remove(&DataKey::DisputeReason(
            engagement_id.clone(),
            milestone_index,
        ));
        env.storage().persistent().remove(&DataKey::DisputeRaisedAt(
            engagement_id.clone(),
            milestone_index,
        ));
        env.storage().persistent().remove(&escalated_key);
        env.storage().persistent().remove(&escalated_at_key);

        env.events().publish(
            (Symbol::new(&env, "dispute_resolved"), engagement_id.clone()),
            (milestone_index, true),
        );
        env.events().publish(
            (
                Symbol::new(&env, "super_arbiter_timeout_resolved"),
                engagement_id.clone(),
            ),
            milestone_index,
        );
        // Issue #581: timeout auto-favors the recruiter.
        Self::record_dispute_outcome(&env, &engagement, true);
        Self::emit_milestone_status_changed(
            &env,
            &engagement_id,
            milestone_index,
            old_status,
            MilestoneStatus::Resolved,
        );
        Self::emit_engagement_status_changed(
            &env,
            &engagement_id,
            old_engagement_status,
            engagement.status.clone(),
            None,
        );

        engagement.last_activity_ledger = env.ledger().sequence();
        env.storage()
            .persistent()
            .set(&DataKey::Engagement(engagement_id.clone()), &engagement);
        Self::bump_engagement_ttl(&env, &engagement_id);
    }

    /// Increment the counter of disputes concluded via the super-arbiter
    /// escalation path (issue #317).
    pub(crate) fn increment_super_arbiter_resolution_count(env: &Env) {
        let count: u64 = env
            .storage()
            .instance()
            .get(&DataKey::SuperArbiterResolutionCount)
            .unwrap_or(0u64);
        env.storage()
            .instance()
            .set(&DataKey::SuperArbiterResolutionCount, &(count + 1));
    }

    /// Return the total number of disputes resolved via the super-arbiter
    /// escalation path — counting both an explicit `super_arbiter_resolve`
    /// call and a `resolve_escalation_timeout` auto-resolution (issue #317).
    pub fn get_super_arbiter_resolutions(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey::SuperArbiterResolutionCount)
            .unwrap_or(0u64)
    }

    // ----------------------------------------------------------
    // ISSUE #50 — DISPUTE REASON QUERY
    // ----------------------------------------------------------

    /// Return the stored dispute reason for a milestone, if any.
    pub fn get_dispute_reason(
        env: Env,
        engagement_id: String,
        milestone_index: u32,
    ) -> Option<String> {
        env.storage()
            .persistent()
            .get(&DataKey::DisputeReason(engagement_id, milestone_index))
    }

    // ----------------------------------------------------------
    // ISSUE #363 — DISPUTE EVIDENCE
    // ----------------------------------------------------------

    // ----------------------------------------------------------
    // DISPUTE WINDOW
    // ----------------------------------------------------------

    /// Admin sets the dispute window in ledgers.
    /// Default is 51_840 (~3 days at 5 s/ledger).
    pub fn set_dispute_window(env: Env, admin: Address, ledgers: u32) {
        Self::assert_admin(&env, &admin);
        env.storage()
            .instance()
            .set(&DataKey::Config(ConfigKey::DisputeWindow), &ledgers);
        env.events()
            .publish((Symbol::new(&env, "dispute_window_set"),), ledgers);
    }

    /// Return the current dispute window in ledgers.
    pub fn get_dispute_window(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::DisputeWindow))
            .unwrap_or(DEFAULT_DISPUTE_WINDOW_LEDGERS)
    }

    // ----------------------------------------------------------
    // ISSUE #469 — PER-ENGAGEMENT DISPUTE WINDOW OVERRIDE
    // ----------------------------------------------------------

    /// Either party (or its co-signer) proposes a dispute window, in ledgers,
    /// for this engagement only. The counterparty must accept it within
    /// `DISPUTE_WINDOW_PROPOSAL_TTL_LEDGERS` ledgers or it expires and is
    /// treated as cleared. A new proposal can be made once the previous one
    /// has been accepted, rejected, or has expired.
    ///
    /// # Panics
    /// - `"ContractPaused"` / `"EngagementPaused"` — contract or engagement is paused.
    /// - `"InvalidDisputeWindow"` — `ledgers` is 0.
    /// - `"engagement is not active"` — engagement is not `Active`.
    /// - `"unauthorized"` — caller is neither party nor a party's co-signer.
    /// - `"DisputeWindowProposalPending"` — an unexpired proposal already exists.
    ///
    /// # Events
    /// Emits `("dispute_window_proposed", engagement_id)` with
    /// `(proposer, ledgers, expires_at_ledger)`.
    pub fn propose_dispute_window_override(
        env: Env,
        proposer: Address,
        engagement_id: String,
        ledgers: u32,
    ) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        proposer.require_auth();

        if ledgers == 0 {
            panic!("InvalidDisputeWindow");
        }

        let engagement = Self::get_engagement_internal(&env, &engagement_id);

        if engagement.status != EngagementStatus::Active {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }

        let proposed_by_company = Self::is_authorized_company(&env, &proposer, &engagement.company);
        if !proposed_by_company
            && !Self::is_authorized_recruiter(&env, &proposer, &engagement.recruiter)
        {
            panic!("{}", ERR_UNAUTHORIZED);
        }

        if Self::pending_dispute_window_proposal(&env, &engagement_id).is_some() {
            panic!("DisputeWindowProposalPending");
        }

        let expires_at_ledger = env
            .ledger()
            .sequence()
            .saturating_add(DISPUTE_WINDOW_PROPOSAL_TTL_LEDGERS);
        let key = DataKey2::DisputeWindowProposal(engagement_id.clone());
        env.storage().persistent().set(
            &key,
            &DisputeWindowProposal {
                proposer: proposer.clone(),
                proposed_by_company,
                ledgers,
                expires_at_ledger,
            },
        );
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);

        env.events().publish(
            (Symbol::new(&env, "dispute_window_proposed"), engagement_id),
            (proposer, ledgers, expires_at_ledger),
        );
    }

    /// The counterparty of the proposer (or its co-signer) accepts a pending
    /// dispute window proposal. From then on, dispute-eligibility checks for
    /// this engagement use the agreed window instead of the global default.
    ///
    /// # Panics
    /// - `"ContractPaused"` / `"EngagementPaused"` — contract or engagement is paused.
    /// - `"engagement is not active"` — engagement is not `Active`.
    /// - `"NoPendingDisputeWindowProposal"` — no proposal, or it has expired.
    /// - `"unauthorized"` — caller is not the proposer's counterparty.
    ///
    /// # Events
    /// Emits `("dispute_window_accepted", engagement_id)` with `(acceptor, ledgers)`.
    pub fn accept_dispute_window_override(env: Env, acceptor: Address, engagement_id: String) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        acceptor.require_auth();

        let engagement = Self::get_engagement_internal(&env, &engagement_id);

        if engagement.status != EngagementStatus::Active {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }

        let proposal = Self::pending_dispute_window_proposal(&env, &engagement_id)
            .unwrap_or_else(|| panic!("NoPendingDisputeWindowProposal"));
        Self::assert_dispute_window_counterparty(&env, &acceptor, &engagement, &proposal);

        let override_key = DataKey2::DisputeWindowOverride(engagement_id.clone());
        env.storage()
            .persistent()
            .set(&override_key, &proposal.ledgers);
        env.storage()
            .persistent()
            .extend_ttl(&override_key, 100_000, 6_300_000);
        env.storage()
            .persistent()
            .remove(&DataKey2::DisputeWindowProposal(engagement_id.clone()));

        env.events().publish(
            (Symbol::new(&env, "dispute_window_accepted"), engagement_id),
            (acceptor, proposal.ledgers),
        );
    }

    /// The counterparty of the proposer (or its co-signer) rejects a pending
    /// dispute window proposal, clearing it. Any previously accepted override
    /// stays in effect.
    ///
    /// # Panics
    /// - `"NoPendingDisputeWindowProposal"` — no proposal, or it has expired.
    /// - `"unauthorized"` — caller is not the proposer's counterparty.
    ///
    /// # Events
    /// Emits `("dispute_window_rejected", engagement_id)` with `(acceptor, ledgers)`.
    pub fn reject_dispute_window_override(env: Env, acceptor: Address, engagement_id: String) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        acceptor.require_auth();

        let engagement = Self::get_engagement_internal(&env, &engagement_id);

        let proposal = Self::pending_dispute_window_proposal(&env, &engagement_id)
            .unwrap_or_else(|| panic!("NoPendingDisputeWindowProposal"));
        Self::assert_dispute_window_counterparty(&env, &acceptor, &engagement, &proposal);

        env.storage()
            .persistent()
            .remove(&DataKey2::DisputeWindowProposal(engagement_id.clone()));

        env.events().publish(
            (Symbol::new(&env, "dispute_window_rejected"), engagement_id),
            (acceptor, proposal.ledgers),
        );
    }

    /// Return the pending dispute window proposal, or `None` if there is none
    /// or it has expired.
    pub fn get_dispute_window_proposal(
        env: Env,
        engagement_id: String,
    ) -> Option<DisputeWindowProposal> {
        Self::pending_dispute_window_proposal(&env, &engagement_id)
    }

    /// Return the dispute window that applies to this engagement: the
    /// mutually agreed override if one was accepted, else `get_dispute_window()`.
    pub fn get_engagement_dispute_window(env: Env, engagement_id: String) -> u32 {
        Self::engagement_dispute_window_internal(&env, &engagement_id)
    }

    pub(crate) fn engagement_dispute_window_internal(env: &Env, engagement_id: &String) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey2::DisputeWindowOverride(engagement_id.clone()))
            .unwrap_or_else(|| Self::get_dispute_window(env.clone()))
    }

    fn pending_dispute_window_proposal(
        env: &Env,
        engagement_id: &String,
    ) -> Option<DisputeWindowProposal> {
        let proposal: DisputeWindowProposal = env
            .storage()
            .persistent()
            .get(&DataKey2::DisputeWindowProposal(engagement_id.clone()))?;
        if env.ledger().sequence() > proposal.expires_at_ledger {
            return None;
        }
        Some(proposal)
    }

    fn assert_dispute_window_counterparty(
        env: &Env,
        caller: &Address,
        engagement: &Engagement,
        proposal: &DisputeWindowProposal,
    ) {
        let is_counterparty = if proposal.proposed_by_company {
            Self::is_authorized_recruiter(env, caller, &engagement.recruiter)
        } else {
            Self::is_authorized_company(env, caller, &engagement.company)
        };
        if !is_counterparty {
            panic!("{}", ERR_UNAUTHORIZED);
        }
    }

    /// Force-confirm a milestone after the company has taken no action within the
    /// configured confirm window.  Callable by anyone once the window has elapsed.
    ///
    /// Succeeds only when:
    ///   - `current_ledger > proof_submitted_at + confirm_window`
    ///   - milestone status is exactly `ProofSubmitted`
    ///   - every milestone in its `prerequisites` is `Confirmed` or `Resolved`
    ///     (issue #461)
    ///
    /// Releases payment to the recruiter (with platform fee) and emits
    /// `milestone_force_confirmed` and `milestone_payout` (issue #669). The recruiter's net share honours their
    /// payout token preference (issue #458).
    pub fn force_confirm_milestone(
        env: Env,
        caller: Address,
        engagement_id: String,
        milestone_index: u32,
    ) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        Self::assert_milestone_not_on_hold(&env, &engagement_id, milestone_index);
        caller.require_auth();

        let mut engagement = Self::get_engagement_internal(&env, &engagement_id);

        if engagement.status != EngagementStatus::Active {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }

        let mut milestone = Self::get_milestone_or_panic(&engagement, milestone_index);

        if milestone.status != MilestoneStatus::ProofSubmitted {
            panic!("milestone is not in ProofSubmitted status");
        }

        let current_ledger = env.ledger().sequence();
        let window = env
            .storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::ConfirmWindow))
            .unwrap_or(DEFAULT_CONFIRM_WINDOW_LEDGERS);

        if current_ledger <= milestone.proof_submitted_at + window {
            panic!("ConfirmWindowNotElapsed");
        }

        // Issue #461: an inactive company cannot be used to bypass the
        // prerequisite graph.
        Self::assert_prerequisites_complete(&engagement, &milestone);

        // Release payment identically to confirm_milestone.
        let payment = Self::milestone_gross_amount(&env, &engagement, milestone_index);
        let effective_bps = Self::payout_fee_bps(&env, &engagement_id, &engagement);
        let fee_amount = Self::platform_fee_amount(&env, &engagement_id, payment, effective_bps);
        let net_payment = payment - fee_amount;
        engagement.released_amount += payment;
        // Issue #578: payout releases escrow.
        Self::adjust_escrow(&env, &engagement_id, &engagement.token, -payment);

        let token_client = token::Client::new(&env, &engagement.token);
        if fee_amount > 0 {
            Self::collect_platform_fee(
                &env,
                &engagement,
                &engagement_id,
                milestone_index,
                fee_amount,
            );
        }
        Self::distribute_recruiter_payout(&env, &engagement, net_payment, &token_client, true);

        // Issue #753: a Placement confirmed by the window lapse pays the bonus.
        Self::pay_candidate_bonus(&env, &engagement, milestone_index);

        let old_status = milestone.status.clone();
        milestone.status = MilestoneStatus::Confirmed;
        engagement.milestones.set(milestone_index, milestone);
        Self::bond_clear_rejection(&env, &engagement_id, milestone_index);
        Self::record_placement_fill(&env, &engagement, milestone_index);

        let all_done = (0..engagement.milestones.len()).all(|i| {
            let s = engagement.milestones.get(i).unwrap().status;
            s == MilestoneStatus::Confirmed || s == MilestoneStatus::Resolved
        });

        let old_engagement_status = engagement.status.clone();
        if all_done {
            engagement.status = EngagementStatus::Completed;
            Self::sweep_dust_on_completion(&env, &mut engagement);
            Self::settle_bonds(&env, &engagement);
            Self::refund_no_show_forfeit(&env, &engagement_id, &engagement);
            Self::decrement_company_active_count(&env, &engagement.company);
            Self::refund_split_withheld(&env, &engagement_id, &mut engagement);
        }
        engagement.last_activity_ledger = env.ledger().sequence();

        env.storage()
            .persistent()
            .set(&DataKey::Engagement(engagement_id.clone()), &engagement);
        Self::bump_engagement_ttl(&env, &engagement_id);
        Self::emit_engagement_status_changed(
            &env,
            &engagement_id,
            old_engagement_status,
            engagement.status.clone(),
            Some(caller.clone()),
        );

        Self::emit_milestone_status_changed(
            &env,
            &engagement_id,
            milestone_index,
            old_status,
            MilestoneStatus::Confirmed,
        );

        env.events().publish(
            (
                Symbol::new(&env, "milestone_force_confirmed"),
                engagement_id.clone(),
            ),
            (milestone_index, payment),
        );
        Self::record_milestone_receipt(
            &env,
            &engagement_id,
            milestone_index,
            payment,
            Some(caller.clone()),
            None,
        );

        if all_done {
            env.events().publish(
                (
                    Symbol::new(&env, "engagement_completed"),
                    engagement_id.clone(),
                ),
                (
                    engagement_id.clone(),
                    engagement.released_amount,
                    env.ledger().sequence(),
                ),
            );
        }
    }

    // ----------------------------------------------------------
    // ISSUE #70 — ACTIVE DISPUTE COUNT
    // ----------------------------------------------------------

    // ----------------------------------------------------------
    // ISSUE #477 — ARBITER SELF-RECUSAL
    // ----------------------------------------------------------

    /// An arbiter with a conflict of interest steps aside from a specific
    /// dispute. Reduces that dispute's effective arbiter count for reject-
    /// quorum math only; approve quorum (`engagement.quorum`) is unchanged.
    ///
    /// # Panics
    /// - `"unauthorized"` — caller is not on the panel
    /// - `"milestone is not in disputed status"`
    /// - `"already voted"` — arbiter has already cast a vote
    /// - `"already recused"` — arbiter already recused from this dispute
    pub fn recuse_arbiter(env: Env, arbiter: Address, engagement_id: String, milestone_index: u32) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        Self::assert_milestone_not_on_hold(&env, &engagement_id, milestone_index);
        arbiter.require_auth();

        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        if engagement.status != EngagementStatus::Active {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }

        let mut on_panel = false;
        for i in 0..engagement.arbiters.len() {
            if engagement.arbiters.get(i).unwrap() == arbiter {
                on_panel = true;
                break;
            }
        }
        if !on_panel {
            panic!("{}", ERR_UNAUTHORIZED);
        }

        let milestone = Self::get_milestone_or_panic(&engagement, milestone_index);
        if milestone.status != MilestoneStatus::Disputed {
            panic!("milestone is not in disputed status");
        }

        if Self::is_arbiter_recused(&env, &engagement_id, milestone_index, &arbiter) {
            panic!("already recused");
        }

        let vote_key = DataKey::ArbiterVotes(engagement_id.clone(), milestone_index);
        if let Some(record) = env
            .storage()
            .persistent()
            .get::<DataKey, ArbiterVoteRecord>(&vote_key)
        {
            for i in 0..record.voted.len() {
                if record.voted.get(i).unwrap() == arbiter {
                    panic!("already voted");
                }
            }
        }

        let key = DataKey2::RecusedArbiters(engagement_id.clone(), milestone_index);
        let mut recused: Vec<Address> = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| Vec::new(&env));
        recused.push_back(arbiter.clone());
        env.storage().persistent().set(&key, &recused);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);

        env.events().publish(
            (Symbol::new(&env, "arbiter_recused"), engagement_id),
            (milestone_index, arbiter),
        );
    }

    /// Return addresses that have recused from this specific dispute.
    pub fn get_recused_arbiters(
        env: Env,
        engagement_id: String,
        milestone_index: u32,
    ) -> Vec<Address> {
        env.storage()
            .persistent()
            .get(&DataKey2::RecusedArbiters(engagement_id, milestone_index))
            .unwrap_or_else(|| Vec::new(&env))
    }

    pub(crate) fn is_arbiter_recused(
        env: &Env,
        engagement_id: &String,
        milestone_index: u32,
        arbiter: &Address,
    ) -> bool {
        let recused: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey2::RecusedArbiters(
                engagement_id.clone(),
                milestone_index,
            ))
            .unwrap_or_else(|| Vec::new(env));
        for i in 0..recused.len() {
            if recused.get(i).unwrap() == *arbiter {
                return true;
            }
        }
        false
    }

    pub(crate) fn clear_recused_arbiters(env: &Env, engagement_id: &String, milestone_index: u32) {
        env.storage()
            .persistent()
            .remove(&DataKey2::RecusedArbiters(
                engagement_id.clone(),
                milestone_index,
            ));
        env.storage()
            .persistent()
            .remove(&DataKey2::VoteDeadlineEnforced(
                engagement_id.clone(),
                milestone_index,
            ));
    }

    // ----------------------------------------------------------
    // ISSUE #560 — ARBITER VOTE DEADLINE
    // ----------------------------------------------------------

    /// Admin sets how many ledgers after a dispute is raised its arbiters have
    /// to vote before `enforce_vote_deadline` may recuse those who have not.
    /// `0` (the default) disables the deadline.
    ///
    /// # Events
    /// Emits `("arbiter_vote_deadline_set",)` with `ledgers`.
    pub fn set_arbiter_vote_deadline(env: Env, admin: Address, ledgers: u32) {
        Self::assert_admin(&env, &admin);
        env.storage()
            .instance()
            .set(&DataKey::Config(ConfigKey::ArbiterVoteDeadline), &ledgers);
        env.events()
            .publish((Symbol::new(&env, "arbiter_vote_deadline_set"),), ledgers);
    }

    /// Return the arbiter vote deadline in ledgers (`0` = disabled).
    pub fn get_arbiter_vote_deadline(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::ArbiterVoteDeadline))
            .unwrap_or(0u32)
    }

    /// Recuse every panel arbiter who has not voted on a dispute once the
    /// vote deadline has passed, then settle the dispute on the votes that
    /// were cast.
    ///
    /// # Caller
    /// Anyone — this is a permissionless keeper function.
    ///
    /// Non-voters are added to the dispute's recusal list (the same state
    /// `recuse_arbiter` writes), so they can no longer vote, and each one's
    /// `ArbiterStats::missed_vote_deadlines` is incremented, lowering their
    /// random-pool selection weight.
    ///
    /// The quorum is then recomputed over the weight still on the dispute:
    /// `effective_quorum = ceil(quorum * active_weight / total_weight)`
    /// (at least 1). Since every remaining arbiter has voted, the dispute
    /// settles immediately when anyone voted:
    /// - binary votes: `approve_weight >= effective_quorum` releases the
    ///   payment; otherwise `reject_weight > active_weight - effective_quorum`
    ///   holds and the proof is rejected;
    /// - split votes: settles at the weighted median, as
    ///   `cast_arbiter_split_vote` would.
    ///
    /// No arbiter fee is taken on a payout settled here, since no single vote
    /// decided it. When nobody voted, the dispute stays `Disputed` and
    /// `escalate_dispute` may be called right away, without waiting out the
    /// dispute window.
    ///
    /// # Panics
    /// - `"VoteDeadlineDisabled"` — the vote deadline is `0`.
    /// - `"engagement is not active"` / `"milestone is not in disputed status"`.
    /// - `"no dispute in progress"` — no dispute raise ledger is recorded.
    /// - `"VoteDeadlineNotReached"` — the current ledger is not yet past
    ///   `dispute_raised_ledger + deadline`.
    /// - `"NoPendingVoters"` — every panel arbiter has already voted or recused.
    ///
    /// # Events
    /// - `("arbiter_vote_deadline_missed", engagement_id)` with
    ///   `(milestone_index, arbiter)` per recused arbiter.
    /// - `("vote_deadline_enforced", engagement_id)` with
    ///   `(milestone_index, recused_count, effective_quorum)`.
    /// - The usual resolution events when the dispute settles.
    pub fn enforce_vote_deadline(env: Env, engagement_id: String, milestone_index: u32) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        Self::assert_milestone_not_on_hold(&env, &engagement_id, milestone_index);

        let deadline = Self::get_arbiter_vote_deadline(env.clone());
        if deadline == 0 {
            panic!("VoteDeadlineDisabled");
        }

        let mut engagement = Self::get_engagement_internal(&env, &engagement_id);
        if engagement.status != EngagementStatus::Active {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }
        let milestone = Self::get_milestone_or_panic(&engagement, milestone_index);
        if milestone.status != MilestoneStatus::Disputed {
            panic!("milestone is not in disputed status");
        }

        let raised_at: u32 = env
            .storage()
            .persistent()
            .get(&DataKey::DisputeRaisedAt(
                engagement_id.clone(),
                milestone_index,
            ))
            .unwrap_or_else(|| panic!("no dispute in progress"));
        Self::assert_mediation_period_elapsed(&env, &engagement_id, milestone_index);
        // The vote deadline starts after both the evidence window and any
        // configured mediation period.
        let (_, mediation_ledgers) = Self::mediation_config(&env, &engagement_id);
        let voting_opens_at = raised_at
            .saturating_add(Self::evidence_window_internal(&env))
            .max(raised_at.saturating_add(mediation_ledgers));
        if env.ledger().sequence() <= voting_opens_at.saturating_add(deadline) {
            panic!("VoteDeadlineNotReached");
        }

        let binary: Option<ArbiterVoteRecord> = env.storage().persistent().get(
            &DataKey::ArbiterVotes(engagement_id.clone(), milestone_index),
        );
        let split: Option<ArbiterSplitVoteRecord> = env.storage().persistent().get(
            &DataKey2::ArbiterSplitVotes(engagement_id.clone(), milestone_index),
        );
        let voters = match (&binary, &split) {
            (Some(record), _) => record.voted.clone(),
            (None, Some(record)) => record.voters.clone(),
            (None, None) => Vec::new(&env),
        };

        let recused_key = DataKey2::RecusedArbiters(engagement_id.clone(), milestone_index);
        let mut recused: Vec<Address> = env
            .storage()
            .persistent()
            .get(&recused_key)
            .unwrap_or_else(|| Vec::new(&env));
        let mut newly_recused = 0u32;
        for arbiter in engagement.arbiters.iter() {
            if voters.contains(&arbiter) || recused.contains(&arbiter) {
                continue;
            }
            recused.push_back(arbiter.clone());
            Self::record_missed_vote_deadline(&env, &arbiter);
            newly_recused += 1;
            env.events().publish(
                (
                    Symbol::new(&env, "arbiter_vote_deadline_missed"),
                    engagement_id.clone(),
                ),
                (milestone_index, arbiter),
            );
        }
        if newly_recused == 0 {
            panic!("NoPendingVoters");
        }
        env.storage().persistent().set(&recused_key, &recused);
        env.storage()
            .persistent()
            .extend_ttl(&recused_key, 100_000, 6_300_000);

        let total_weight = Self::total_arbiter_weight(&engagement);
        let active_weight =
            Self::active_arbiter_weight(&env, &engagement, &engagement_id, milestone_index);
        let effective_quorum =
            Self::effective_quorum(engagement.quorum, active_weight, total_weight);

        env.events().publish(
            (
                Symbol::new(&env, "vote_deadline_enforced"),
                engagement_id.clone(),
            ),
            (milestone_index, newly_recused, effective_quorum),
        );

        let actor = env.current_contract_address();
        let settled = active_weight > 0
            && match (binary, split) {
                (Some(record), _) => {
                    if record.approve_weight >= effective_quorum {
                        let payment =
                            (engagement.total_amount * milestone.payment_percent as i128) / 100;
                        Self::score_panel_votes(
                            &env,
                            &engagement_id,
                            milestone_index,
                            &record,
                            true,
                        );
                        Self::release_dispute_payout(
                            &env,
                            &mut engagement,
                            &engagement_id,
                            milestone_index,
                            payment,
                            None,
                            None,
                            0,
                            true,
                            None,
                        );
                        Self::finish_dispute_resolved(
                            &env,
                            &mut engagement,
                            &engagement_id,
                            milestone_index,
                            &actor,
                        );
                        // Issue #581: enforced approve — recruiter side wins.
                        Self::record_dispute_outcome(&env, &engagement, true);
                        true
                    } else if record.reject_weight > active_weight.saturating_sub(effective_quorum)
                    {
                        Self::score_panel_votes(
                            &env,
                            &engagement_id,
                            milestone_index,
                            &record,
                            false,
                        );
                        Self::finish_dispute_rejected(
                            &env,
                            &mut engagement,
                            &engagement_id,
                            milestone_index,
                        );
                        // Issue #581: enforced reject — company wins.
                        Self::record_dispute_outcome(&env, &engagement, false);
                        true
                    } else {
                        false
                    }
                }
                (None, Some(record)) if record.cast_weight >= effective_quorum => {
                    Self::resolve_split_dispute(
                        &env,
                        &mut engagement,
                        &engagement_id,
                        milestone_index,
                        &record,
                        None,
                        &actor,
                    );
                    true
                }
                _ => false,
            };

        if !settled {
            let key = DataKey2::VoteDeadlineEnforced(engagement_id.clone(), milestone_index);
            env.storage().persistent().set(&key, &true);
            env.storage()
                .persistent()
                .extend_ttl(&key, 100_000, 6_300_000);
        }

        engagement.last_activity_ledger = env.ledger().sequence();
        env.storage()
            .persistent()
            .set(&DataKey::Engagement(engagement_id.clone()), &engagement);
        Self::bump_engagement_ttl(&env, &engagement_id);
    }

    // ----------------------------------------------------------
    // ISSUE #775 — DEFAULT JUDGMENT ON RECRUITER NON-RESPONSE
    // ----------------------------------------------------------

    /// Admin sets how many ledgers after a dispute is raised the recruiter has
    /// to attach evidence. Once that response window has passed with no
    /// recruiter evidence, the company may call `claim_default_judgment`.
    /// `0` (the default) disables default judgment.
    ///
    /// # Events
    /// Emits `("dispute_response_ledgers_set",)` with `ledgers`.
    pub fn set_dispute_response_ledgers(env: Env, admin: Address, ledgers: u32) {
        Self::assert_admin(&env, &admin);
        env.storage()
            .instance()
            .set(&DataKey::Config(ConfigKey::DisputeResponseLedgers), &ledgers);
        env.events()
            .publish((Symbol::new(&env, "dispute_response_ledgers_set"),), ledgers);
    }

    /// Return the dispute response window in ledgers (`0` = disabled).
    pub fn get_dispute_response_ledgers(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::DisputeResponseLedgers))
            .unwrap_or(0u32)
    }

    /// Resolve a disputed milestone against the recruiter when the recruiter
    /// attached no evidence within the response window. Arbiters may still
    /// vote until the window ends; once it has passed, this resolves the
    /// dispute exactly like a rejection by vote: the proof is cleared, the
    /// milestone returns to `Pending`, and the company wins. Bond forfeiture
    /// follows the normal rejection rules.
    ///
    /// # Caller
    /// `company`: must be the engagement's company address or its registered
    /// company co-signer (or a company team member with the disputer role),
    /// and must sign the transaction.
    ///
    /// # Panics
    /// - `"DefaultJudgmentDisabled"` — the response window is `0`.
    /// - `"engagement is not active"` / `"unauthorized"`.
    /// - `"milestone is not in disputed status"`.
    /// - `"no dispute in progress"` — no dispute raise ledger is recorded.
    /// - `"ResponseWindowOpen"` — the response window has not yet passed.
    /// - `"EvidenceWindowOpen"` — the dispute's evidence window is still open.
    /// - `"RecruiterEvidenceAttached"` — the recruiter attached evidence.
    ///
    /// # Events
    /// Emits `("default_judgment_claimed", engagement_id)` with
    /// `(milestone_index, company)`, then the usual rejection events.
    pub fn claim_default_judgment(
        env: Env,
        company: Address,
        engagement_id: String,
        milestone_index: u32,
    ) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        Self::assert_milestone_not_on_hold(&env, &engagement_id, milestone_index);
        company.require_auth();

        let response_ledgers = Self::get_dispute_response_ledgers(env.clone());
        if response_ledgers == 0 {
            panic!("DefaultJudgmentDisabled");
        }

        let mut engagement = Self::get_engagement_internal(&env, &engagement_id);
        if engagement.status != EngagementStatus::Active {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }
        if !Self::is_company_disputer(&env, &company, &engagement.company, &engagement_id) {
            panic!("{}", ERR_UNAUTHORIZED);
        }
        let milestone = Self::get_milestone_or_panic(&engagement, milestone_index);
        if milestone.status != MilestoneStatus::Disputed {
            panic!("milestone is not in disputed status");
        }

        let raised_at: u32 = env
            .storage()
            .persistent()
            .get(&DataKey::DisputeRaisedAt(
                engagement_id.clone(),
                milestone_index,
            ))
            .unwrap_or_else(|| panic!("no dispute in progress"));
        if env.ledger().sequence() <= raised_at.saturating_add(response_ledgers) {
            panic!("ResponseWindowOpen");
        }
        // The recruiter may attach evidence until the evidence window closes,
        // so the judgment must wait for that too.
        Self::assert_evidence_window_closed(&env, &engagement_id, milestone_index);

        let recruiter_evidenced = env
            .storage()
            .persistent()
            .get::<DataKey3, DisputeEvidence>(&DataKey3::DisputeEvidence(
                engagement_id.clone(),
                milestone_index,
            ))
            .and_then(|evidence| evidence.recruiter_hash)
            .is_some();
        if recruiter_evidenced {
            panic!("RecruiterEvidenceAttached");
        }

        // Same outcome as a rejection by vote: the proof is cleared, the
        // rejection is recorded on the bonds and the company wins the dispute.
        let panel_record: ArbiterVoteRecord = env
            .storage()
            .persistent()
            .get(&DataKey::ArbiterVotes(engagement_id.clone(), milestone_index))
            .unwrap_or_else(|| Self::empty_vote_record(&env));
        Self::score_panel_votes(&env, &engagement_id, milestone_index, &panel_record, false);
        Self::finish_dispute_rejected(&env, &mut engagement, &engagement_id, milestone_index);
        Self::record_dispute_outcome(&env, &engagement, false);

        env.events().publish(
            (
                Symbol::new(&env, "default_judgment_claimed"),
                engagement_id.clone(),
            ),
            (milestone_index, company),
        );

        engagement.last_activity_ledger = env.ledger().sequence();
        env.storage()
            .persistent()
            .set(&DataKey::Engagement(engagement_id.clone()), &engagement);
        Self::bump_engagement_ttl(&env, &engagement_id);
    }

    /// `quorum` scaled to the weight still sitting on a dispute, rounded up:
    /// `ceil(quorum * active_weight / total_weight)`, at least 1 while any
    /// weight remains and 0 when none does (issue #560).
    pub(crate) fn effective_quorum(quorum: u32, active_weight: u32, total_weight: u32) -> u32 {
        if active_weight == 0 || total_weight == 0 {
            return 0;
        }
        let scaled = (quorum as u64 * active_weight as u64).div_ceil(total_weight as u64);
        (scaled as u32).max(1)
    }

    /// Total arbiter weight excluding those who recused from this dispute.
    /// Approve quorum is unchanged; only the reject denominator shrinks.
    pub(crate) fn active_arbiter_weight(
        env: &Env,
        engagement: &Engagement,
        engagement_id: &String,
        milestone_index: u32,
    ) -> u32 {
        let recused: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey2::RecusedArbiters(
                engagement_id.clone(),
                milestone_index,
            ))
            .unwrap_or_else(|| Vec::new(env));
        if recused.is_empty() {
            return Self::total_arbiter_weight(engagement);
        }
        let mut total = 0u32;
        for i in 0..engagement.arbiters.len() {
            let addr = engagement.arbiters.get(i).unwrap();
            let mut skipped = false;
            for j in 0..recused.len() {
                if recused.get(j).unwrap() == addr {
                    skipped = true;
                    break;
                }
            }
            if !skipped {
                total = total.saturating_add(Self::arbiter_weight(engagement, i));
            }
        }
        total
    }
}
