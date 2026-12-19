//! Off-chain integration features:
//!
//! - **Placement oracles (issue #667)** — an admin-managed registry of trusted
//!   integrations (e.g. an HRIS) that a company can opt into per engagement
//!   with `EngagementConfig::placement_oracles` and `oracle_quorum`, letting
//!   a quorum of those oracles confirm `Placement` milestones in place of a
//!   manual company signature (issues #667, #787).
//! - **Invoice references (issue #669)** — a recruiter-supplied reference per
//!   milestone, carried on the `milestone_payout` event and the stored
//!   [`MilestoneReceipt`] so finance teams can reconcile payouts.
//! - **External references (issue #572)** — an ATS / job-board identifier
//!   indexed per company so integrations can find an engagement on-chain.
//! - **Attester registry (issue #661)** — admin-registered attesters (KYC
//!   providers, partner job boards) that may issue or clear recruiter and/or
//!   company verification badges without holding the admin key.
//! - **Recruiter specialization tags (issue #784)** — a recruiter tags
//!   itself with up to `MAX_ARBITER_SPECIALIZATIONS` job categories, and
//!   companies can page through recruiters per tag, optionally only verified
//!   ones.

use soroban_sdk::{contractimpl, Address, Env, String, Symbol, Vec};
use crate::*;

#[contractimpl]
impl HireSettleContract {
    // ----------------------------------------------------------
    // ISSUE #667 — ORACLE-ATTESTED PLACEMENT CONFIRMATION
    // ----------------------------------------------------------

    /// Admin registers a trusted placement oracle. Engagements can then name
    /// it in `EngagementConfig::placement_oracles`. Re-registering an oracle
    /// that is already registered changes nothing, including its pending votes.
    ///
    /// # Events
    /// `("placement_oracle_added",)` with `oracle`.
    pub fn add_placement_oracle(env: Env, admin: Address, oracle: Address) {
        Self::assert_admin(&env, &admin);
        // Issue #788: new registrations must be staked once a minimum is set.
        if !Self::oracle_meets_min_stake(&env, &oracle, false) {
            panic!("OracleStakeRequired");
        }
        let key = DataKey4::PlacementOracle(oracle.clone());
        if !env.storage().persistent().has(&key) {
            let generation = Self::next_placement_oracle_generation(&env);
            env.storage().persistent().set(&key, &generation);
        }
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
        env.events()
            .publish((Symbol::new(&env, "placement_oracle_added"),), oracle);
    }

    /// Admin removes a placement oracle from the registry. Takes effect
    /// immediately: the oracle can no longer confirm on any engagement,
    /// including engagements that already opted into it, and its pending
    /// votes stop counting. Those engagements keep their manual confirmation
    /// path. Re-registering the oracle does not revive those votes: the new
    /// registration has a new generation, so the oracle must vote again.
    ///
    /// # Events
    /// `("placement_oracle_removed",)` with `oracle`.
    pub fn remove_placement_oracle(env: Env, admin: Address, oracle: Address) {
        Self::assert_admin(&env, &admin);
        env.storage()
            .persistent()
            .remove(&DataKey4::PlacementOracle(oracle.clone()));
        env.events()
            .publish((Symbol::new(&env, "placement_oracle_removed"),), oracle);
    }

    /// Whether `oracle` is currently in the placement oracle registry.
    pub fn is_placement_oracle(env: Env, oracle: Address) -> bool {
        Self::is_placement_oracle_internal(&env, &oracle)
    }

    /// The placement oracles and confirmation quorum an engagement opted into,
    /// if any.
    pub fn get_engagement_oracles(env: Env, engagement_id: String) -> Option<(Vec<Address>, u32)> {
        env.storage()
            .persistent()
            .get(&DataKey4::EngagementOracles(engagement_id))
    }

    /// A placement oracle of the engagement votes to confirm a `Placement`
    /// milestone. The milestone confirms once `oracle_quorum` distinct oracles
    /// have voted on its current proof; the vote that completes the quorum is
    /// attributed as the confirmer. Votes below the quorum are recorded and
    /// the call returns without paying out. With a quorum of 1 this confirms
    /// on the first vote.
    ///
    /// The payout economics are those of `confirm_milestone`. The company can
    /// still confirm or dispute the milestone manually; whichever happens first
    /// wins, and the company's confirmation leaves any recorded votes unused.
    ///
    /// Paused together with `confirm_milestone` by
    /// `set_function_paused(FN_CONFIRM_MILESTONE)`.
    ///
    /// # Panics
    /// - `"ContractPaused"` / `"FunctionPaused"` / `"EngagementPaused"` / `"MilestoneOnHold"`
    /// - `"engagement is not active"` — engagement is not `Active`.
    /// - `"unauthorized"` — `oracle` is not one of the engagement's placement oracles.
    /// - `"OracleNotRegistered"` — the oracle was removed from the registry.
    /// - `"invalid milestone index"` — `milestone_index` is out of bounds.
    /// - `"OracleNotPlacementMilestone"` — the milestone is a `Retention` milestone.
    /// - `"milestone proof not yet submitted"` — milestone is not `ProofSubmitted`.
    /// - `"PreviousMilestoneNotComplete"` — a prerequisite is not done (checked when the quorum is reached).
    ///
    /// # Events
    /// When the quorum is reached, the `confirm_milestone` events with the
    /// completing oracle as the status-change actor and the `milestone_payout`
    /// confirmer, plus `("milestone_confirmed_by_oracle", engagement_id)` with
    /// `(milestone_index, oracle)`.
    pub fn oracle_confirm_milestone(
        env: Env,
        oracle: Address,
        engagement_id: String,
        milestone_index: u32,
    ) {
        Self::assert_not_paused(&env);
        Self::assert_function_not_paused(&env, FN_CONFIRM_MILESTONE);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        Self::assert_milestone_not_on_hold(&env, &engagement_id, milestone_index);
        oracle.require_auth();

        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        if engagement.status != EngagementStatus::Active {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }

        let (oracles, quorum): (Vec<Address>, u32) = match env
            .storage()
            .persistent()
            .get(&DataKey4::EngagementOracles(engagement_id.clone()))
        {
            Some(config) => config,
            None => panic!("{}", ERR_UNAUTHORIZED),
        };
        if oracles.first_index_of(&oracle).is_none() {
            panic!("{}", ERR_UNAUTHORIZED);
        }
        let generation = match Self::placement_oracle_generation(&env, &oracle) {
            Some(generation) => generation,
            None => panic!("OracleNotRegistered"),
        };

        let milestone = Self::get_milestone_or_panic(&engagement, milestone_index);
        if milestone.kind != MilestoneKind::Placement {
            panic!("OracleNotPlacementMilestone");
        }
        if milestone.status != MilestoneStatus::ProofSubmitted {
            panic!("milestone proof not yet submitted");
        }

        // Record the vote against the proof currently under review.
        let vote_key =
            DataKey4::OracleVote(engagement_id.clone(), milestone_index, oracle.clone());
        env.storage()
            .persistent()
            .set(&vote_key, &(milestone.proof_submitted_at, generation));
        env.storage()
            .persistent()
            .extend_ttl(&vote_key, 100_000, 6_300_000);

        // Tally the votes that still count: the oracle is registered under the
        // generation that cast the vote, and the vote is for this proof.
        let mut votes: u32 = 0;
        for candidate in oracles.iter() {
            let current = Self::placement_oracle_generation(&env, &candidate);
            let cast: Option<(u32, u64)> = env.storage().persistent().get(&DataKey4::OracleVote(
                engagement_id.clone(),
                milestone_index,
                candidate,
            ));
            if let (Some(current), Some((proof_at, cast_generation))) = (current, cast) {
                if current == cast_generation && proof_at == milestone.proof_submitted_at {
                    votes += 1;
                }
            }
        }
        if votes < quorum {
            return;
        }

        // Quorum reached: clear the milestone's votes and confirm.
        for candidate in oracles.iter() {
            env.storage().persistent().remove(&DataKey4::OracleVote(
                engagement_id.clone(),
                milestone_index,
                candidate,
            ));
        }
        Self::confirm_milestone_core(
            &env,
            engagement,
            &engagement_id,
            milestone_index,
            &oracle,
            true,
            None,
        );
    }

    /// The engagement's placement oracle reports that the candidate left at
    /// `departure_ledger`, partway through a retention milestone (issue
    /// #789). Creates the same proposal as `report_early_departure`, with
    /// `departure_ledger - retention start` as the ledgers served; the
    /// recruiter must still accept it via `accept_early_departure` before any
    /// funds move.
    //
    // # Panics
    // - `"ContractPaused"` / `"EngagementPaused"` / `"MilestoneOnHold"`
    // - `"engagement is not active"` — engagement is not `Active`.
    // - `"unauthorized"` — `oracle` is not the engagement's placement oracle.
    // - `"OracleNotRegistered"` — the oracle was removed from the registry.
    // - `"invalid milestone index"` / `"only retention milestones can be reported early"` /
    //   `"milestone is not eligible for early departure"` — as `report_early_departure`.
    // - `"DepartureOutsideRetentionWindow"` — `departure_ledger` is not after
    //   the retention window started, is after it ends, or is in the future.
    //
    // # Events
    // `("early_departure_reported", engagement_id)` as for the company path,
    // plus `("departure_reported_by_oracle", engagement_id)` with
    // `(milestone_index, departure_ledger, oracle)`.
    pub fn oracle_report_departure(
        env: Env,
        oracle: Address,
        engagement_id: String,
        milestone_index: u32,
        departure_ledger: u32,
    ) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        Self::assert_milestone_not_on_hold(&env, &engagement_id, milestone_index);
        oracle.require_auth();

        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        if engagement.status != EngagementStatus::Active {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }
        Self::assert_engagement_oracle(&env, &engagement_id, &oracle);

        Self::propose_early_departure(
            &env,
            &engagement,
            &engagement_id,
            milestone_index,
            oracle.clone(),
            departure_ledger,
            true,
        );
        env.events().publish(
            (
                Symbol::new(&env, "departure_reported_by_oracle"),
                engagement_id,
            ),
            (milestone_index, departure_ledger, oracle),
        );
    }

    /// Panics unless `oracle` is the placement oracle `engagement_id` opted
    /// into and is still registered.
    fn assert_engagement_oracle(env: &Env, engagement_id: &String, oracle: &Address) {
        let configured: Option<Address> = env
            .storage()
            .persistent()
            .get(&DataKey4::EngagementOracle(engagement_id.clone()));
        if configured.as_ref() != Some(oracle) {
            panic!("{}", ERR_UNAUTHORIZED);
        }
        if !Self::is_placement_oracle_internal(env, oracle) {
            panic!("OracleNotRegistered");
        }
    }

    pub(crate) fn is_placement_oracle_internal(env: &Env, oracle: &Address) -> bool {
        env.storage()
            .persistent()
            .has(&DataKey4::PlacementOracle(oracle.clone()))
    }

    /// The registration generation of `oracle`, or `None` if not registered.
    fn placement_oracle_generation(env: &Env, oracle: &Address) -> Option<u64> {
        env.storage()
            .persistent()
            .get(&DataKey4::PlacementOracle(oracle.clone()))
    }

    /// Issue the next placement oracle registration generation (issue #787).
    fn next_placement_oracle_generation(env: &Env) -> u64 {
        let last: Option<u64> = env
            .storage()
            .instance()
            .get(&DataKey4::PlacementOracleGen);
        let next = last.unwrap_or(0) + 1;
        env.storage()
            .instance()
            .set(&DataKey4::PlacementOracleGen, &next);
        next
    }

    /// Validate `EngagementConfig::placement_oracles` and `oracle_quorum` at
    /// creation. Every oracle must be registered, distinct, and not the
    /// recruiter side, which could otherwise confirm its own placements. An
    /// empty list requires a quorum of `0`; otherwise the quorum must be
    /// between `1` and the list length.
    ///
    /// # Panics
    /// - `"TooManyPlacementOracles"` — more than `MAX_PLACEMENT_ORACLES`.
    /// - `"InvalidOracleQuorum"` — quorum does not fit the list.
    /// - `"DuplicatePlacementOracle"` — an oracle is listed twice.
    /// - `"OracleNotRegistered"` / `"OracleRecruiterCollision"` — as for a single oracle.
    pub(crate) fn validate_placement_oracles(
        env: &Env,
        oracles: &Vec<Address>,
        quorum: u32,
        recruiter: &Address,
        co_recruiter: &Option<Address>,
    ) {
        if oracles.is_empty() {
            if quorum != 0 {
                panic!("InvalidOracleQuorum");
            }
            return;
        }
        if oracles.len() > MAX_PLACEMENT_ORACLES {
            panic!("TooManyPlacementOracles");
        }
        if quorum == 0 || quorum > oracles.len() {
            panic!("InvalidOracleQuorum");
        }
        for i in 0..oracles.len() {
            let oracle = oracles.get(i).unwrap();
            if oracles.first_index_of(&oracle) != Some(i) {
                panic!("DuplicatePlacementOracle");
            }
            if !Self::is_placement_oracle_internal(env, &oracle) {
                panic!("OracleNotRegistered");
            }
            if oracle == *recruiter || co_recruiter.as_ref() == Some(&oracle) {
                panic!("OracleRecruiterCollision");
            }
        }
    }

    // ----------------------------------------------------------
    // ISSUE #793 — ENGAGEMENTS BY ORACLE
    // ----------------------------------------------------------

    /// Page of engagement IDs that named `oracle` at creation (issue #793).
    pub fn get_engagements_by_oracle(
        env: Env,
        oracle: Address,
        page: u32,
        page_size: u32,
    ) -> Vec<String> {
        let ids: Vec<String> = env
            .storage()
            .persistent()
            .get(&DataKey4::OracleEngagements(oracle))
            .unwrap_or_else(|| Vec::new(&env));
        let size = page_size.min(MAX_ORACLE_ENGAGEMENTS_PAGE_SIZE);
        let start = page.saturating_mul(size);
        if size == 0 || start >= ids.len() {
            return Vec::new(&env);
        }
        ids.slice(start..start.saturating_add(size).min(ids.len()))
    }

    /// Number of engagements that named `oracle` at creation (issue #793).
    pub fn get_engagement_count_by_oracle(env: Env, oracle: Address) -> u32 {
        env.storage()
            .persistent()
            .get::<DataKey4, Vec<String>>(&DataKey4::OracleEngagements(oracle))
            .map(|ids| ids.len())
            .unwrap_or(0)
    }

    /// Append `engagement_id` to `oracle`'s engagement index.
    pub(crate) fn index_oracle_engagement(env: &Env, oracle: &Address, engagement_id: &String) {
        let key = DataKey4::OracleEngagements(oracle.clone());
        let mut ids: Vec<String> = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| Vec::new(env));
        ids.push_back(engagement_id.clone());
        env.storage().persistent().set(&key, &ids);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
    }

    // ----------------------------------------------------------
    // ISSUE #669 — INVOICE REFERENCE ON MILESTONE PAYOUTS
    // ----------------------------------------------------------

    /// Recruiter (or their co-signer) attaches an invoice reference to a
    /// milestone so the payout can be reconciled off-chain. May be called
    /// repeatedly to correct the reference until the milestone is confirmed;
    /// after that it is locked. (A replacement that resets a confirmed
    /// placement milestone to `Pending` unlocks it again for the new payout.)
    ///
    /// # Panics
    /// - `"ContractPaused"` / `"EngagementPaused"`
    /// - `"InvoiceRefEmpty"` / `"InvoiceRefTooLong"` — empty or longer than 64 characters.
    /// - `"engagement is not active"` — the engagement is in a terminal status.
    /// - `"unauthorized"` — caller is not the recruiter or recruiter co-signer.
    /// - `"invalid milestone index"` — `milestone_index` is out of bounds.
    /// - `"InvoiceRefLocked"` — the milestone is already `Confirmed` or `Resolved`.
    /// - `"DuplicateInvoiceRef"` — another milestone of the company holds it.
    ///
    /// # Events
    /// `("milestone_invoice_ref_set", engagement_id)` with
    /// `(milestone_index, invoice_ref)`.
    pub fn set_milestone_invoice_ref(
        env: Env,
        recruiter: Address,
        engagement_id: String,
        milestone_index: u32,
        invoice_ref: String,
    ) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        recruiter.require_auth();

        if invoice_ref.is_empty() {
            panic!("InvoiceRefEmpty");
        }
        if invoice_ref.len() > MAX_INVOICE_REF_LEN {
            panic!("InvoiceRefTooLong");
        }

        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        if Self::is_terminal_status(&engagement.status) {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }
        if !Self::is_authorized_recruiter(&env, &recruiter, &engagement.recruiter) {
            panic!("{}", ERR_UNAUTHORIZED);
        }
        let milestone = Self::get_milestone_or_panic(&engagement, milestone_index);
        if milestone.status == MilestoneStatus::Confirmed
            || milestone.status == MilestoneStatus::Resolved
        {
            panic!("InvoiceRefLocked");
        }

        // Issue #790: one milestone per (company, invoice_ref).
        let target = (engagement_id.clone(), milestone_index);
        let index_key = DataKey4::InvoiceRefIndex(engagement.company.clone(), invoice_ref.clone());
        let holder: Option<(String, u32)> = env.storage().persistent().get(&index_key);
        if holder.is_some_and(|h| h != target) {
            panic!("DuplicateInvoiceRef");
        }

        let key = DataKey4::MilestoneInvoiceRef(engagement_id.clone(), milestone_index);
        let old_ref: Option<String> = env.storage().persistent().get(&key);
        if let Some(old_ref) = old_ref {
            Self::unindex_invoice_ref(&env, &engagement.company, &old_ref, &target);
        }
        env.storage().persistent().set(&key, &invoice_ref);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
        env.storage().persistent().set(&index_key, &target);
        env.storage()
            .persistent()
            .extend_ttl(&index_key, 100_000, 6_300_000);

        env.events().publish(
            (Symbol::new(&env, "milestone_invoice_ref_set"), engagement_id),
            (milestone_index, invoice_ref),
        );
    }

    /// The invoice reference set on a milestone, if any.
    pub fn get_milestone_invoice_ref(
        env: Env,
        engagement_id: String,
        milestone_index: u32,
    ) -> Option<String> {
        env.storage()
            .persistent()
            .get(&DataKey4::MilestoneInvoiceRef(engagement_id, milestone_index))
    }

    /// `(engagement_id, milestone_index)` holding `invoice_ref` for `company` (issue #790).
    pub fn get_milestone_by_invoice_ref(
        env: Env,
        company: Address,
        invoice_ref: String,
    ) -> Option<(String, u32)> {
        env.storage()
            .persistent()
            .get(&DataKey4::InvoiceRefIndex(company, invoice_ref))
    }

    /// Remove `(company, invoice_ref)` from the index if `target` holds it.
    fn unindex_invoice_ref(
        env: &Env,
        company: &Address,
        invoice_ref: &String,
        target: &(String, u32),
    ) {
        let key = DataKey4::InvoiceRefIndex(company.clone(), invoice_ref.clone());
        let holder: Option<(String, u32)> = env.storage().persistent().get(&key);
        if holder.as_ref() == Some(target) {
            env.storage().persistent().remove(&key);
        }
    }

    /// Move the engagement's indexed invoice references from `old_company`
    /// to `new_company` on `transfer_company` (issue #790).
    ///
    /// # Panics
    /// - `"DuplicateInvoiceRef"` — `new_company` already uses one of them.
    pub(crate) fn reindex_invoice_refs(
        env: &Env,
        engagement: &Engagement,
        engagement_id: &String,
        old_company: &Address,
        new_company: &Address,
    ) {
        if old_company == new_company {
            return;
        }
        for i in 0..engagement.milestones.len() {
            let invoice_ref: Option<String> = env
                .storage()
                .persistent()
                .get(&DataKey4::MilestoneInvoiceRef(engagement_id.clone(), i));
            let Some(invoice_ref) = invoice_ref else {
                continue;
            };
            let target = (engagement_id.clone(), i);
            let old_key = DataKey4::InvoiceRefIndex(old_company.clone(), invoice_ref.clone());
            let holder: Option<(String, u32)> = env.storage().persistent().get(&old_key);
            if holder.as_ref() != Some(&target) {
                // Set before the index existed: nothing to move.
                continue;
            }
            let new_key = DataKey4::InvoiceRefIndex(new_company.clone(), invoice_ref);
            if env.storage().persistent().has(&new_key) {
                panic!("DuplicateInvoiceRef");
            }
            env.storage().persistent().remove(&old_key);
            env.storage().persistent().set(&new_key, &target);
            env.storage()
                .persistent()
                .extend_ttl(&new_key, 100_000, 6_300_000);
        }
    }

    /// The payout receipt written when the milestone was confirmed, if any.
    ///
    /// Written by `confirm_milestone`, `batch_confirm_milestones`,
    /// `oracle_confirm_milestone`, `accept_partial_confirmation`,
    /// `force_confirm_milestone` and `close_engagement_at_end`. Milestones
    /// that reach `Resolved` through dispute arbitration have no receipt;
    /// their payout is reported by the `dispute_resolved` event. A
    /// re-confirmation after a replacement overwrites the receipt.
    pub fn get_milestone_receipt(
        env: Env,
        engagement_id: String,
        milestone_index: u32,
    ) -> Option<MilestoneReceipt> {
        env.storage()
            .persistent()
            .get(&DataKey3::MilestoneReceipt(engagement_id, milestone_index))
    }

    /// Store the milestone's payout receipt and emit
    /// `("milestone_payout", engagement_id)` with
    /// `(milestone_index, amount, confirmed_by, invoice_ref)`.
    /// `note_hash` is the company's optional confirmation note (issue #665).
    pub(crate) fn record_milestone_receipt(
        env: &Env,
        engagement_id: &String,
        milestone_index: u32,
        amount: i128,
        confirmed_by: Option<Address>,
        note_hash: Option<String>,
    ) {
        let invoice_ref: Option<String> = env.storage().persistent().get(
            &DataKey4::MilestoneInvoiceRef(engagement_id.clone(), milestone_index),
        );
        let receipt = MilestoneReceipt {
            milestone_index,
            confirmed_by: confirmed_by.clone(),
            confirmed_at_ledger: env.ledger().sequence(),
            payment: amount,
            invoice_ref: invoice_ref.clone(),
            note_hash,
            bonus: 0,
        };
        let key = DataKey3::MilestoneReceipt(engagement_id.clone(), milestone_index);
        env.storage().persistent().set(&key, &receipt);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);

        env.events().publish(
            (Symbol::new(env, "milestone_payout"), engagement_id.clone()),
            (milestone_index, amount, confirmed_by, invoice_ref),
        );
    }

    // ----------------------------------------------------------
    // ISSUE #572 — EXTERNAL REFERENCE ID
    // ----------------------------------------------------------

    /// Look up an engagement by the external (ATS / job-board) reference it
    /// was created with under `company`. After `transfer_company` the
    /// reference is found under the new company only. Mappings are kept
    /// after the engagement ends, so a reference stays reserved per company.
    pub fn get_engagement_by_external_ref(
        env: Env,
        company: Address,
        external_ref: String,
    ) -> Option<String> {
        env.storage()
            .persistent()
            .get(&DataKey4::ExternalRef(company, external_ref))
    }

    /// The external reference an engagement was created with, if any.
    pub fn get_engagement_external_ref(env: Env, engagement_id: String) -> Option<String> {
        env.storage()
            .persistent()
            .get(&DataKey4::EngagementExternalRef(engagement_id))
    }

    /// Validate `EngagementConfig::external_ref` at creation.
    ///
    /// # Panics
    /// - `"ExternalRefEmpty"` / `"ExternalRefTooLong"` — empty or over 64 characters.
    /// - `"DuplicateExternalRef"` — `company` already uses this reference.
    pub(crate) fn validate_external_ref(env: &Env, company: &Address, external_ref: &String) {
        if external_ref.is_empty() {
            panic!("ExternalRefEmpty");
        }
        if external_ref.len() > MAX_EXTERNAL_REF_LEN {
            panic!("ExternalRefTooLong");
        }
        if env
            .storage()
            .persistent()
            .has(&DataKey4::ExternalRef(company.clone(), external_ref.clone()))
        {
            panic!("DuplicateExternalRef");
        }
    }

    /// Index `external_ref` under `company` for `engagement_id`.
    pub(crate) fn index_external_ref(
        env: &Env,
        company: &Address,
        external_ref: &String,
        engagement_id: &String,
    ) {
        let key = DataKey4::ExternalRef(company.clone(), external_ref.clone());
        env.storage().persistent().set(&key, engagement_id);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
    }

    /// Re-index an engagement's external reference from `old_company` to
    /// `new_company` on `transfer_company`. A no-op for engagements without
    /// one.
    ///
    /// # Panics
    /// - `"DuplicateExternalRef"` — `new_company` already uses this reference
    ///   for a different engagement.
    pub(crate) fn reindex_external_ref(
        env: &Env,
        engagement_id: &String,
        old_company: &Address,
        new_company: &Address,
    ) {
        let external_ref: Option<String> = env
            .storage()
            .persistent()
            .get(&DataKey4::EngagementExternalRef(engagement_id.clone()));
        let external_ref = match external_ref {
            Some(r) => r,
            None => return,
        };
        if old_company == new_company {
            return;
        }
        let new_key = DataKey4::ExternalRef(new_company.clone(), external_ref.clone());
        if env.storage().persistent().has(&new_key) {
            panic!("DuplicateExternalRef");
        }
        env.storage()
            .persistent()
            .remove(&DataKey4::ExternalRef(old_company.clone(), external_ref.clone()));
        Self::index_external_ref(env, new_company, &external_ref, engagement_id);
    }

    // ----------------------------------------------------------
    // ISSUE #791 — EXTERNAL REFERENCE CHANGE BY MUTUAL CONSENT
    // ----------------------------------------------------------

    /// Company or recruiter side proposes a new external reference (issue #791).
    pub fn propose_external_ref_change(
        env: Env,
        proposer: Address,
        engagement_id: String,
        new_external_ref: String,
    ) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        proposer.require_auth();

        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        if Self::is_terminal_status(&engagement.status) {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }
        let proposed_by_company =
            if Self::is_authorized_company(&env, &proposer, &engagement.company) {
                true
            } else if Self::is_authorized_recruiter(&env, &proposer, &engagement.recruiter) {
                false
            } else {
                panic!("{}", ERR_UNAUTHORIZED);
            };
        if Self::get_engagement_external_ref(env.clone(), engagement_id.clone())
            == Some(new_external_ref.clone())
        {
            panic!("ExternalRefUnchanged");
        }
        Self::validate_external_ref(&env, &engagement.company, &new_external_ref);

        let expires_at_ledger = env
            .ledger()
            .sequence()
            .saturating_add(Self::get_amendment_ttl(env.clone()));
        let proposal = ExternalRefChangeProposal {
            proposer: proposer.clone(),
            proposed_by_company,
            new_external_ref: new_external_ref.clone(),
            expires_at_ledger,
        };
        let key = DataKey4::ExternalRefChange(engagement_id.clone());
        env.storage().persistent().set(&key, &proposal);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);

        env.events().publish(
            (Symbol::new(&env, "external_ref_change_proposed"), engagement_id),
            (proposer, new_external_ref, expires_at_ledger),
        );
    }

    /// The other side accepts a pending external reference change (issue #791).
    pub fn accept_external_ref_change(env: Env, acceptor: Address, engagement_id: String) {
        Self::assert_not_paused(&env);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        acceptor.require_auth();

        let key = DataKey4::ExternalRefChange(engagement_id.clone());
        let proposal: ExternalRefChangeProposal = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| panic!("NoExternalRefChangeProposal"));
        if env.ledger().sequence() > proposal.expires_at_ledger {
            panic!("ExternalRefChangeExpired");
        }

        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        if Self::is_terminal_status(&engagement.status) {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }
        let is_counterparty = if proposal.proposed_by_company {
            Self::is_authorized_recruiter(&env, &acceptor, &engagement.recruiter)
        } else {
            Self::is_authorized_company(&env, &acceptor, &engagement.company)
        };
        if !is_counterparty {
            panic!("{}", ERR_UNAUTHORIZED);
        }
        // The reference may have been taken since the proposal.
        let new_ref = proposal.new_external_ref;
        Self::validate_external_ref(&env, &engagement.company, &new_ref);

        let ref_key = DataKey4::EngagementExternalRef(engagement_id.clone());
        let old_ref: Option<String> = env.storage().persistent().get(&ref_key);
        if let Some(ref old) = old_ref {
            let old_key = DataKey4::ExternalRef(engagement.company.clone(), old.clone());
            let holder: Option<String> = env.storage().persistent().get(&old_key);
            if holder.as_ref() == Some(&engagement_id) {
                env.storage().persistent().remove(&old_key);
            }
        }
        Self::index_external_ref(&env, &engagement.company, &new_ref, &engagement_id);
        env.storage().persistent().set(&ref_key, &new_ref);
        env.storage()
            .persistent()
            .extend_ttl(&ref_key, 100_000, 6_300_000);
        env.storage().persistent().remove(&key);

        env.events().publish(
            (Symbol::new(&env, "external_ref_changed"), engagement_id),
            (old_ref, new_ref),
        );
    }

    /// Pending external reference change, if any (issue #791).
    pub fn get_external_ref_change_proposal(
        env: Env,
        engagement_id: String,
    ) -> Option<ExternalRefChangeProposal> {
        env.storage()
            .persistent()
            .get(&DataKey4::ExternalRefChange(engagement_id))
    }

    // ----------------------------------------------------------
    // ISSUE #661 — ATTESTER REGISTRY
    // ----------------------------------------------------------

    /// Admin registers (or re-scopes) an attester allowed to issue and clear
    /// verification badges within `scope`.
    ///
    /// # Events
    /// `("attester_added",)` with `(attester, scope)`.
    pub fn add_attester(env: Env, admin: Address, attester: Address, scope: AttesterScope) {
        Self::assert_admin(&env, &admin);
        let key = DataKey4::Attester(attester.clone());
        env.storage().persistent().set(&key, &scope);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
        env.events()
            .publish((Symbol::new(&env, "attester_added"),), (attester, scope));
    }

    /// Admin removes an attester. The attester immediately loses the ability
    /// to issue or clear badges.
    ///
    /// **Badges it already issued are not revoked automatically**: they stay
    /// valid until cleared individually or revoked in bulk with
    /// [`Self::revoke_attester_badges`].
    ///
    /// # Events
    /// `("attester_removed",)` with `attester`.
    pub fn remove_attester(env: Env, admin: Address, attester: Address) {
        Self::assert_admin(&env, &admin);
        env.storage()
            .persistent()
            .remove(&DataKey4::Attester(attester.clone()));
        env.events()
            .publish((Symbol::new(&env, "attester_removed"),), attester);
    }

    /// The scope of a registered attester, or `None` if not registered.
    pub fn get_attester_scope(env: Env, attester: Address) -> Option<AttesterScope> {
        env.storage()
            .persistent()
            .get(&DataKey4::Attester(attester))
    }

    /// A registered attester with `Recruiter` or `Both` scope sets or clears
    /// a recruiter's verification badge. Clearing works on any badge,
    /// whoever issued it.
    ///
    /// # Panics
    /// - `"AttesterNotAuthorized"` — caller is not a registered attester with
    ///   recruiter scope.
    ///
    /// # Events
    /// `("recruiter_attested", attester)` with `(recruiter, verified)`.
    pub fn attest_recruiter(env: Env, attester: Address, recruiter: Address, verified: bool) {
        attester.require_auth();
        Self::assert_attester_scope(&env, &attester, false);
        Self::write_recruiter_verification(&env, &recruiter, verified, &attester);
        Self::track_attester_badge(&env, &attester, &recruiter, false, verified);
        env.events().publish(
            (Symbol::new(&env, "recruiter_attested"), attester),
            (recruiter, verified),
        );
    }

    /// A registered attester with `Company` or `Both` scope sets or clears a
    /// company's verification badge. Clearing works on any badge, whoever
    /// issued it.
    ///
    /// # Panics
    /// - `"AttesterNotAuthorized"` — caller is not a registered attester with
    ///   company scope.
    ///
    /// # Events
    /// `("company_attested", attester)` with `(company, verified)`.
    pub fn attest_company(env: Env, attester: Address, company: Address, verified: bool) {
        attester.require_auth();
        Self::assert_attester_scope(&env, &attester, true);
        Self::write_company_verification(&env, &company, verified, &attester);
        Self::track_attester_badge(&env, &attester, &company, true, verified);
        env.events().publish(
            (Symbol::new(&env, "company_attested"), attester),
            (company, verified),
        );
    }

    /// Who issued a recruiter's current verification badge. `None` when the
    /// recruiter is not verified, or was verified before issuer records
    /// existed.
    pub fn get_recruiter_verification(env: Env, recruiter: Address) -> Option<VerificationRecord> {
        env.storage()
            .persistent()
            .get(&DataKey4::RecruiterVerification(recruiter))
    }

    /// Who issued a company's current verification badge, or `None`.
    pub fn get_company_verification(env: Env, company: Address) -> Option<VerificationRecord> {
        env.storage()
            .persistent()
            .get(&DataKey4::CompanyVerification(company))
    }

    /// Admin revokes every badge still attributed to `attester`, recruiter
    /// and company alike. Works whether or not the attester is still
    /// registered. Badges another issuer has since re-issued are left alone.
    /// Returns the number of badges revoked.
    ///
    /// # Events
    /// `("attester_badges_revoked",)` with `(attester, revoked_count)`.
    pub fn revoke_attester_badges(env: Env, admin: Address, attester: Address) -> u32 {
        Self::assert_admin(&env, &admin);
        let mut revoked: u32 = 0;

        let recruiters_key = DataKey4::AttesterRecruiterBadges(attester.clone());
        let recruiters: Vec<Address> = env
            .storage()
            .persistent()
            .get(&recruiters_key)
            .unwrap_or_else(|| Vec::new(&env));
        for recruiter in recruiters.iter() {
            let record: Option<VerificationRecord> = env
                .storage()
                .persistent()
                .get(&DataKey4::RecruiterVerification(recruiter.clone()));
            if record.map(|r| r.issuer == attester).unwrap_or(false) {
                Self::write_recruiter_verification(&env, &recruiter, false, &attester);
                revoked += 1;
            }
        }
        env.storage().persistent().remove(&recruiters_key);

        let companies_key = DataKey4::AttesterCompanyBadges(attester.clone());
        let companies: Vec<Address> = env
            .storage()
            .persistent()
            .get(&companies_key)
            .unwrap_or_else(|| Vec::new(&env));
        for company in companies.iter() {
            let record: Option<VerificationRecord> = env
                .storage()
                .persistent()
                .get(&DataKey4::CompanyVerification(company.clone()));
            if record.map(|r| r.issuer == attester).unwrap_or(false) {
                Self::write_company_verification(&env, &company, false, &attester);
                revoked += 1;
            }
        }
        env.storage().persistent().remove(&companies_key);

        env.events().publish(
            (Symbol::new(&env, "attester_badges_revoked"),),
            (attester, revoked),
        );
        revoked
    }

    // ----------------------------------------------------------
    // ISSUE #784 — RECRUITER SPECIALIZATION TAGS
    // ----------------------------------------------------------

    /// A recruiter replaces their own job-category specialization tags. An
    /// empty `tags` vector clears them. Uses the same limits as arbiter tags
    /// (`MAX_ARBITER_SPECIALIZATIONS`). The per-tag index read by
    /// [`Self::get_recruiters_by_specialization`] is kept in step.
    ///
    /// # Panics
    /// - `"TooManySpecializations"` — more than `MAX_ARBITER_SPECIALIZATIONS` tags.
    /// - `"DuplicateSpecialization"` — the same tag appears more than once.
    ///
    /// # Events
    /// Emits `("recruiter_specializations_set",)` with `(recruiter, tags)`.
    pub fn set_recruiter_specializations(env: Env, recruiter: Address, tags: Vec<Symbol>) {
        recruiter.require_auth();
        if tags.len() > MAX_ARBITER_SPECIALIZATIONS {
            panic!("TooManySpecializations");
        }
        for i in 0..tags.len() {
            let tag = tags.get(i).unwrap();
            for j in (i + 1)..tags.len() {
                if tags.get(j).unwrap() == tag {
                    panic!("DuplicateSpecialization");
                }
            }
        }

        let key = DataKey4::RecruiterSpecializations(recruiter.clone());
        let old: Vec<Symbol> = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| Vec::new(&env));
        for tag in old.iter() {
            if !tags.contains(&tag) {
                Self::remove_from_specialization_index(&env, &tag, &recruiter);
            }
        }
        for tag in tags.iter() {
            if !old.contains(&tag) {
                Self::add_to_specialization_index(&env, &tag, &recruiter);
            }
        }

        if tags.is_empty() {
            env.storage().persistent().remove(&key);
        } else {
            env.storage().persistent().set(&key, &tags);
            env.storage()
                .persistent()
                .extend_ttl(&key, 100_000, 6_300_000);
        }
        env.events().publish(
            (Symbol::new(&env, "recruiter_specializations_set"),),
            (recruiter, tags),
        );
    }

    /// Return a recruiter's specialization tags, or an empty vector when none
    /// are set.
    pub fn get_recruiter_specializations(env: Env, recruiter: Address) -> Vec<Symbol> {
        env.storage()
            .persistent()
            .get(&DataKey4::RecruiterSpecializations(recruiter))
            .unwrap_or_else(|| Vec::new(&env))
    }

    /// Return one page of recruiters tagged with `tag`, in the order they were
    /// first tagged. `page` is 0-indexed. With `verified_only` set, only
    /// recruiters whose verification badge is currently set are returned, and
    /// paging applies after that filter. A `page_size` of 0, or a page past the
    /// end, returns an empty vector.
    pub fn get_recruiters_by_specialization(
        env: Env,
        tag: Symbol,
        verified_only: bool,
        page: u32,
        page_size: u32,
    ) -> Vec<Address> {
        let mut out: Vec<Address> = Vec::new(&env);
        if page_size == 0 {
            return out;
        }
        let indexed: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey4::SpecializationIndex(tag))
            .unwrap_or_else(|| Vec::new(&env));
        let mut matched: Vec<Address> = Vec::new(&env);
        for recruiter in indexed.iter() {
            if !verified_only || Self::is_recruiter_verified(env.clone(), recruiter.clone()) {
                matched.push_back(recruiter);
            }
        }

        let start = page.saturating_mul(page_size);
        let end = start.saturating_add(page_size).min(matched.len());
        for i in start..end {
            out.push_back(matched.get(i).unwrap());
        }
        out
    }

    /// Add `recruiter` to the index for `tag` if it is not already there.
    fn add_to_specialization_index(env: &Env, tag: &Symbol, recruiter: &Address) {
        let key = DataKey4::SpecializationIndex(tag.clone());
        let mut list: Vec<Address> = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| Vec::new(env));
        if !list.contains(recruiter) {
            list.push_back(recruiter.clone());
        }
        env.storage().persistent().set(&key, &list);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);
    }

    /// Remove `recruiter` from the index for `tag`, dropping the entry when
    /// it becomes empty.
    fn remove_from_specialization_index(env: &Env, tag: &Symbol, recruiter: &Address) {
        let key = DataKey4::SpecializationIndex(tag.clone());
        let mut list: Vec<Address> = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| Vec::new(env));
        if let Some(index) = list.first_index_of(recruiter) {
            list.remove(index);
        }
        if list.is_empty() {
            env.storage().persistent().remove(&key);
        } else {
            env.storage().persistent().set(&key, &list);
            env.storage()
                .persistent()
                .extend_ttl(&key, 100_000, 6_300_000);
        }
    }

    /// Panic with `"AttesterNotAuthorized"` unless `attester` is registered
    /// with a scope covering companies (`for_company`) or recruiters.
    fn assert_attester_scope(env: &Env, attester: &Address, for_company: bool) {
        let scope: Option<AttesterScope> = env
            .storage()
            .persistent()
            .get(&DataKey4::Attester(attester.clone()));
        let allowed = match scope {
            Some(AttesterScope::Both) => true,
            Some(AttesterScope::Company) => for_company,
            Some(AttesterScope::Recruiter) => !for_company,
            None => false,
        };
        if !allowed {
            panic!("AttesterNotAuthorized");
        }
    }

    /// Set or clear a recruiter's badge: the legacy boolean flag read by
    /// `is_recruiter_verified` plus the issuer record.
    pub(crate) fn write_recruiter_verification(
        env: &Env,
        recruiter: &Address,
        verified: bool,
        issuer: &Address,
    ) {
        let flag_key = DataKey2::RecruiterVerified(recruiter.clone());
        let record_key = DataKey4::RecruiterVerification(recruiter.clone());
        if verified {
            let record = VerificationRecord {
                issuer: issuer.clone(),
                issued_at_ledger: env.ledger().sequence(),
            };
            env.storage().persistent().set(&flag_key, &true);
            env.storage().persistent().set(&record_key, &record);
            env.storage()
                .persistent()
                .extend_ttl(&flag_key, 100_000, 6_300_000);
            env.storage()
                .persistent()
                .extend_ttl(&record_key, 100_000, 6_300_000);
        } else {
            env.storage().persistent().remove(&flag_key);
            env.storage().persistent().remove(&record_key);
        }
    }

    /// Set or clear a company's badge (the issuer record doubles as the flag).
    pub(crate) fn write_company_verification(
        env: &Env,
        company: &Address,
        verified: bool,
        issuer: &Address,
    ) {
        let key = DataKey4::CompanyVerification(company.clone());
        if verified {
            let record = VerificationRecord {
                issuer: issuer.clone(),
                issued_at_ledger: env.ledger().sequence(),
            };
            env.storage().persistent().set(&key, &record);
            env.storage()
                .persistent()
                .extend_ttl(&key, 100_000, 6_300_000);
        } else {
            env.storage().persistent().remove(&key);
            // Clearing a badge also clears any admin-set expiring flag
            // (issue #660) so `is_company_verified` agrees.
            env.storage()
                .persistent()
                .remove(&DataKey4::CompanyVerified(company.clone()));
            env.storage()
                .persistent()
                .remove(&DataKey4::CompanyVerificationExpiry(company.clone()));
        }
    }

    /// Keep the attester's list of issued badges in step: add `subject` when
    /// verifying, drop it when the attester clears it.
    fn track_attester_badge(
        env: &Env,
        attester: &Address,
        subject: &Address,
        is_company: bool,
        verified: bool,
    ) {
        let key = if is_company {
            DataKey4::AttesterCompanyBadges(attester.clone())
        } else {
            DataKey4::AttesterRecruiterBadges(attester.clone())
        };
        let mut subjects: Vec<Address> = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| Vec::new(env));
        let position = subjects.first_index_of(subject);
        match (verified, position) {
            (true, None) => subjects.push_back(subject.clone()),
            (false, Some(i)) => {
                subjects.remove(i);
            }
            _ => return,
        }
        if subjects.is_empty() {
            env.storage().persistent().remove(&key);
        } else {
            env.storage().persistent().set(&key, &subjects);
            env.storage()
                .persistent()
                .extend_ttl(&key, 100_000, 6_300_000);
        }
    }
}
