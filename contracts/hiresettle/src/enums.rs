//! Contract enums (`#[contracttype]`), including the `DataKey`/`DataKey2`
//! storage key space.
//!
//! The storage-key enums (`ConfigKey`, `DataKey`, `ExtKey`, `DataKey2`–`4`)
//! are `#[contracttype(export = false)]`: they never appear in a contract
//! function's interface, so leaving them (and their variant docs) out of the
//! contract spec keeps the wasm under the CI size budget. Their storage
//! encoding is unchanged.

use soroban_sdk::{contracttype, Address, BytesN, String, Symbol};

/// Lifecycle state of a single milestone.
#[contracttype]
#[derive(Clone, PartialEq, Debug)]
pub enum MilestoneStatus {
    /// Retention milestones start here; `unlock_milestone` moves them to `Pending`
    /// once the required ledger window has elapsed.
    Locked,
    /// The milestone is open: the recruiter may submit a proof hash.
    Pending,
    /// The recruiter has submitted a proof hash; the company must now confirm or raise a dispute.
    ProofSubmitted,
    /// The company confirmed the proof; payment has been released to the recruiter.
    Confirmed,
    /// The company raised a dispute; arbiters must vote before the milestone can progress.
    Disputed,
    /// Arbiters voted to approve the milestone payment (dispute resolved in recruiter's favour).
    /// The milestone counts as done for the purposes of completing the engagement.
    Resolved,
}
/// Category of an [`crate::TimelineEntry`] returned by
/// `get_engagement_timeline` (issue #501). When entries share a ledger they
/// are ordered by this declaration order.
#[contracttype]
#[derive(Clone, PartialEq, Debug)]
pub enum TimelineKind {
    /// An accepted co-recruiter split amendment (`get_split_amendment_log`).
    Amendment,
    /// A replacement request (`get_replacement_record` / `get_replacement_reason`).
    Replacement,
    /// Reserved for milestone deadline extensions. Nothing records extensions
    /// in this contract version, so no entry of this kind is produced yet.
    Extension,
    /// A dispute raised on a milestone (`get_dispute_history`).
    Dispute,
    /// An engagement status transition (`get_status_history`).
    StatusChange,
    /// An engagement note (`get_engagement_notes`, issue #778).
    Note,
}
/// Who must act next on an engagement, as returned in a
/// [`crate::NextAction`] by `get_next_action` (issue #556).
#[contracttype]
#[derive(Clone, PartialEq, Debug)]
pub enum ActorRole {
    /// The engagement's company (or its registered co-signer).
    Company,
    /// The recruiter side: the primary recruiter, its co-signer, or — for a
    /// split amendment the primary recruiter proposed — the co-recruiter.
    Recruiter,
    /// A panel arbiter, or the super arbiter (panel) on an escalated dispute.
    Arbiter,
    /// Anyone — the step is a permissionless keeper call.
    Anyone,
}
/// The contract call a [`crate::NextAction`] points at (issue #556).
#[contracttype]
#[derive(Clone, PartialEq, Debug)]
pub enum ActionKind {
    /// `unlock_milestone` on a `Locked` retention milestone.
    UnlockMilestone,
    /// `submit_proof` / `submit_proof_root` on a `Pending` milestone.
    SubmitProof,
    /// `confirm_milestone` (or `raise_dispute`) on a `ProofSubmitted` milestone.
    ConfirmMilestone,
    /// `cast_arbiter_vote` / `cast_arbiter_split_vote` on a `Disputed` milestone.
    CastArbiterVote,
    /// `escalate_dispute` once a dispute has outlived its window.
    EscalateDispute,
    /// `super_arbiter_resolve` on an escalated dispute.
    ResolveEscalation,
    /// `resolve_escalation_timeout` once the super arbiter missed its deadline.
    ResolveEscalationTimeout,
    /// `force_confirm_milestone` once the company let the confirm window lapse.
    ForceConfirm,
    /// Accept (or reject) a pending proposal: a recruiter transfer, a dispute
    /// window override, a split amendment, or a recruiter exit request.
    AcceptProposal,
    /// Attach dispute evidence; the evidence window is still open (issue #657).
    AwaitingEvidence,
}
/// Distinguishes the two business-logic types of milestones.
#[contracttype]
#[derive(Clone, PartialEq)]
pub enum MilestoneKind {
    /// Triggered by the recruiter placing a candidate (offer accepted).
    /// Starts `Pending` so the recruiter can submit proof immediately.
    Placement,
    /// Triggered by the candidate remaining employed past a time gate.
    /// Starts `Locked`; `unlock_milestone` moves it to `Pending` once
    /// `env.ledger().sequence() >= valid_after_ledger`.
    Retention,
    /// Recurring retainer instalment (issue #674). Starts `Pending`, unlocks
    /// automatically every `interval_ledgers`, and is claimed by the recruiter
    /// without proof. Cannot be disputed after a claim.
    Retainer(u32),
    /// Shortlist delivered before any placement (issue #754). The `u32` is the
    /// minimum number of candidates the proof's Merkle root must commit to.
    /// Starts `Pending`, is proven with `submit_proof_root`, and is confirmed
    /// and disputed like a Placement milestone.
    Shortlist(u32),
    /// Retainer with a fixed instalment count agreed up front (issue #802).
    /// Behaves like [`MilestoneKind::Retainer`], except the milestone's share
    /// is split evenly across `max_instalments` instalments (rounding dust is
    /// paid with the last one) and the milestone becomes `Confirmed` on its
    /// own after the final instalment is claimed. Appended after `Retainer`
    /// so existing stored milestones keep their encoding.
    FixedRetainer(crate::RetainerSchedule),
}

impl MilestoneKind {
    /// `(interval_ledgers, max_instalments)` for either retainer kind, or
    /// `None` for a non-retainer milestone. `max_instalments` is `None` for an
    /// unbounded [`MilestoneKind::Retainer`].
    pub(crate) fn retainer_terms(&self) -> Option<(u32, Option<u32>)> {
        match self {
            MilestoneKind::Retainer(interval) => Some((*interval, None)),
            MilestoneKind::FixedRetainer(schedule) => {
                Some((schedule.interval_ledgers, Some(schedule.max_instalments)))
            }
            _ => None,
        }
    }

    /// Whether this is a retainer milestone of either kind (issues #674, #802).
    pub(crate) fn is_retainer(&self) -> bool {
        self.retainer_terms().is_some()
    }
}
/// Top-level lifecycle state of an engagement.
#[contracttype]
#[derive(Clone, PartialEq, Debug)]
pub enum EngagementStatus {
    /// The engagement is active and milestones can be submitted, confirmed,
    /// disputed, or otherwise progressed through the normal workflow.
    Active,

    /// All milestones have reached either `Confirmed` or `Resolved` and the
    /// full engagement fee has been released to the recruiter.
    ///
    /// Terminal state — no further state transitions are possible.
    Completed,

    /// The engagement was mutually cancelled by the company and recruiter
    /// before completion. Any unreleased escrow has been refunded to the
    /// company.
    ///
    /// Terminal state.
    Cancelled,

    /// The company requested a replacement candidate after a previously
    /// accepted placement. The placement milestone is reset to `Pending`
    /// while the recruiter searches for a replacement. Once new placement
    /// proof is submitted, the engagement returns to `Active`.
    ReplacementRequested,

    /// The recruiter has requested an early exit from the engagement.
    /// The company must either accept the request (which cancels the
    /// engagement and refunds any unreleased escrow) or reject it,
    /// returning the engagement to `Active`.
    ExitRequested,

    /// The engagement exceeded the configured inactivity timeout and was
    /// closed through `expire_engagement`. Any unreleased escrow was
    /// refunded to the company.
    ///
    /// Terminal state.
    Expired,

    /// Created with `EngagementConfig::require_recruiter_acceptance`
    /// (issue #569): escrow is locked but the recruiter has not yet agreed to
    /// the terms. `accept_engagement` moves it to `Active`; `withdraw_offer`
    /// refunds the company and moves it to `Cancelled`. No milestone action is
    /// accepted while the engagement is in this state. Counts against the
    /// company and recruiter active-engagement caps.
    Offered,
}
/// Discriminator for a single admin-configurable scalar setting, nested inside
/// `DataKey::Config` so each setting is still its own distinct storage key.
/// Grouped into one wrapper variant to keep `DataKey` itself under the
/// contract-spec union case limit of 50 (soroban_sdk's `ScSpecUdtUnionV0`).
#[contracttype(export = false)]
#[derive(Clone)]
pub enum ConfigKey {
    // Admin-configurable proof resubmission cooldown in ledgers (default 2 880).
    ProofCooldown,
    // Admin-configurable ledgers-per-day constant (issue #41).
    LedgersPerDay,
    // Admin-configurable confirm window in ledgers (default 86_400 — ~5 days).
    ConfirmWindow,
    // Admin-configurable dispute window in ledgers (default 51_840 — ~3 days).
    DisputeWindow,
    // Minimum engagement amount in stroops to prevent dust engagements (issue #17).
    MinEngagementAmount,
    // Admin-configurable upgrade time-lock duration in ledgers (issue #69, default 17_280).
    UpgradeLockDuration,
    // Admin-configurable max proof hash length in characters (issue #68, default 200).
    MaxProofHashLength,
    // Arbiter fee in basis points (0–200, max 2%) deducted from payout on dispute approval (issue #52).
    ArbiterFee,
    // Admin-configurable maximum simultaneous active engagements per company (default 50).
    MaxActivePerCompany,
    // Admin-configurable maximum number of replacements allowed per engagement (issue #31, default 3).
    MaxReplacements,
    // Admin-configured referral discount in basis points (issue #251).
    ReferralDiscountBps,
    // Admin-configurable deadline, in ledgers, for the super-arbiter to
    // resolve an escalated dispute before it auto-resolves in the
    // recruiter's favor (issue #318, default `DEFAULT_SUPER_ARBITER_RESPONSE_WINDOW_LEDGERS`).
    SuperArbiterResponseWindow,
    // Per-token minimum engagement amount overrides (issue #366), stored as a
    // single `Map<Address, i128>` blob keyed by token SAC address. A token
    // with no entry here falls back to the admin-wide `MinEngagementAmount`.
    // Addresses this decimals-agnostic gap without a new `DataKey` variant
    // per token (see the note on `add_allowed_token`, issue #175).
    TokenMinAmounts,
    // Admin-configurable recruiter no-show deadline in ledgers (issue #465).
    // `0` (the default) disables `trigger_no_show` entirely.
    NoShowDeadline,
    // Trusted swap-adapter contract address for recruiter payout token
    // conversion (issue #458).
    SwapAdapter,
    // Rating-based proof cooldown discount curve (issue #470).
    ProofCooldownDiscount,
    // Fraction of a recruiter bond forfeited on unresolved rejections,
    // in basis points (issue #459). Default 10_000 (100 %).
    BondForfeitBps,
    // TTL in ledgers for amendment / split-amendment proposals
    // (default 17_280 ≈ 1 day).
    AmendmentTTL,
    // Portion of each platform fee credited as company rebate (issue #475).
    FeeRebateBps,
    // Emergency pause vote window in ledgers (issue #474).
    EmergencyVoteWindow,
    // Minimum quorum-to-panel-size ratio, in basis points, enforced by
    // `create_engagement` (issue #502). Default 0 (no minimum).
    MinQuorumRatioBps,
    // Grace period in ledgers before the same proposer may re-propose on the
    // same milestone after a rejection (issue #496, default 0 for no cooldown).
    AmendmentReproposalCooldown,
    // Maximum dispute cycles per milestone (issue #481). Absent ⇒ unlimited.
    MaxDisputeCycles,
    // Admin-wide cap on a recruiter's active engagements (issue #482).
    // Absent or `0` ⇒ unlimited.
    MaxActivePerRecruiter,
    // Ledgers a scheduled platform-fee change must wait before
    // `apply_scheduled_fee` can apply it (issue #541). Absent or `0` ⇒
    // `set_platform_fee` applies immediately.
    FeeChangeDelay,
    // Share of each collected platform fee, in basis points, paid to the
    // engagement's recognised referrer instead of the treasury (issue #543).
    // Absent or `0` ⇒ the whole fee goes to the treasury.
    ReferrerFeeShareBps,
    /// Admin cap, in basis points, on the candidate referrer share an
    /// engagement may grant (issue #752). Absent or `0` ⇒ no candidate referrers.
    MaxCandidateReferralBps,
    /// Recency-weighted rating half-life in ledgers (issue #596). 0 ⇒ no decay.
    WeightedRatingHalfLife,
    // When true, the proof cooldown discount uses the recency-weighted
    // rating instead of the lifetime average (issue #596).
    CooldownUsesRecentRating,
    // Ledgers arbiters have to vote after a dispute is raised (issue #560).
    // 0 (the default) disables `enforce_vote_deadline`.
    ArbiterVoteDeadline,
    // When true, panel votes must be committed and revealed (issue #656).
    CommitRevealVoting,
    // Length of the commit phase in ledgers, measured from dispute raise
    // (issue #656). `0` disables commit-reveal entirely.
    CommitPhaseLedgers,
    // Ledgers after a dispute is raised during which arbiters may not vote,
    // while both parties may attach evidence (issue #657). Default 0.
    EvidenceWindowLedgers,
    // TTL in ledgers for pending config change proposals
    // (default `DEFAULT_CONFIG_CHANGE_TTL`).
    ConfigChangeTTL,
    // Quarantine escape delay in ledgers (issue #590). `0` (the default)
    // disables `emergency_exit`.
    PauseEscapeDelay,
    // Ownership window, in ledgers, for candidate commitments (issue #675).
    // `0` disables ownership tracking entirely.
    CandidateOwnershipWindow,
    // Maximum remaining escrow (in stroops) refunded to the company when an
    // engagement completes (issue #673). `0` disables dust sweeps.
    DustThreshold,
    // Ledger at which an engagement was last (re-)paused via
    // `pause_engagement` (issue #590). Cleared by `unpause_engagement`
    // so unpausing resets the escape timer.
    QuarantineStartedAt(String),
    // Role of a company team member, scoped to `(company, member)`
    // (issue #575). Absent means the address is not a team member.
    CompanyMember(Address, Address),
    /// Engagement IDs a scoped company team member may act on (issue #779).
    /// Absent means the member has company-wide access.
    CompanyMemberScope(Address, Address),
    /// Per-function pause flag for `fn_id` (issue #589). Present and `true`
    /// means the entry point is paused; absent means it runs normally.
    FunctionPaused(u32),
    // Admin-wide maximum engagement amount in stroops; `0` disables the cap
    // (issue #680).
    MaxEngagementAmount,
    // Per-token maximum engagement amount overrides (issue #680); an absent
    // entry means the admin-wide `MaxEngagementAmount` applies.
    TokenMaxAmounts,
    // Per-token TVL cap in stroops (issue #679); an absent entry means
    // unlimited.
    TokenTvlCaps,
    // Per-token maximum allowed outflow in stroops (issue #690); an absent
    // entry means unlimited (no breaker).
    TokenOutflowLimits,
    /// Ledgers after a dispute is raised within which the recruiter must
    /// attach evidence, before the company may claim a default judgment
    /// (issue #775). `0` (the default) disables `claim_default_judgment`.
    DisputeResponseLedgers,
    /// Fraction of the remaining escrow a recruiter bond must keep covering,
    /// in basis points (issue #763). Bond above this is releasable via
    /// `release_excess_bond`. Default 10_000 (100 %).
    BondRatioBps,
    /// Ledgers after an engagement completes during which its company may
    /// rate the recruiter (issue #768). `0` (the default) ⇒ unlimited.
    RatingWindowLedgers,
    /// Penalty, in basis points of the milestone gross, that the company pays
    /// the recruiter when a `ProofSubmitted` milestone is confirmed after the
    /// confirm window (issue #747). `0` (the default) disables it.
    LateConfirmPenaltyBps,
    /// When true, value-weighted recruiter ratings use engagement value.
    WeightRatingsByValue,
    /// Maximum rating value weight in token units; 0 means no cap.
    RatingValueWeightCap,
    /// Grace period for the company's one-time rating edit.
    RatingEditGraceLedgers,
    /// When true, arbiter fees go only to voters matching the resolution.
    ArbiterFeeMajorityOnly,
    /// Maximum split-vote distance from the resolved split that earns a fee.
    ArbiterSplitFeeTolerance,
    /// Mediator fee in basis points deducted from accepted settlements.
    MediatorFeeBps,
}

/// Role of a company team member (issue #575): which company-gated actions
/// the member may perform on any engagement of that company.
#[contracttype]
#[derive(Clone, PartialEq, Debug)]
pub enum CompanyMemberRole {
    /// May call `confirm_milestone` / `batch_confirm_milestones`.
    Confirmer,
    /// May call `raise_dispute` / `batch_raise_dispute`.
    Disputer,
}
/// What an attester may verify (issue #661).
#[contracttype]
#[derive(Clone, PartialEq, Debug)]
pub enum AttesterScope {
    /// May set or clear recruiter verification only.
    Recruiter,
    /// May set or clear company verification only.
    Company,
    /// May set or clear both recruiter and company verification.
    Both,
}
/// Contract storage key space. Instance keys reset between transactions;
/// persistent keys survive across ledgers.
#[contracttype(export = false)]
pub enum DataKey {
    // Full engagement record stored by engagement_id (persistent).
    Engagement(String),
    // Current admin address (instance).
    Admin,
    // Pending arbiter succession nomination for an engagement.
    PendingArbiter(String),
    // Platform fee configuration — basis points and treasury address (persistent).
    PlatformFee,
    // Whether the contract is currently paused (persistent).
    Paused,
    // Pending admin transfer nomination address (persistent).
    PendingAdmin,
    // Proposed new recruiter address awaiting company acceptance (issue #44).
    ProposedRecruiterTransfer(String),
    // Ledger at which the last proof was submitted for (engagement_id, milestone_index).
    LastProofAt(String, u32),
    // Running vote tally for a disputed (engagement_id, milestone_index).
    ArbiterVotes(String, u32),
    // Total number of engagements ever created (issue #34).
    EngagementCount,
    // Per-company ordered list of engagement IDs (issue #35).
    CompanyEngagements(Address),
    // Per-recruiter ordered list of engagement IDs (issue #36).
    RecruiterEngagements(Address),
    // Allowlist of accepted token SAC addresses (issue #26).
    AllowedTokens,
    // Whether the token allowlist is enabled (issue #26).
    AllowlistEnabled,
    // Dispute reason string stored per (engagement_id, milestone_index) (issue #50).
    DisputeReason(String, u32),
    // Structured reason code stored per (engagement_id, replacement_index)
    // when a company calls `request_replacement` (issue #51). Indexed from 0.
    ReplacementReason(String, u32),
    // Number of replacements ever requested for an engagement (issue #51).
    // Acts as the next replacement_index when incremented.
    ReplacementCount(String),
    // Contract version string (e.g. "0.2.0") for deployment verification (issue #16).
    Version,
    // Pending contract WASM upgrade proposal (issue #69).
    PendingUpgrade,
    // Set to true once admin has permanently renounced their role (issue #59).
    AdminRenounced,
    // Per-company count of currently active (non-terminal) engagements.
    CompanyActiveCount(Address),
    // Optional co-signer address authorized to perform company-gated actions (issue #254).
    CompanyCosigner(Address),
    // Optional co-signer address authorized to perform recruiter-gated actions
    // (issue #257, recruiter mirror of issue #254).
    RecruiterCosigner(Address),
    // Fee tiers for tiered platform fee (issue #250).
    FeeTiers,
    // Admin-configurable super-arbiter address for tie-breaking escalated
    // disputes (issue #246).
    SuperArbiter,
    // Ledger at which a dispute was raised for (engagement_id, milestone_index),
    // used to determine when the dispute window has elapsed (issue #246).
    DisputeRaisedAt(String, u32),
    // Whether a disputed (engagement_id, milestone_index) has been auto-escalated
    // to the super arbiter (issue #246).
    EscalatedDispute(String, u32),
    // Per-tag index mapping tag string to list of engagement IDs (issue #248, #249).
    TagEngagements(String),
    // Set once a `milestone_due_soon` event has been emitted for
    // (engagement_id, milestone_index), so the notification fires at most once
    // per unlock deadline (issue #241).
    DueSoonNotified(String, u32),
    // Whether a single engagement is quarantined by the admin (issue #239).
    // Independent of the global `Paused` flag.
    EngagementPaused(String),
    // Reason string supplied by the admin when quarantining an engagement
    // via `pause_engagement` (issue #327). Overwritten on each re-pause;
    // not cleared by `unpause_engagement`, so the last reason stays
    // queryable as an audit trail. Absent for engagements never paused.
    EngagementPauseReason(String),
    // Global ordered list of every engagement ID ever created (issue #237).
    // Backs `get_engagement_ids_by_status`.
    AllEngagements,
    // Admin-configured list of recognised referrer addresses (issue #251).
    Referrers,
    // Wraps a `ConfigKey` so every admin-tunable scalar setting shares one
    // `DataKey` variant instead of each needing its own. See `ConfigKey`.
    Config(ConfigKey),
    // Ledger at which a disputed (engagement_id, milestone_index) was
    // escalated to the super arbiter, used to measure the response
    // deadline before it auto-resolves in the recruiter's favor (issue #318).
    EscalatedAt(String, u32),
    // Total number of disputes concluded via the super-arbiter escalation
    // path — either by an explicit `super_arbiter_resolve` call or by
    // `resolve_escalation_timeout` (issue #317).
    SuperArbiterResolutionCount,
    // Whether the platform fee has been waived (zeroed) for a specific
    // engagement by the admin (issue #335). When `true`, every milestone
    // payout on this engagement skips platform-fee collection entirely.
    FeeWaived(String),
    // Ledger at which a Placement milestone last (re-)entered `Pending` for
    // (engagement_id, milestone_index) after creation — set when a
    // replacement resets it or a dispute rejects its proof (issue #465).
    // Absent means it has been `Pending` since `created_at_ledger`.
    MilestonePendingSince(String, u32),
    // Running total of milestone shares forfeited by `trigger_no_show` on an
    // engagement and not yet refunded to the company (issue #465).
    NoShowForfeited(String),
    // Vesting record for a streamed milestone payout on
    // (engagement_id, milestone_index) (issue #466).
    StreamedPayout(String, u32),
    // Admin-curated pool of arbiters that
    // `create_engagement_with_random_arbiters` draws panels from (issue #467).
    ArbiterPool,
    // Historical dispute-response record for an arbiter address (issue #468).
    ArbiterStats(Address),
    // Nested storage keys that would otherwise push `DataKey` past the
    // Soroban union case limit of 50. See [`ExtKey`].
    Ext(ExtKey),
    // Emergency M-of-N signer set and threshold (issue #474). Lives on
    // `DataKey` because `DataKey2` is at the 50-variant union limit.
    EmergencySigners,
    // Active emergency signer rotation vote.
    EmergencySignerRotationVote,
    // On-chain storage layout version, stamped by `init` and advanced by
    // `migrate` (issue #693).
    StorageSchemaVersion,
    // Emergency-signer veto tally for the pending WASM upgrade (issue #691).
    UpgradeVetoTally,
}

/// Lifecycle status of an allowlisted token (issue #681): `Allowed` while the
/// token is fully usable, `Deprecated(sunset_ledger)` while it winds down —
/// new engagements are blocked immediately and top-ups are blocked after the
/// sunset ledger — and `Removed` once it leaves the allowlist entirely.
#[contracttype]
#[derive(Clone, PartialEq, Debug)]
pub enum TokenStatus {
    /// Token is allowlisted and accepting new engagements.
    Allowed,
    /// Token is being wound down; new engagements are blocked immediately and
    /// top-ups are blocked after `sunset_ledger`.
    Deprecated(u32),
    /// Token has been removed from the allowlist.
    Removed,
}

/// Secondary storage-key space nested under [`DataKey::Ext`] so the primary
/// `DataKey` enum stays within Soroban's 50-variant union limit.
#[contracttype(export = false)]
#[derive(Clone)]
pub enum ExtKey {
    // Accumulated star ratings received by a recruiter (issue #470).
    RecruiterRating(Address),
    // Set once a completed engagement has been rated (issue #470).
    EngagementRated(String),
    // Pending dispute-window override proposal (issue #469).
    DisputeWindowProposal(String),
    // Accepted per-engagement dispute-window override (issue #469).
    DisputeWindowOverride(String),
    // Recruiter preferred payout token (issue #458).
    RecruiterPayoutToken(Address),
    // Escrowed recruiter collateral bond (issue #459).
    RecruiterBond(String),
    // Shared arbiter panel for an engagement bundle (issue #464).
    Bundle(String),
    // Engagement IDs belonging to a bundle (issue #464).
    BundleEngagements(String),
    // Split-vote tally for a disputed milestone (issue #462).
    ArbiterSplitVotes(String, u32),
    // Whether split voting is enabled for an engagement (issue #462).
    SplitVotingEnabled(String),
    // Milestone share withheld by split-vote resolutions (issue #462).
    SplitWithheld(String),
    // Standing vote delegate for (engagement_id, arbiter) (issue #463).
    ArbiterVoteDelegate(String, Address),
    /// Temporary proof-submission delegate for a recruiter: `(delegate, until_ledger)`.
    RecruiterDelegate(Address),
    /// Recruiters belonging to a registered agency account (issue #783).
    AgencyMembers(Address),
    /// The single agency a recruiter belongs to, if any (issue #783).
    RecruiterAgency(Address),
    /// Address authorized to pause/unpause the contract (role-based admin).
    Pauser,
    // Address authorized to manage platform fees and treasuries (role-based admin).
    FeeManager,
    // Address authorized to manage the arbiter pool (role-based admin).
    ArbiterPoolManager,
}

/// Overflow storage key space kept under the Soroban 50-variant union limit
/// on [`DataKey`]. Newer features land here.
#[contracttype(export = false)]
pub enum DataKey2 {
    // Split-vote tally for a disputed (engagement_id, milestone_index) (issue #462).
    ArbiterSplitVotes(String, u32),
    // Whether split voting is enabled for an engagement (issue #462).
    SplitVotingEnabled(String),
    // Milestone share withheld by split-vote resolutions, pending refund (issue #462).
    SplitWithheld(String),
    // Vote delegate for an arbiter slot on an engagement (issue #463).
    ArbiterVoteDelegate(String, Address),
    // Recruiter's preferred payout token across engagements (issue #458).
    RecruiterPayoutToken(Address),
    // Pending per-engagement dispute window override proposal (issue #469).
    DisputeWindowProposal(String),
    // Accepted per-engagement dispute window override in ledgers (issue #469).
    DisputeWindowOverride(String),
    // Set once a company has rated the recruiter on an engagement (issue #470).
    EngagementRated(String),
    // Aggregated star ratings for a recruiter (issue #470).
    RecruiterRating(Address),
    // Recruiter collateral bond for an engagement (issue #459).
    RecruiterBond(String),
    // Shared arbiter panel registered under a bundle id (issue #464).
    Bundle(String),
    // Engagement IDs created under a bundle, in creation order (issue #464).
    BundleEngagements(String),
    // Admin-set recruiter verification flag (issue #476). Absent ⇒ false.
    RecruiterVerified(Address),
    // Pending co-recruiter split amendment proposal (issue #471).
    SplitAmendmentProposal(String),
    // Accepted co-recruiter split amendment history (issue #471).
    SplitAmendmentLog(String),
    // Arbiters who have self-recused from a specific dispute (issue #477).
    RecusedArbiters(String, u32),
    // Per-company, per-token pooled escrow balance (issue #472).
    CompanyBalance(Address, Address),
    // Whether an engagement was funded from the company pool (issue #472).
    PoolFunded(String),
    // Optional second cosigner for sensitive admin setters (issue #473).
    ConfigCosigner,
    // Admin-selected sensitive setter function ids (issue #473).
    SensitiveFunctions,
    // Pending cosigner-gated config change by change_id (issue #473).
    PendingConfigChange(u64),
    // Monotonic counter for pending config change ids (issue #473).
    NextConfigChangeId,
    // Emergency M-of-N signer set and threshold (issue #474).
    EmergencySigners,
    // Emergency pause vote tally; empty string = global pause (issue #474).
    EmergencyVotes(String),
    // Per-company, per-token redeemable fee rebate balance (issue #475).
    CompanyRebate(Address, Address),
    // Who requested replacement `replacement_index` and at which ledger
    // (issue #501); written alongside `DataKey::ReplacementReason`.
    ReplacementRecord(String, u32),
    // Durable, FIFO-capped history of disputes raised on an engagement
    // (issue #501). Unlike `DataKey::DisputeReason`, it is not cleared when
    // the dispute resolves.
    DisputeHistory(String),
    // FIFO-capped history of engagement status transitions (issue #501).
    StatusHistory(String),
    // Platform-fee bps resolved from the fee tiers at creation, present only
    // for engagements created with `snapshot_fee_tier` (issue #505).
    FeeTierSnapshot(String),
    // Co-recruiter collateral bond for an engagement (issue #506).
    CoRecruiterBond(String),
    /// Candidate sign-on bonus escrowed for an engagement (issue #753).
    CandidateBonus(String),
    /// Number of disputes raised on (engagement_id, milestone_index) (issue #481).
    DisputeCycles(String, u32),
    // Recruiter's self-imposed active engagement cap (issue #482).
    RecruiterActiveCap(Address),
    // Super arbiter panel `(members, quorum)` (issue #483). Mutually
    // exclusive with `DataKey::SuperArbiter`.
    SuperArbiterPanel,
    // Panel votes on an escalated dispute: `(approvers, rejecters)` (issue #483).
    SuperArbiterVotes(String, u32),
    // Merkle root committed by `submit_proof_root` for an
    // (engagement_id, milestone_index) (issue #486). Present only while the
    // milestone's current proof is a root; a plain `submit_proof` clears it.
    ProofMerkleRoot(String, u32),
    // Last ledger at which a proposer's amendment was rejected on an engagement
    // (issue #496). Used to enforce the reproposal cooldown.
    SplitAmendmentRejectedAt(String, Address),
    // Minimum absolute platform fee per fee-bearing payout (issue #478).
    PlatformFeeFloor,
    // Per-token base platform-fee bps override (issue #479).
    TokenPlatformFee(Address),
    // Admin-tunable weights for `get_engagement_risk_score` (issue #480).
    RiskScoreWeights,
    // Granted extension count for an (engagement_id, milestone_index)
    // (issue #480); contributes to the engagement risk score.
    MilestoneExtensionCount(String, u32),
    // Compliance-hold reason for (engagement_id, milestone_index) (issue #492).
    // Present ⇒ the milestone is on hold; absent ⇒ not held.
    MilestoneHold(String, u32),
    // Payout credited to a recipient under `pull_payouts`, keyed by
    // (recipient, token) and drained by `claim_payouts` (issue #547).
    RecruiterClaimable(Address, Address),
    // Whether an engagement credits payouts instead of transferring them
    // (issue #547). Absent ⇒ push payouts.
    PullPayouts(String),
    // Weighted platform-fee treasuries `Vec<(Address, u32)>` (issue #540).
    // Absent ⇒ every fee goes to `PlatformFee.treasury`.
    FeeTreasuries,
    // Per-company base platform-fee bps override (issue #539).
    CompanyPlatformFee(Address),
    // Set once `enforce_vote_deadline` has run on (engagement_id,
    // milestone_index) and left the dispute undecided (issue #560); lets
    // `escalate_dispute` skip the dispute-window wait. Cleared with the
    // dispute's recusals.
    VoteDeadlineEnforced(String, u32),
    // Recruiter-chosen address that receives their payouts instead of the
    // recruiter address itself (issue #548). Absent ⇒ pay the recruiter.
    RecruiterPayoutAddress(Address),
    // Pending company-proposed partial confirmation for (engagement_id,
    // milestone_index) (issue #550).
    PartialConfirmationProposal(String, u32),
    // Pending mutual settlement proposal for a disputed (engagement_id,
    // milestone_index) (issue #564).
    DisputeSettlementProposal(String, u32),
}

/// Second overflow storage key space: [`DataKey2`] is at the Soroban
/// 50-variant union limit.
#[contracttype(export = false)]
pub enum DataKey3 {
    // Pending scheduled platform-fee change.
    ScheduledPlatformFee,
    // Engagement ids funded in a given token.
    TokenEngagements(Address),
    // Arbiter conflict-of-interest declaration for (engagement_id, arbiter).
    ConflictDeclaration(String, Address),
    // Suspension record for a pool arbiter.
    ArbiterSuspension(Address),
    // Recruiter's max slippage for payout token swaps.
    RecruiterPayoutSlippage(Address),
    // Per-party dispute counters (issue #581).
    PartyDisputeStats(Address),
    // Pending mutual cancellation proposal for an engagement.
    CancellationProposal(String),
    // Running escrow locked per token (issue #578).
    TokenLocked(Address),
    // Running pooled company balance per token (issue #578).
    TokenPooled(Address),
    // Recency-weighted rating totals for a recruiter (issue #596).
    RecruiterWeightedRating(Address),
    // Rotation vote tally for replacing (current_signer, new_signer) in the
    // emergency signer set.
    EmergencyRotationVotes(Address, Address),
    // Stake token and tiers `(Address, Vec<RecruiterStakeTier>)` set by
    // `set_recruiter_stake_tiers` (issue #663). Absent ⇒ staking disabled.
    RecruiterStakeConfig,
    // Ledgers unstaked recruiter stake waits before it can be withdrawn
    // (issue #663). Absent ⇒ `DEFAULT_STAKE_UNBONDING_DELAY_LEDGERS`.
    StakeUnbondingDelay,
    /// Share of a recruiter's own stake, in basis points, slashed to the
    /// company when a dispute resolves against them (issue #764). Absent ⇒ 0.
    StakeSlashBps,
    /// A recruiter's stake record (issue #663).
    RecruiterStake(Address),
    // Confirmation receipt for (engagement_id, milestone_index) (issue #665).
    MilestoneReceipt(String, u32),
    // FIFO-capped proof submission / withdrawal history for
    // (engagement_id, milestone_index) (issue #666).
    ProofHistory(String, u32),
    // Job-category specialization tags for a pool arbiter (issue #683).
    ArbiterSpecializations(Address),
    // Admin cap on an engagement's lifetime in ledgers (issue #697).
    // Absent or `0` means unlimited.
    MaxEngagementDurationLedgers,
    // Optional reason recorded when an engagement is cancelled (issue #700).
    CancellationReason(String),
    // Star value recorded for a rated engagement (issue #685).
    EngagementStars(String),
    // The recruiter's public reply to a rating (issue #685).
    RatingResponse(String),
    // Escrow currently held for one engagement (issue #671), maintained by
    // `adjust_escrow` independently of `total_amount` / `released_amount`
    // so `check_escrow_invariants` has two sources to compare.
    EscrowBalance(String),
    // Cumulative escrow refunded to the company on an engagement without
    // being added to `released_amount` (issue #671).
    EngagementRefunded(String),
    // Running total of pull-payout credits owed in a token (issue #672).
    TokenClaimable(Address),
    // Running total of unsettled recruiter and co-recruiter bonds held in a
    // token (issue #672).
    TokenBonded(Address),
    // Running total of redeemable company fee rebates held in a token
    // (issue #672).
    TokenRebate(Address),
    // Running total of vested-but-unclaimed and still-vesting streamed
    // payouts held in a token (issue #672).
    TokenStreamed(Address),
    // Issue #659: category assigned to a dispute on a milestone.
    DisputeCategory(String, u32),
    // Issue #659: (engagement id, milestone index) pairs by dispute category.
    DisputesByCategory(String),
    // Issue #668: exact absolute milestone amounts, parallel to milestones.
    AbsoluteMilestoneAmounts(String),
    // Approvals collected for an N-way split renegotiation (issue #574).
    SplitAmendmentApprovals(String),
    // Ledger at which a retention window started, per engagement/milestone
    // (issue #655). Absent for legacy engagements.
    RetentionStartedAt(String, u32),
    // Pending company-reported early departure for a retention milestone
    // (issue #655), awaiting recruiter acceptance.
    EarlyDepartureProposal(String, u32),
    // Hidden arbiter vote commitment for (engagement, milestone, arbiter)
    // (issue #656).
    VoteCommit(String, u32, Address),
    // Evidence hashes attached during a dispute's evidence window
    // (issue #657), keyed by engagement and milestone.
    DisputeEvidence(String, u32),
    // Candidate's co-signature on a Placement proof, keyed by
    // `(engagement_id, milestone_index)` (issue #654).
    PlacementAttestation(String, u32),
    // Admin-configured window (in ledgers) in which the same candidate
    // commitment cannot be placed twice for one company (issue #573).
    CandidateDuplicateWindow,
    // Company-scoped index from `(company, commitment)` to the engagement and
    // ledger where the candidate was committed (issue #573).
    CandidatePlacement(Address, BytesN<32>),
    // Commitment submitted for an engagement's Placement milestone, keyed by
    // `(engagement_id, milestone_index)` (issue #573).
    CandidateCommitment(String, u32),
    /// Side the arbiter panel's majority backed when a dispute was escalated
    /// (`true` = recruiter). Absent on a tie (issue #772).
    EscalatedMajority(String, u32),
    /// Written-review hash anchored by `rate_recruiter_with_review`, keyed by
    /// engagement (issue #595). Value is `(stars, review_hash)`.
    EngagementReview(String),
    // Lifecycle status of an allowlisted token (issue #681).
    TokenStatus(Address),
    // Rolling-window outflow accumulator for the per-token circuit breaker
    // (issue #690).
    TokenCircuitBreaker(Address),
    /// Ledger at which an engagement reached `Completed`, anchoring the
    /// rating window (issue #768). Absent for engagements completed before
    /// the window was introduced.
    EngagementCompletedAt(String),
    /// Value-weighted recruiter rating totals and recent average (issue #767).
    RecruiterValueWeightedRating(Address),
    /// Original rating value, weight and ledger for one-time edit accounting.
    EngagementRating(String),
    /// Set once an engagement's rating has been edited.
    EngagementRatingEdited(String),
}

/// Third overflow storage key space: [`DataKey3`] would otherwise exceed the
/// Soroban 50-variant union limit.
#[contracttype(export = false)]
#[derive(Clone)]
pub enum DataKey4 {
    /// Admin-managed placement oracle registry (issue #667). Value is the
    /// oracle's registration generation (issue #787): re-registering assigns a
    /// new one, so votes cast under a removed registration no longer count.
    PlacementOracle(Address),
    /// Counter that issues `PlacementOracle` generations (issue #787).
    PlacementOracleGen,
    /// Placement oracles and quorum an engagement opted into at creation
    /// (issue #667, #787). Value is `(oracles, quorum)`.
    EngagementOracles(String),
    /// A placement oracle's pending vote on a milestone (issue #787), keyed by
    /// `(engagement_id, milestone_index, oracle)`. Value is
    /// `(proof_submitted_at, registration_generation)` at the time it was cast.
    OracleVote(String, u32, Address),
    /// Recruiter-supplied invoice reference for (engagement_id,
    /// milestone_index) (issue #669). Locked once the milestone is confirmed.
    MilestoneInvoiceRef(String, u32),
    // Per-company external reference index: (company, external_ref) →
    // engagement_id (issue #572).
    ExternalRef(Address, String),
    // External reference attached to an engagement at creation (issue #572).
    EngagementExternalRef(String),
    // Registered attester and the scope it may verify (issue #661).
    Attester(Address),
    // Who issued a recruiter's verification badge and when (issue #661).
    RecruiterVerification(Address),
    // Who issued a company's verification badge and when (issue #661).
    CompanyVerification(Address),
    // Recruiters an attester has verified (issue #661).
    AttesterRecruiterBadges(Address),
    // Companies an attester has verified (issue #661).
    AttesterCompanyBadges(Address),
    // Issue #660: company verification badge.
    CompanyVerified(Address),
    // Issue #660: ledger at which a company verification badge expires (0 = never).
    CompanyVerificationExpiry(Address),
    // Issue #662: insurance premium in basis points charged on insured payouts.
    InsurancePremiumBps,
    // Issue #662: maximum claim, as a multiple of premiums paid by an engagement.
    InsuranceClaimMultiplierBps,
    // Issue #662: insurance pool balance per token.
    InsurancePool(Address),
    // Issue #662: premiums paid by (engagement, token).
    EngagementInsurancePremiums(String, Address),
    // Issue #662: whether an engagement opted into insurance at creation.
    EngagementInsured(String),
    /// Issue #762: maximum cumulative insurance payout per company for a
    /// token. Absent or 0 means unlimited.
    MaxCoveragePerCompany(Address),
    /// Issue #762: cumulative insurance claim payouts by (company, token).
    CompanyInsuranceUsage(Address, Address),
    /// Current owner of `(company, commitment)` (issue #675).
    CandidateOwner(Address, String),
    // Commitment hash registered by an engagement (issue #675).
    CandidateCommitmentIndex(String),
    // Escrow dust recorded per completed engagement (issue #673).
    EscrowDustRefund(String),
    // Ledger at which future retainer instalments were cancelled (issue #674).
    RetainerCancelled(String, u32),
    // Ledger at which a retainer clock was paused (issue #674).
    RetainerPausedAt(String, u32),
    // The single pending recruiter counter-offer on an `Offered`
    // engagement (issue #676).
    CounterOffer(String),
    // Allowlist of recruiters who may claim an open offer (issue #677).
    EligibleRecruiters(String),
    /// Admin flag (instance storage): when `true`, open offers are claimed by
    /// `select_applicant` from recruiters' applications instead of the
    /// first-come `accept_engagement` (issue #757). Absent means first-come.
    OpenOfferApplicationMode,
    /// Applications an open offer has received, in arrival order, bounded by
    /// `MAX_OPEN_OFFER_APPLICATIONS` (issue #757).
    OpenOfferApplications(String),
    /// Candidate referrer `(address, bps)` attached to an engagement at
    /// creation (issue #752).
    EngagementCandidateReferrer(String),
    /// Hidden salary-percentage fee terms and reveal state (issue #748).
    SalaryTerms(String),
    /// Placement oracle an engagement opted into at creation (issue #667).
    EngagementOracle(String),
    /// Set when the configured candidate declined the offer on a Placement
    /// milestone, keyed by `(engagement_id, milestone_index)` (issue #786).
    PlacementDeclined(String, u32),
    /// Job-category specialization tags a recruiter has set (issue #784).
    RecruiterSpecializations(Address),
    /// Recruiters currently tagged with a specialization, in first-tagged
    /// order (issue #784).
    SpecializationIndex(Symbol),
    /// Escrow cap for (company, department, token) set by
    /// `set_department_budget` (issue #782). Absent ⇒ uncapped.
    DepartmentBudget(Address, String, Address),
    /// Live escrow currently held for (company, department, token) (issue #782),
    /// maintained by `adjust_escrow` so releases and refunds free budget.
    DepartmentUsage(Address, String, Address),
    /// The (company, department) an engagement was charged against (issue #782).
    /// Absent ⇒ the engagement has no department.
    EngagementDepartment(String),
    /// Per-member cap, in stroops, on the gross a team member may confirm in
    /// one milestone (issue #780). Absent ⇒ uncapped. The company and its
    /// co-signer are never capped.
    MemberConfirmCap(Address, Address),
    /// Pool arbiter who has stepped away from new panel draws (issue #770).
    /// Presence means unavailable; absent means available.
    ArbiterUnavailable(Address),
    /// FIFO-capped, append-only notes log for an engagement (issue #778).
    EngagementNotes(String),
    /// Registered promo code keyed by `sha256(code)` (issue #759).
    PromoCode(BytesN<32>),
    /// Promo discount in bps redeemed by an engagement at creation (issue #759).
    EngagementPromoDiscount(String),
    /// Admin cap on the referral and promo discounts combined, in bps (issue #759).
    MaxStackedDiscountBps,
    /// The single scheduled time-boxed platform-fee promotion (issue #758).
    FeePromotion,
    /// Offer created with `EngagementConfig::fund_on_accept` and not yet
    /// funded (issue #755). The value is `fund_from_pool`. Removed on funding
    /// or when the offer leaves `Offered`.
    FundOnAccept(String),
    /// Exclusive search mandate on (company, job_title) (issue #750).
    ExclusiveMandate(Address, String),
    /// Issue #761: active underwriter shares by (provider, token).
    UnderwriterShares(Address, Address),
    /// Issue #761: shares queued for withdrawal by (provider, token).
    UnderwriterUnbonding(Address, Address),
    /// Issue #761: total outstanding underwriter shares per token, including
    /// shares that are unbonding.
    UnderwriterTotalShares(Address),
    /// Issue #760: the insurance claim filed against an engagement, if any.
    EngagementInsuranceClaim(String),
    /// Latest reputation snapshot stored for a recruiter (issue #766).
    ReputationSnapshot(Address),
    /// Sponsors backing a recruiter's stake, in first-sponsored order
    /// (issue #765).
    StakeSponsors(Address),
    /// A sponsor's stake behind a recruiter, keyed by (recruiter, sponsor)
    /// (issue #765).
    SponsorStake(Address, Address),
    /// Company's pre-approved arbiter list for random panel draws (issue #751).
    PreferredArbiters(Address),
    /// Ed25519 public key a company registered for relayed, off-chain signed
    /// milestone confirmations (issue #798).
    CompanyConfirmKey(Address),
    /// Next nonce a company's signed confirmation must carry (issue #798).
    /// Absent ⇒ `0`.
    CompanyConfirmNonce(Address),
    /// Weighted payout routes `Vec<(Address, bps)>` for a recruiter
    /// (issue #799). Mutually exclusive with
    /// `DataKey2::RecruiterPayoutAddress`.
    RecruiterPayoutRoutes(Address),
    /// Instalments claimed and gross released so far on a retainer
    /// milestone, keyed by `(engagement_id, milestone_index)` (issue #802).
    RetainerProgress(String, u32),
    /// Cumulative withholding attributed to `(recruiter, token)` (issue #803).
    WithholdingTotal(Address, Address),
    /// Withholding attributed to `(recruiter, token)` in one UTC calendar
    /// year (issue #803).
    WithholdingPeriodTotal(Address, Address, u32),
    /// Cumulative withholding transferred out of one engagement (issue #803).
    EngagementWithheld(String),
    /// Withholding a withholding address received on behalf of
    /// `(withholder, recruiter, token, year)` (issue #803).
    WithheldBy(Address, Address, Address, u32),
    /// Certificate a withholding address attached for
    /// `(withholder, recruiter, token, year)` (issue #803).
    WithholdingCertificate(Address, Address, Address, u32),
    // The keys below are documented with plain comments: `///` docs on a
    // `contracttype` are embedded in the contract spec and count against
    // the wasm size budget.
    //
    // Issue #801: retainer share carved out of an auto-funded engagement's
    // escrow at creation (held in `released_amount`). Present = auto-funded.
    RetainerAutoFund(String),
    // Issue #801: cumulative amount pulled from the company pool for an
    // engagement's auto-funded retainer instalments.
    RetainerAutoFunded(String),
    // Issue #795: number of unclaimed open offers in the discovery index.
    OpenOfferCount,
    // Issue #795: open offer at a dense index position.
    OpenOfferAt(u32),
    // Issue #795: index position of an unclaimed open offer.
    OpenOfferPos(String),
    // Issue #797: permanently frozen config-parameter setter ids.
    FrozenParameters,
    // Number of insured engagements ever created in a token (issue #794).
    InsuredCount(Address),
    // Insured engagement at position `n` of a token's index (issue #794).
    InsuredAt(Address, u32),
    // Ledger at which a placement milestone was last confirmed (issue #792).
    PlacedAt(String, u32),
    // Ledger a placement milestone's time-to-fill clock starts from, when a
    // replacement restarted it; otherwise the engagement's creation ledger
    // (issue #792).
    PlacementClock(String, u32),
    // Running `(placements, summed_ledgers)` time-to-fill totals per company
    // (issue #792).
    CompanyTimeToFill(Address),
    // Running `(placements, summed_ledgers)` time-to-fill totals per
    // recruiter (issue #792).
    RecruiterTimeToFill(Address),
    // Pending company-proposed retainer instalment change (issue #800).
    RetainerChange(String, u32),
    /// Optional mediator and mediation duration configured for an engagement.
    EngagementMediation(String),
    /// Company/recruiter acceptance state for a mediator settlement proposal.
    MediatorSettlementAcceptances(String, u32),
    /// (company, invoice_ref) → (engagement_id, milestone_index) (issue #790).
    InvoiceRefIndex(Address, String),
    /// Pending external reference change for an engagement (issue #791).
    ExternalRefChange(String),
    /// Engagement IDs that named an oracle at creation (issue #793).
    OracleEngagements(Address),
    /// Oracle stake token, minimum and unbonding delay (issue #788).
    OracleStakeConfig,
    /// An oracle's stake (issue #788).
    OracleStake(Address),
    /// Running total of oracle stake held in a token (issue #788).
    TokenOracleStaked(Address),
    /// Fraud case on an oracle-confirmed milestone (issue #788).
    OracleFraudCase(String, u32),
    /// Unslashed, undismissed fraud cases against an oracle (issue #788).
    OracleOpenFraudCases(Address),
}

/// Lifecycle of an [`crate::OracleFraudCase`] (issue #788).
#[contracttype]
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum OracleFraudStatus {
    Reported,
    Fraudulent,
    Dismissed,
    Slashed,
}

/// What a [`crate::ProofHistoryEntry`] records (issue #666).
#[contracttype]
#[derive(Clone, PartialEq, Debug)]
pub enum ProofAction {
    /// `submit_proof` / `submit_proof_root` moved the milestone to `ProofSubmitted`.
    Submitted,
    /// `withdraw_proof` moved it back to `Pending`.
    Withdrawn,
}

/// Dispute category code (issue #658). The variant order is part of the
/// contract's storage and event encoding: append new variants only.
#[contracttype]
#[derive(Clone, PartialEq, Debug)]
pub enum DisputeCategory {
    ProofInvalid,
    CandidateNoShow,
    EarlyDeparture,
    TermsMismatch,
    Other,
}

impl Default for DisputeCategory {
    /// Legacy dispute history entries (written before issue #658) had no
    /// category and are read back as `Other`.
    fn default() -> Self {
        Self::Other
    }
}
