//! Contract data structs (`#[contracttype]`).

use crate::{
    ActionKind, ActorRole, DisputeCategory, EngagementStatus, MilestoneKind, MilestoneStatus,
    OracleFraudStatus, ProofAction, TimelineKind,
};
use soroban_sdk::{contracttype, Address, BytesN, Map, String, Symbol, Vec};

/// Issue #668: how a milestone's gross payment is specified.
/// `Percent` preserves the original `payment_percent` behaviour; `Absolute`
/// fixes the amount in the engagement's token.
#[contracttype]
#[derive(Clone)]
pub enum MilestonePayment {
    Percent(u32),
    Absolute(i128),
}

/// Issue #668: bundled arguments for `create_engagement_payment_plan`, keeping
/// the contract function within Soroban's 10-parameter limit.
#[contracttype]
#[derive(Clone)]
pub struct PaymentPlanParams {
    pub token: Address,
    pub total_amount: i128,
    pub job_title: String,
    pub milestones: Vec<Milestone>,
    pub payment_plan: Vec<MilestonePayment>,
    pub retention_days: Vec<u32>,
    pub config: EngagementConfig,
}

/// Issue #748: bundled arguments for `create_salary_engagement`, keeping the
/// contract function within Soroban's 10-parameter limit.
#[contracttype]
#[derive(Clone)]
pub struct SalaryEngagementParams {
    pub token: Address,
    pub fee_bps: u32,
    pub salary_commitment: BytesN<32>,
    pub escrow_estimate: i128,
    pub job_title: String,
    pub milestones: Vec<Milestone>,
    pub retention_days: Vec<u32>,
    pub config: EngagementConfig,
}

/// Issue #748: hidden fee terms of a salary-percentage engagement. The fee is
/// `salary * fee_bps / 10_000`, where `salary` is revealed (with its salt) when
/// the Placement milestone is confirmed and checked against `commitment`.
#[contracttype]
#[derive(Clone)]
pub struct SalaryTerms {
    pub fee_bps: u32,
    pub commitment: BytesN<32>,
    pub revealed: bool,
}

/// A payment and workflow checkpoint belonging to an [`Engagement`]'s `milestones`.
#[contracttype]
#[derive(Clone)]
pub struct Milestone {
    /// Human-readable label shown in the UI (e.g. "30-day retention").
    pub name: String,
    /// Percentage of `total_amount` released when this milestone is confirmed.
    /// All milestone percentages across an engagement must sum to exactly 100.
    pub payment_percent: u32,
    /// Business-logic type of this milestone — see [`MilestoneKind`].
    /// Determines the starting status and whether a time gate applies.
    pub kind: MilestoneKind,
    /// Ledger sequence number at or after which a `Retention` milestone can be unlocked.
    /// Always `0` for `Placement` milestones (no time gate).
    pub valid_after_ledger: u32,
    /// IPFS CID (or any URI) submitted by the recruiter as proof.
    /// Empty string initially; populated by `submit_proof`; cleared back to empty
    /// when a dispute is rejected or a replacement is requested.
    pub proof_hash: String,
    /// Current lifecycle position of the milestone — see [`MilestoneStatus`].
    pub status: MilestoneStatus,
    /// Ledger at which the most recent proof was submitted; 0 if never submitted.
    pub proof_submitted_at: u32,
    /// Set by `request_replacement` to the gross amount already released for this
    /// (Placement) milestone when it is reset to `Pending` for a replacement
    /// candidate; `0` if never paid out. On re-confirmation, only the difference
    /// between the milestone's current share (which may have grown via
    /// `top_up_escrow`) and this already-paid amount is released, so escrow
    /// added after a replacement is still paid out instead of getting stuck in
    /// the contract. See issue #183.
    pub replacement_paid_out: i128,
    /// Indices of the milestones that must be `Confirmed` or `Resolved` before
    /// this one can be confirmed (issue #461). Empty means no prerequisites.
    /// Declaring every lower index — or just the previous one, as a linear
    /// chain — reproduces the old strict sequential rule (issue #67).
    /// Validated at `create_engagement`: every index must be in range and the
    /// graph must be acyclic.
    pub prerequisites: Vec<u32>,
}
/// The full engagement record stored on-chain — note that `proof_submitted_at` on
/// each milestone is set by `submit_proof` and consumed by `force_confirm_milestone`.
#[contracttype]
#[derive(Clone)]
pub struct Engagement {
    /// Unique string identifier chosen by the caller at `create_engagement` time.
    pub id: String,
    /// The hiring company; only this address can confirm milestones, raise disputes, or cancel.
    pub company: Address,
    /// The recruitment agency or recruiter receiving milestone payments.
    pub recruiter: Address,
    /// Ordered list of arbiters; quorum of these must agree to resolve a dispute.
    pub arbiters: Vec<Address>,
    /// Number of arbiter votes required to resolve a dispute (M of N).
    /// When `arbiter_weights` is set, this is measured in cumulative weight
    /// rather than headcount (issue #460).
    pub quorum: u32,
    /// Optional per-arbiter vote weight, parallel to `arbiters` (issue #460).
    /// `None` means every arbiter carries a weight of 1. Weights belong to the
    /// slot, so they carry over when `claim_arbiter` replaces the address.
    pub arbiter_weights: Option<Vec<u32>>,
    /// SAC address of the token held in escrow (e.g. USDC).
    pub token: Address,
    /// Total fee locked in escrow at creation, in the token's smallest unit.
    pub total_amount: i128,
    /// Cumulative amount already paid out across all confirmed/resolved milestones.
    /// `total_amount - released_amount` equals the remaining escrow balance.
    pub released_amount: i128,
    /// Free-text job title stored on-chain for display purposes.
    pub job_title: String,
    /// Optional IPFS CID linking to full job description / contract terms off-chain.
    pub metadata_hash: Option<String>,
    /// Ledger sequence number at which the engagement was created.
    pub created_at_ledger: u32,
    /// Ledger sequence number of the most recent state-changing call.
    /// Used by `expire_engagement` to detect inactivity.
    pub last_activity_ledger: u32,
    /// Ordered list of milestones; indices are stable and used throughout the contract API.
    pub milestones: Vec<Milestone>,
    /// Current lifecycle state of the engagement; drives all state-machine transitions.
    /// See [`EngagementStatus`] for the full list of variants and their semantics.
    pub status: EngagementStatus,
    /// Optional co-recruiter address for split-fee engagements (issue #56).
    /// When `Some`, the milestone payout is split between `recruiter` and `co_recruiter`
    /// according to `recruiter_split_bps`. Mutually exclusive with `recruiter_splits`.
    pub co_recruiter: Option<Address>,
    /// Optional N-way payout split (issue #574). Each `(Address, bps)` entry
    /// pays that recruiter a share of the net payout; bps sum to 10 000 and at
    /// most five entries are allowed. Rounding dust goes to `recruiter`.
    pub recruiter_splits: Option<Vec<(Address, u32)>>,
    /// Primary recruiter's share of the net payout in basis points (issue #56).
    /// Default is 10 000 (100 % to recruiter). Must be ≤ 10 000.
    pub recruiter_split_bps: u32,
    /// Optional off-chain attestation hash (e.g. SHA-256 of the contract PDF).
    /// Stored at engagement creation for audit and verification purposes.
    pub contract_pdf_hash: Option<String>,
    /// Optional referrer address set at creation time (issue #251).
    /// If present and recognised by the admin-configured referral list,
    /// a configurable fee discount is applied to every milestone payout.
    pub referrer: Option<Address>,
    /// Optional list of short string tags for categorization (issue #248, #249).
    pub tags: Option<Vec<String>>,
    /// Whether this engagement is listed by `get_public_engagement_ids`
    /// (issue #365). Set at creation time from `EngagementConfig::is_public`.
    pub is_public: bool,
    /// When `Some`, `confirm_milestone` vests each confirmed milestone's net
    /// payout linearly over this many ledgers instead of paying it out in one
    /// lump sum (issue #466). Set at creation time from `EngagementConfig`.
    pub stream_duration_ledgers: Option<u32>,
    /// Optional absolute deadline ledger copied from
    /// `EngagementConfig::end_ledger` (issue #571). `None` means no deadline.
    pub end_ledger: Option<u32>,
    /// Optional candidate that must co-sign a Placement proof before the
    /// company can confirm it (issue #654). `None` preserves existing flow.
    pub candidate: Option<Address>,
    /// Withholding destination deducted from every recruiter payout after
    /// platform fees (issue #670). `None` disables withholding.
    pub withholding_address: Option<Address>,
    /// Withholding rate in basis points (issue #670).
    pub withholding_bps: u32,
    /// Optional department the escrow is charged against (issue #782). Its
    /// live escrow is capped by `set_department_budget`. `None` = no department.
    pub department: Option<String>,
}
/// A lightweight read-only view of an engagement, suitable for list/dashboard APIs.
///
/// For full milestone detail, use `get_engagement`.
#[contracttype]
#[derive(Clone)]
pub struct EngagementSummary {
    /// Unique engagement identifier.
    pub id: String,
    /// Free-text job title stored at creation time.
    pub job_title: String,
    /// The hiring company address.
    pub company: Address,
    /// Issue #660: whether the company currently has a valid verification badge.
    pub company_verified: bool,
    /// The recruiter address receiving milestone payments.
    pub recruiter: Address,
    /// Total fee locked in escrow at creation, in the token's smallest unit.
    pub total_amount: i128,
    /// Cumulative amount paid out across all confirmed/resolved milestones so far.
    ///
    /// Remaining escrow = `total_amount - released_amount`.
    pub released_amount: i128,
    /// Current lifecycle status of the engagement.
    pub status: EngagementStatus,
    /// Total number of milestones in the engagement (does not change after creation).
    pub milestone_count: u32,
    /// Ledger sequence number at which the engagement was created.
    pub created_at_ledger: u32,
    /// Optional co-recruiter address for split-fee engagements (issue #56).
    pub co_recruiter: Option<Address>,
    /// Primary recruiter's share of the net payout in basis points (issue #56).
    pub recruiter_split_bps: u32,
    /// Optional off-chain attestation hash (e.g. SHA-256 of the contract PDF).
    pub contract_pdf_hash: Option<String>,
    /// Optional referrer address (issue #251).
    pub referrer: Option<Address>,
    /// Optional list of short string tags for categorization (issue #248, #249).
    pub tags: Option<Vec<String>>,
}
/// Per-dispute, per-milestone vote tally stored on-chain until the dispute resolves.
/// Cleared once the dispute is resolved or rejected.
#[contracttype]
#[derive(Clone)]
pub struct ArbiterVoteRecord {
    /// Number of arbiters who voted to approve payment to the recruiter.
    pub approve_votes: u32,
    /// Number of arbiters who voted to reject payment and return the milestone to `Pending`.
    pub reject_votes: u32,
    /// Addresses that have already cast a vote; prevents double-voting.
    /// Always the arbiter's slot address, even for a vote cast by a delegate
    /// (issue #463).
    pub voted: Vec<Address>,
    /// Cumulative weight of approving arbiters (issue #460). Equals
    /// `approve_votes` when the engagement has no `arbiter_weights`.
    pub approve_weight: u32,
    /// Cumulative weight of rejecting arbiters (issue #460). Equals
    /// `reject_votes` when the engagement has no `arbiter_weights`.
    pub reject_weight: u32,
    /// Side of each vote in `voted`, by position: `true` = approve (issue #559).
    /// Lets `change_arbiter_vote` move the arbiter's weight to the other side.
    pub approvals: Vec<bool>,
    /// Arbiter slots that have already used their one `change_arbiter_vote`
    /// on this dispute (issue #559).
    pub changed: Vec<Address>,
    /// Optional rationale hash (e.g. IPFS CID) for each vote, parallel to `voted`.
    /// Arbiters may provide documentation or reasoning for their decision.
    pub rationale_hashes: Vec<String>,
}
/// Returned by `get_arbiter_vote_weights` (issue #460).
#[contracttype]
#[derive(Clone)]
pub struct ArbiterVoteWeights {
    /// Cumulative weight of arbiters who voted to approve.
    pub approve_weight: u32,
    /// Cumulative weight of arbiters who voted to reject.
    pub reject_weight: u32,
    /// Sum of every arbiter's weight on the panel.
    pub total_weight: u32,
    /// Weight required to approve; rejection resolves once
    /// `reject_weight > total_weight - quorum`.
    pub quorum: u32,
}
/// Per-dispute tally of split votes cast via `cast_arbiter_split_vote`
/// (issue #462). Cleared once the dispute resolves.
#[contracttype]
#[derive(Clone)]
pub struct ArbiterSplitVoteRecord {
    /// Arbiter slot addresses that have voted, in submission order.
    pub voters: Vec<Address>,
    /// Payout percentage (0-100) submitted by each voter; parallel to `voters`.
    pub splits: Vec<u32>,
    /// Cumulative weight of `voters`; the dispute resolves once this reaches
    /// the engagement's `quorum`.
    pub cast_weight: u32,
}
/// Passed to `create_engagement` to configure the arbitration panel for an engagement.
///
/// Soroban's 10-parameter limit prevents passing these as individual args, so they
/// are bundled into this struct.
#[contracttype]
#[derive(Clone)]
pub struct ArbiterSetup {
    /// Ordered list of arbiter addresses eligible to vote on disputes.
    /// Must contain at least one address. All addresses must be distinct.
    pub arbiters: Vec<Address>,
    /// Number of votes required to resolve a dispute (M-of-N).
    /// Must be ≥ 1 and ≤ `arbiters.len()`, or ≤ the sum of `weights` when
    /// weights are given.
    pub quorum: u32,
    /// Optional per-arbiter vote weight, parallel to `arbiters` (issue #460).
    /// Must be the same length as `arbiters`, with every weight ≥ 1. `None`
    /// gives every arbiter a weight of 1, i.e. one-address-one-vote.
    pub weights: Option<Vec<u32>>,
}
/// Per-party dispute counters (issue #581): how often an address raises
/// disputes, how many it wins/loses, and how many of its disputes escalate.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct DisputeStats {
    /// Disputes raised by this address (company side only; recruiters never raise).
    pub disputes_raised: u32,
    /// Disputes resolved in this address's favor.
    pub disputes_won: u32,
    /// Disputes resolved against this address.
    pub disputes_lost: u32,
    /// Disputes involving this address that were escalated to the super arbiter.
    pub escalations: u32,
}
/// Returned by `get_arbiter_votes`.
#[contracttype]
#[derive(Clone)]
pub struct ArbiterVoteCounts {
    /// Number of arbiters who voted to approve (release) the milestone payment.
    /// Incremented in `cast_arbiter_vote` when `approve` is `true`.
    pub approve_votes: u32,
    /// Number of arbiters who voted to reject (withhold) the milestone payment.
    /// Incremented in `cast_arbiter_vote` when `approve` is `false`.
    pub reject_votes: u32,
}
/// Stored under `DataKey::PendingArbiter` during succession.
#[contracttype]
#[derive(Clone)]
pub struct ArbiterNomination {
    /// The arbiter initiating the handover. Set when `nominate_arbiter_successor`
    /// is called; used by `claim_arbiter` to locate the correct slot in
    /// `engagement.arbiters` and replace it with the incoming nominee.
    pub current: Address,
    /// The address authorised to complete the succession by calling
    /// `claim_arbiter`. Only this exact address may claim the slot; any other
    /// caller is rejected with `"unauthorized"`.
    pub nominee: Address,
}
/// Pending contract WASM upgrade proposal stored until execution (issue #69).
#[contracttype]
#[derive(Clone)]
pub struct UpgradeProposal {
    /// The new WASM hash to apply on execute_upgrade.
    pub new_wasm_hash: BytesN<32>,
    /// Ledger sequence at or after which execute_upgrade may be called.
    pub execute_after_ledger: u32,
    /// Optional hash/CID of the audit report for the pending upgrade
    /// (issue #692). Proposals made before this field existed are read as
    /// `None` by `get_pending_upgrade`.
    pub audit_report_hash: Option<String>,
}
/// Platform fee configuration deducted from each milestone payment.
#[contracttype]
#[derive(Clone)]
pub struct PlatformFee {
    /// Fee in basis points (1 bp = 0.01%), capped at 500 (5%).
    pub bps: u32,
    /// Address that receives accumulated platform fees.
    pub treasury: Address,
}
/// Platform-fee change scheduled by `schedule_platform_fee` (issue #541),
/// applied by `apply_scheduled_fee` once `effective_after_ledger` is reached.
#[contracttype]
#[derive(Clone)]
pub struct ScheduledPlatformFee {
    /// New fee in basis points, capped at 500 (5%).
    pub bps: u32,
    /// New treasury address.
    pub treasury: Address,
    /// Ledger at or after which `apply_scheduled_fee` may apply the change.
    pub effective_after_ledger: u32,
}
/// A single fee-tier bracket: engagements whose `total_amount` is at or above
/// `threshold` pay `bps` instead of the default platform-fee rate.
/// Configured via `set_fee_tiers` (issue #250).
#[contracttype]
#[derive(Clone)]
pub struct FeeTier {
    /// Minimum engagement `total_amount` (inclusive) required to fall into this
    /// tier. Tiers are evaluated highest-`threshold` first, so an engagement is
    /// charged the `bps` of the first (highest) tier whose `threshold` it meets
    /// or exceeds; if it is below every tier's `threshold`, the contract-wide
    /// default platform fee applies instead.
    pub threshold: i128,
    /// Platform fee, in basis points (1 bp = 0.01%), charged on engagements that
    /// qualify for this tier (i.e. whose `total_amount` is at or above
    /// `threshold`). Replaces the default platform fee for those engagements.
    pub bps: u32,
}
/// A promo code registered by the admin (issue #759). Only `sha256(code)` is
/// stored, so the plaintext code is never kept on-chain.
#[contracttype]
#[derive(Clone)]
pub struct PromoCode {
    /// Platform-fee discount in basis points granted to a redeeming engagement.
    pub discount_bps: u32,
    /// Maximum number of engagements that may redeem this code.
    pub max_uses: u32,
    /// Redemptions so far; incremented atomically at `create_engagement`.
    pub uses: u32,
    /// First ledger at which the code no longer works; `0` never expires.
    pub expiry_ledger: u32,
}

/// A time-boxed platform-fee promotion (issue #758). While the current ledger
/// is in `[start_ledger, end_ledger)`, payouts use `min(effective_bps, bps)`.
#[contracttype]
#[derive(Clone)]
pub struct FeePromotion {
    /// Platform-fee cap, in basis points, applied during the window.
    pub bps: u32,
    /// First ledger at which the promotion applies (inclusive).
    pub start_ledger: u32,
    /// First ledger at which the promotion no longer applies (exclusive).
    pub end_ledger: u32,
}

/// Bundled optional configuration passed as the last argument of `create_engagement`.
/// Combines `metadata_hash` with the new co-recruiter split fields (issue #56)
/// to stay within Soroban's 10-parameter limit.
#[contracttype]
#[derive(Clone)]
pub struct EngagementConfig {
    /// Optional IPFS CID linking to full job description / contract terms off-chain.
    pub metadata_hash: Option<String>,
    /// Optional co-recruiter address that shares the milestone payout.
    /// Mutually exclusive with `recruiter_splits`.
    pub co_recruiter: Option<Address>,
    /// Optional N-way payout split (issue #574): at most five `(address, bps)`
    /// entries whose bps sum to 10 000. Rounding dust goes to the primary
    /// recruiter. Mutually exclusive with `co_recruiter`.
    pub recruiter_splits: Option<Vec<(Address, u32)>>,
    /// Primary recruiter's share in basis points (10 000 = 100 %).
    /// If `co_recruiter` is `None` this field is ignored and the full payout goes to `recruiter`.
    /// Must be ≤ 10 000.
    pub recruiter_split_bps: u32,
    /// Optional off-chain attestation hash (e.g. SHA-256 of the contract PDF).
    /// Must be non-empty if provided.
    pub contract_pdf_hash: Option<String>,
    /// Optional referrer address (issue #251). If present and in the
    /// admin-configured referral list, the engagement receives a fee discount.
    pub referrer: Option<Address>,
    /// Optional list of short string tags for off-chain categorization (issue #248, #249).
    pub tags: Option<Vec<String>>,
    /// Whether this engagement should be listed by `get_public_engagement_ids`
    /// (issue #365). Most engagements are private; set `true` to opt in.
    pub is_public: bool,
    /// Opt-in streaming payout (issue #466). `None` keeps today's lump-sum
    /// payout on `confirm_milestone`; `Some(n)` vests each confirmed
    /// milestone's net payout linearly over `n` ledgers, claimable via
    /// `claim_streamed_payout`. Must be non-zero if provided.
    pub stream_duration_ledgers: Option<u32>,
    /// Optional recruiter collateral bond amount escrowed at creation (issue #459).
    pub recruiter_bond_amount: Option<i128>,
    /// Optional engagement bundle id whose shared panel is used (issue #464).
    pub bundle_id: Option<String>,
    /// When `true`, `create_engagement` draws `total_amount` from the
    /// company's pooled balance instead of a fresh token transfer
    /// (issue #472). Default `false` preserves existing behaviour.
    pub fund_from_pool: bool,
    /// Issue #755: when `true`, nothing is escrowed at creation. The escrow
    /// (`total_amount`, from the company or its pool per `fund_from_pool`) is
    /// pulled by `accept_engagement`, so an offer the recruiter never accepts
    /// locks no company funds. Requires an `Offered` engagement. Default
    /// `false` funds at creation as before.
    pub fund_on_accept: bool,
    /// Issue #662: when `true`, each payout also collects the admin-configured
    /// insurance premium into the per-token pool. Premiums are separate from,
    /// and excluded from, platform-fee calculations.
    pub insured: bool,
    /// When `true`, the platform-fee tier is resolved once at creation and
    /// reused for every later payout on this engagement, so admin changes to
    /// `set_fee_tiers` no longer affect it (issue #505). Referral discounts
    /// and fee waivers still apply on top at payout time. Default `false`
    /// re-resolves the tier against the live list on every payout.
    pub snapshot_fee_tier: bool,
    /// Optional promo code (issue #759). The contract hashes it and redeems
    /// the matching registered code, adding its discount to the referral one
    /// up to the admin's stacked-discount cap.
    pub promo_code: Option<String>,
    /// Optional co-recruiter collateral bond, escrowed from `co_recruiter` at
    /// creation (issue #506). Ignored when `co_recruiter` is `None`. See
    /// `get_co_recruiter_bond` for the forfeiture rule.
    pub co_recruiter_bond_amount: Option<i128>,
    /// When `true`, payouts on this engagement are credited to the
    /// recipient's claimable balance instead of being transferred, so a
    /// recipient that cannot receive tokens never blocks a confirmation
    /// (issue #547). Recipients withdraw with `claim_payouts`. Default
    /// `false` keeps push payouts.
    pub pull_payouts: bool,
    /// When `true`, the engagement is created in `Offered` status and only
    /// becomes `Active` once the recruiter calls `accept_engagement`
    /// (issue #569). Default `false` creates it `Active` as before.
    pub require_recruiter_acceptance: bool,
    /// Optional absolute deadline ledger (issue #571). After this ledger,
    /// anyone may call `close_engagement_at_end`. Must be after the last
    /// retention milestone's earliest unlock when set. `None` keeps today's
    /// behaviour.
    pub end_ledger: Option<u32>,
    /// Registered placement oracles (issue #667, #787), e.g. HRIS
    /// integrations, allowed to confirm this engagement's `Placement`
    /// milestones via `oracle_confirm_milestone`. All must be in the admin
    /// registry at creation, be distinct, and sit off the recruiter side.
    /// The company keeps its manual confirm and dispute rights. Empty keeps
    /// manual-only confirmation.
    pub placement_oracles: Vec<Address>,
    /// Distinct oracle votes needed to confirm a `Placement` milestone
    /// (issue #787). Must be `0` when `placement_oracles` is empty, otherwise
    /// between `1` and `placement_oracles.len()`. A quorum of `1` confirms on
    /// the first vote.
    pub oracle_quorum: u32,
    /// Optional ATS / job-board identifier (issue #572), at most 64
    /// characters and unique per company. Looked up with
    /// `get_engagement_by_external_ref`.
    pub external_ref: Option<String>,
    /// Optional candidate address that co-signs Placement proofs via
    /// `attest_placement` (issue #654). `None` keeps today's behaviour.
    pub candidate: Option<Address>,
    /// Withholding destination applied to every recruiter payout on this
    /// engagement (issue #670). `None` disables withholding.
    pub withholding_address: Option<Address>,
    /// Withholding rate in basis points (issue #670).
    pub withholding_bps: u32,
    /// Optional candidate referrer address (issue #752).
    pub candidate_referrer: Option<Address>,
    /// Candidate referrer share in bps (issue #752).
    pub candidate_referrer_bps: u32,
    /// Issue #750: optional exclusive search mandate. While the ledger is
    /// before this value, no other recruiter may open an engagement for the
    /// same `(company, job_title)`. Ends early when the engagement that set it
    /// is cancelled. `None` leaves the role open to any recruiter.
    pub exclusive_until_ledger: Option<u32>,
    /// Optional department the escrow is charged against (issue #782). Its
    /// live escrow is capped by `set_department_budget`. `None` = no department.
    pub department: Option<String>,
    /// Optional candidate sign-on bonus (issue #753), escrowed from the company
    /// at creation on top of `total_amount` and paid to `candidate` once the
    /// Placement milestone is confirmed. Requires `candidate` to be set.
    pub candidate_bonus: Option<i128>,
    /// Fund retainer instalments from the company pool at claim (issue #801).
    pub retainer_auto_fund: bool,
    /// Optional mediator who may propose a mutual dispute settlement (issue #773).
    pub mediator: Option<Address>,
    /// Number of ledgers after a dispute raise during which only mediation is
    /// available. A zero value disables the mediation phase.
    pub mediation_ledgers: u32,
}
/// Vesting record for a streamed milestone payout (issue #466), stored under
/// `DataKey::StreamedPayout(engagement_id, milestone_index)`.
#[contracttype]
#[derive(Clone)]
pub struct StreamedPayout {
    /// Net amount (after platform fee) vesting to the recruiter side.
    pub total: i128,
    /// Amount already transferred out by `claim_streamed_payout`.
    pub claimed: i128,
    /// Ledger at which vesting started (the confirmation ledger).
    pub start_ledger: u32,
    /// Number of ledgers over which `total` vests linearly.
    pub duration_ledgers: u32,
}
/// Passed to `create_engagement_with_random_arbiters` (issue #467) in place
/// of [`ArbiterSetup`]: the panel is drawn from the admin-curated arbiter pool
/// instead of being supplied by the company. Bundled into a struct to stay
/// within Soroban's 10-parameter limit.
#[contracttype]
#[derive(Clone)]
pub struct RandomArbiterSetup {
    /// Number of distinct arbiters to draw from the pool.
    pub panel_size: u32,
    /// Number of votes required to resolve a dispute (M-of-N).
    /// Must be ≥ 1 and ≤ `panel_size`.
    pub quorum: u32,
}
/// Panel setup for `create_category_panel` (issue #683): a random panel drawn
/// from the pool with category-tagged members preferred. Carries the category
/// in the struct to stay within Soroban's 10-parameter limit.
#[contracttype]
#[derive(Clone)]
pub struct CategoryArbiterSetup {
    /// Number of distinct arbiters to draw from the pool.
    pub panel_size: u32,
    /// Number of votes required to resolve a dispute (M-of-N).
    pub quorum: u32,
    /// Job category whose tagged pool members are drawn first.
    pub job_category: Symbol,
}
/// Historical dispute-response record for one arbiter (issue #468), updated
/// by `raise_dispute`, `cast_arbiter_vote` and `enforce_vote_deadline`.
#[contracttype]
#[derive(Clone)]
pub struct ArbiterStats {
    /// Disputes raised on engagements where this address sat on the panel.
    pub disputes_assigned: u32,
    /// Votes this address actually cast on those disputes.
    pub votes_cast: u32,
    /// Sum over all cast votes of `vote_ledger - dispute_raised_ledger`.
    pub total_response_ledgers: u64,
    /// Disputes on which this address was recused by `enforce_vote_deadline`
    /// for not voting before the vote deadline (issue #560).
    pub missed_vote_deadlines: u32,
    /// Binary votes on settled disputes that were scored for accuracy
    /// (issue #772). Votes still pending a verdict are not counted.
    pub votes_scored: u32,
    /// Scored votes that matched the dispute's majority (issue #772).
    pub votes_with_majority: u32,
    /// Scored votes that backed the original majority of an escalated dispute
    /// which the escalation then overturned (issue #772).
    pub votes_overturned: u32,
}

/// An arbiter's vote-accuracy summary (issue #772). Basis points are out of
/// 10 000 of `votes_scored`, and `0` while nothing has been scored.
#[contracttype]
#[derive(Clone)]
pub struct ArbiterAccuracy {
    /// Binary votes cast, including those on disputes not yet settled.
    pub votes_cast: u32,
    /// Binary votes on settled disputes that were scored.
    pub votes_scored: u32,
    /// Scored votes that matched the dispute's majority.
    pub votes_with_majority: u32,
    /// Scored votes overturned by escalation.
    pub votes_overturned: u32,
    /// `votes_with_majority` as basis points of `votes_scored`.
    pub majority_bps: u32,
    /// `votes_overturned` as basis points of `votes_scored`.
    pub overturned_bps: u32,
}
/// A recruiter's public reply to a rating (issue #685).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct RatingResponse {
    /// Hash anchoring the off-chain reply text.
    pub response_hash: String,
    /// Ledger the reply was first posted. The edit window runs from here.
    pub responded_at_ledger: u32,
}
/// A rating together with the recruiter's reply, as returned by
/// `get_rating_detail` (issue #685).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct RatingDetail {
    /// Star rating (1–5) recorded for the engagement; `0` for ratings made
    /// before issue #685 started storing the value.
    pub stars: u32,
    /// Hash of the recruiter's reply, if one has been posted.
    pub response_hash: Option<String>,
    /// Ledger the reply was first posted, if one has been posted.
    pub responded_at_ledger: Option<u32>,
}
/// Running total of star ratings a recruiter has received (issue #470).
/// The average rating is `total_stars / rating_count`.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct RatingSummary {
    /// Sum of every star rating (1–5) received.
    pub total_stars: u64,
    /// Number of ratings received; always ≥ 1 once a summary exists.
    pub rating_count: u32,
}
/// Aggregate reputation of an agency's current members (issue #783).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct AgencyStats {
    /// Number of recruiters currently in the agency.
    pub member_count: u32,
    /// Sum of `total_stars` over every member's rating summary.
    pub total_stars: u64,
    /// Sum of `rating_count` over every member's rating summary.
    pub rating_count: u32,
}
/// Recency-weighted rating totals (issue #596), in `WEIGHTED_RATING_SCALE`
/// fixed-point units. Decayed by the configured half-life on every read/write.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct WeightedRatingSummary {
    pub weighted_stars: u64,
    pub weighted_count: u64,
    /// Ledger the totals were last decayed to.
    pub last_ledger: u32,
}
/// Value-weighted recruiter ratings with a separately decayed recent average.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct ValueWeightedRatingSummary {
    pub total_weighted_stars: u128,
    pub total_weight: u128,
    pub recent_weighted_stars: u128,
    pub recent_weight: u128,
    pub last_ledger: u32,
}
/// Per-engagement rating metadata used to adjust aggregates exactly once.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct EngagementRating {
    pub stars: u32,
    /// Fixed-point contribution weight in `WEIGHTED_RATING_SCALE` units.
    pub value_weight: u64,
    pub rated_at_ledger: u32,
}
/// Admin-configured curve for the rating-based proof cooldown discount
/// (issue #470). See `get_effective_proof_cooldown`.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct ProofCooldownDiscount {
    /// Ledgers removed from the base cooldown per average rating star.
    pub discount_per_star_ledgers: u32,
    /// Floor the discounted cooldown can never drop below.
    pub min_cooldown_ledgers: u32,
}
/// A pending proposal to override one engagement's dispute window
/// (issue #469). Only the counterparty of `proposer` may accept or reject it.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct DisputeWindowProposal {
    /// Address that made the proposal (a party or its co-signer).
    pub proposer: Address,
    /// `true` if the proposal came from the company side, `false` if from
    /// the recruiter side; decides which side may accept or reject.
    pub proposed_by_company: bool,
    /// Proposed dispute window in ledgers.
    pub ledgers: u32,
    /// Last ledger at which the proposal can still be accepted.
    pub expires_at_ledger: u32,
}
/// Recruiter collateral bond escrowed at engagement creation (issue #459).
#[contracttype]
#[derive(Clone)]
pub struct RecruiterBond {
    /// Bond amount locked in escrow.
    pub amount: i128,
    /// Whether any portion was forfeited to the company on settlement.
    pub forfeited: bool,
    /// Whether the bond has already been paid out.
    pub settled: bool,
    /// Milestone indices whose dispute resolved against the recruiter and
    /// have not yet been re-confirmed/resolved.
    pub rejected_milestones: Vec<u32>,
}
/// Candidate sign-on bonus escrowed at engagement creation (issue #753).
#[contracttype]
#[derive(Clone)]
pub struct CandidateBonus {
    /// Bonus amount locked in escrow.
    pub amount: i128,
    /// Whether the bonus was paid to the candidate or refunded to the company.
    pub settled: bool,
}
/// Shared arbiter panel registered under a bundle id (issue #464).
#[contracttype]
#[derive(Clone)]
pub struct EngagementBundle {
    /// Company that owns the bundle.
    pub company: Address,
    /// Shared arbiter panel.
    pub arbiters: Vec<Address>,
    /// Quorum for engagements created under this bundle.
    pub quorum: u32,
}
/// Pending co-recruiter split amendment (issue #471).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct SplitAmendmentProposal {
    /// Address that proposed the new split.
    pub proposer: Address,
    /// `true` if the primary recruiter proposed; `false` if the co-recruiter did.
    pub proposed_by_recruiter: bool,
    /// Proposed primary-recruiter share in basis points (≤ 10_000).
    pub new_split_bps: u32,
    /// Ledger at which the proposal was made.
    pub proposed_at_ledger: u32,
    /// Last ledger at which the proposal can still be accepted.
    pub expires_at_ledger: u32,
}
/// Pending negotiated cancellation (issue #576), returned by
/// `get_pending_cancellation`.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct CancellationProposal {
    /// Address that proposed the cancellation.
    pub proposer: Address,
    /// `true` if the company side proposed; `false` if the recruiter side did.
    pub proposed_by_company: bool,
    /// Share of the unreleased escrow, in basis points (≤ 10_000), paid to the
    /// recruiter side on acceptance; the rest is refunded to the company.
    pub recruiter_bps: u32,
    /// Ledger at which the proposal was made.
    pub proposed_at_ledger: u32,
    /// Last ledger at which the proposal can still be accepted.
    pub expires_at_ledger: u32,
}
/// History entry recorded when a split amendment is accepted (issue #471).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct SplitAmendmentEntry {
    /// Address that proposed the accepted change.
    pub proposer: Address,
    /// Previous `recruiter_split_bps`.
    pub old_split_bps: u32,
    /// New `recruiter_split_bps`.
    pub new_split_bps: u32,
    /// Ledger when the amendment was accepted.
    pub ledger: u32,
}
/// Pending cosigner-gated admin config change (issue #473).
#[contracttype]
#[derive(Clone)]
pub struct PendingConfigChange {
    pub change_id: u64,
    /// Setter id to apply on acceptance; `FN_CONFIG_CHANGE_NOOP` for a bare
    /// proposal from `propose_config_change`.
    pub fn_id: u32,
    pub u32_val: u32,
    pub i128_val: i128,
    pub bool_val: bool,
    pub address_val: Option<Address>,
    pub string_val: Option<String>,
    /// Second address argument, for setters that take two (e.g. the
    /// recipient of `recover_stray_tokens`, issue #672). `None` otherwise.
    pub address_val2: Option<Address>,
    /// Admin who proposed the change; the only address that may cancel it.
    pub proposer: Address,
    /// Ledger when the proposal was made.
    pub proposed_at_ledger: u32,
    /// Ledger after which the proposal can no longer be accepted.
    pub expires_at_ledger: u32,
    /// Set by `cancel_config_change`; a cancelled proposal cannot be accepted.
    pub cancelled: bool,
}
/// Admin-configured emergency M-of-N signer set (issue #474).
#[contracttype]
#[derive(Clone)]
pub struct EmergencySignerConfig {
    pub signers: Vec<Address>,
    pub threshold: u32,
    pub vote_window_ledgers: u32,
}
/// Running tally of emergency pause votes within the current window (issue #474).
#[contracttype]
#[derive(Clone)]
pub struct EmergencyVoteTally {
    pub voters: Vec<Address>,
    pub started_at_ledger: u32,
}

/// Active emergency signer rotation vote record.
#[contracttype]
#[derive(Clone)]
pub struct EmergencySignerRotationVote {
    pub old_signer: Address,
    pub new_signer: Address,
    pub voters: Vec<Address>,
    pub started_at_ledger: u32,
}
/// Returned by `get_replacement_record` (issue #501).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct ReplacementRecord {
    /// Company address that called `request_replacement`.
    pub requested_by: Address,
    /// Ledger at which the replacement was requested.
    pub ledger: u32,
}
/// One entry of `get_dispute_history` (issue #501).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct DisputeHistoryEntry {
    /// Milestone the dispute was raised on.
    pub milestone_index: u32,
    /// Address that called `raise_dispute` (the company or its co-signer).
    pub raised_by: Address,
    /// Reason supplied with the dispute.
    pub reason: String,
    /// Ledger at which the dispute was raised.
    pub ledger: u32,
    /// Ledger at which the company withdrew the dispute via
    /// `withdraw_dispute` (issue #565); `None` if it was not withdrawn.
    pub withdrawn_at: Option<u32>,
    /// Category code supplied with the dispute (issue #658). Legacy entries
    /// without this field are decoded as `DisputeCategory::Other`.
    pub category: DisputeCategory,
}
/// One entry of `get_status_history` (issue #501).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct StatusChangeEntry {
    /// Status before the transition.
    pub old_status: EngagementStatus,
    /// Status after the transition.
    pub new_status: EngagementStatus,
    /// Address whose call caused the transition; `None` for permissionless
    /// calls such as `expire_engagement`.
    pub actor: Option<Address>,
    /// Ledger at which the transition happened.
    pub ledger: u32,
}
/// One entry of `get_engagement_timeline` (issue #501), assembled at read
/// time from the per-kind history that `kind` names.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct TimelineEntry {
    /// Which underlying history this entry comes from.
    pub kind: TimelineKind,
    /// Milestone the event concerns, when it concerns a single milestone.
    pub milestone_index: Option<u32>,
    /// Address that performed the action; `None` for permissionless calls.
    pub actor: Option<Address>,
    /// Ledger at which the event happened.
    pub ledger: u32,
    /// Position of the event in its own history, for fetching full detail:
    /// the index into `get_split_amendment_log`, `get_dispute_history`,
    /// `get_status_history` or `get_engagement_notes`, or the
    /// `replacement_index` for
    /// `get_replacement_reason` / `get_replacement_record`.
    pub source_index: u32,
}

/// A pending milestone extension proposal, awaiting company approval
/// (issue #247). Recruiter-initiated: proposes pushing a Locked retention
/// milestone's `valid_after_ledger` further out. Stored when proposed and
/// removed once it is accepted, rejected, or expires.
#[contracttype]
#[derive(Clone)]
pub struct MilestoneExtensionProposal {
    /// The recruiter who proposed the extension. Fixed at proposal time; only
    /// this address may withdraw the proposal while it is pending.
    pub proposer: Address,
    /// Number of ledgers added to the milestone's `valid_after_ledger` if the
    /// company accepts. Must be non-zero; unused if the proposal lapses.
    pub additional_ledgers: u32,
    /// Ledger sequence at which the proposal was created. Never changes after
    /// creation; used for auditing and ordering proposals.
    pub proposed_at_ledger: u32,
    /// Ledger sequence after which the proposal can no longer be accepted.
    /// Once passed, the proposal is treated as expired and may be cleared.
    pub expires_at_ledger: u32,
}

/// Weights applied by `get_engagement_risk_score` (issue #480).
#[contracttype]
#[derive(Clone)]
pub struct RiskScoreWeights {
    /// Points per milestone currently in `Disputed` status.
    pub dispute_weight: u32,
    /// Points per recruiter replacement.
    pub replacement_weight: u32,
    /// Points per granted milestone extension.
    pub extension_weight: u32,
}

/// The next actionable step on an engagement, returned by `get_next_action`
/// (issue #556).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct NextAction {
    /// Who has to make the call.
    pub actor: ActorRole,
    /// Which call to make.
    pub action: ActionKind,
    /// The milestone the call targets; `None` for engagement-level proposals.
    pub milestone_index: Option<u32>,
    /// Earliest ledger at which the call succeeds. Equals the current ledger
    /// when it can be made right away; otherwise
    /// `available_at_ledger - current_ledger` is the wait (e.g. the
    /// `ledgers_until_unlock` of a locked milestone).
    pub available_at_ledger: u32,
}

/// Arbiter conflict-of-interest declaration for an engagement (new feature).
/// When an arbiter declares a conflict, they are recused from voting on all
/// disputes for that engagement, ensuring impartiality and transparency in
/// the arbitration process.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct ConflictDeclaration {
    /// The arbiter declaring the conflict of interest.
    pub arbiter: Address,
    /// Reason for the conflict (e.g., "Prior business relationship with company").
    /// Limited to 256 characters for storage efficiency.
    pub reason: String,
    /// Ledger at which the declaration was made.
    pub declared_at_ledger: u32,
    /// Whether the declaration is currently active. Admin can clear declarations
    /// if they were made in error, but the historical record is preserved.
    pub active: bool,
}

/// Evidence hashes attached by the two parties while a dispute's evidence
/// window is open (issue #657). `None` means that side has not attached one.
/// `candidate_hash` is the engagement candidate's evidence (issue #774).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct DisputeEvidence {
    pub company_hash: Option<String>,
    pub recruiter_hash: Option<String>,
    pub candidate_hash: Option<String>,
}

/// Rolling-window outflow accumulator backing the per-token circuit breaker
/// (issue #690). `window_outflow` sums the token outflows since
/// `window_start_ledger`; once the admin-configured per-token limit is exceeded
/// the token flips to `tripped` and further transfers out panic with reason
/// `CircuitBreaker`.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct CircuitBreakerState {
    /// Ledger at which the current circuit-breaker window opened.
    pub window_start_ledger: u32,
    /// Outflow already counted against the limit in the current window.
    pub window_outflow: i128,
    /// Set once the per-token outflow limit has tripped.
    pub tripped: bool,
}

/// Point-in-time view of every admin-configurable scalar (issue #657). The
/// `evidence_window_ledgers` field is included so callers can tell when voting
/// on a newly raised dispute is gated.
#[contracttype]
#[derive(Clone)]
pub struct ConfigSnapshot {
    pub version: String,
    pub admin: Address,
    pub admin_renounced: bool,
    pub paused: bool,
    pub platform_fee_bps: u32,
    pub platform_fee_treasury: Address,
    pub arbiter_fee_bps: u32,
    pub super_arbiter: Option<Address>,
    pub confirm_window_ledgers: u32,
    pub dispute_window_ledgers: u32,
    pub proof_cooldown_ledgers: u32,
    pub amendment_ttl_ledgers: u32,
    pub upgrade_lock_duration_ledgers: u32,
    pub ledgers_per_day: u32,
    pub max_replacements: u32,
    pub max_active_per_company: u32,
    pub max_proof_hash_length: u32,
    pub min_engagement_amount: i128,
    pub config_change_ttl_ledgers: u32,
    pub evidence_window_ledgers: u32,
    pub commit_reveal_voting: bool,
    pub commit_phase_ledgers: u32,
    /// Admin-wide maximum engagement amount in stroops; `0` disables the cap
    /// (issue #680).
    pub max_engagement_amount: i128,
    /// Per-token maximum engagement amount overrides (issue #680); absent
    /// entry means the admin-wide value applies.
    pub token_max_amounts: Map<Address, i128>,
    /// Per-token TVL caps in stroops (issue #679); absent entry means
    /// unlimited.
    pub token_tvl_caps: Map<Address, i128>,
    /// Per-token maximum allowed outflow limits in stroops (issue #690); absent
    /// entry means unlimited.
    pub token_outflow_limits: Map<Address, i128>,
}

/// A hidden arbiter vote, `sha256(vote || salt)` (issue #656). The vote byte is
/// `0x01` for approve and `0x00` for reject; `salt` is a 32-byte arbiter secret.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct VoteCommitment {
    pub commitment: BytesN<32>,
    pub committed_at_ledger: u32,
    pub revealed: bool,
    pub rationale_hash: String,
}

/// Company-reported early departure from a retention window (issue #655),
/// stored under `DataKey3::EarlyDepartureProposal` until the recruiter accepts.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct EarlyDepartureProposal {
    pub proposer: Address,
    pub payment: i128,
    pub retention_started_at: u32,
    pub retention_window_ledgers: u32,
    pub valid_after_ledger: u32,
    pub departure_ledgers: u32,
    pub expires_at_ledger: u32,
}

/// Pending company-proposed partial release of a `ProofSubmitted` milestone
/// (issue #550), stored under `DataKey2::PartialConfirmationProposal`.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct PartialConfirmationProposal {
    /// Company (or company co-signer) that made the proposal.
    pub proposer: Address,
    /// Share of the milestone amount, in basis points, released to the
    /// recruiter on acceptance; the remainder is refunded to the company.
    pub release_bps: u32,
    /// `proof_submitted_at` of the proof the proposal was made against. A
    /// proposal only applies to that submission.
    pub proof_submitted_at: u32,
    /// Ledger at which the proposal was made.
    pub proposed_at_ledger: u32,
    /// Last ledger at which the proposal can still be accepted.
    pub expires_at_ledger: u32,
}

/// Result of `check_escrow_invariants` (issue #671): one engagement's
/// book-keeping, with a flag per invariant and `ok` set only if all hold.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct InvariantReport {
    pub engagement_id: String,
    pub status: EngagementStatus,
    pub total_amount: i128,
    pub released_amount: i128,
    /// Escrow refunded to the company without touching `released_amount`.
    pub refunded_amount: i128,
    /// `total_amount - released_amount - refunded_amount`.
    pub expected_escrow: i128,
    /// Escrow tracked by the contract for this engagement. `None` for an
    /// engagement created before escrow tracking existed.
    pub escrow_balance: Option<i128>,
    /// `escrow_balance == Some(expected_escrow)`.
    pub balance_matches: bool,
    /// `released_amount >= 0`, `refunded_amount >= 0` and
    /// `released_amount + refunded_amount <= total_amount`.
    pub amounts_in_range: bool,
    /// Milestone `payment_percent`s sum to exactly 100.
    pub percents_sum_to_100: bool,
    /// Milestone statuses agree with the engagement status: `Completed`
    /// ⇒ every milestone `Confirmed`/`Resolved`; `Offered` ⇒ nothing
    /// released and every milestone still in its initial state.
    pub milestone_states_consistent: bool,
    /// `Cancelled`/`Expired` ⇒ no escrow left; `Completed` ⇒ at most one
    /// unit of rounding dust per milestone left.
    pub terminal_escrow_settled: bool,
    pub ok: bool,
}

/// Result of `check_token_invariants` (issue #671): every balance the
/// contract tracks for one token, cross-checked against per-engagement
/// state and the token's actual balance held by the contract.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct TokenInvariantReport {
    pub token: Address,
    /// Engagements in this token's index (issue #577) that were summed.
    pub engagement_count: u32,
    /// Sum of per-engagement escrow balances.
    pub summed_escrow: i128,
    /// Running escrow total (`get_token_tvl`).
    pub tracked_escrow: i128,
    /// Sum of unsettled bonds over the token's engagements.
    pub summed_bonds: i128,
    /// Running bond total.
    pub tracked_bonds: i128,
    /// Sum of unclaimed streamed payouts over the token's engagements.
    pub summed_streamed: i128,
    /// Running streamed-payout total.
    pub tracked_streamed: i128,
    /// Pooled company balances (`get_token_pooled_balance`).
    pub pooled: i128,
    /// Pull-payout credits not yet claimed.
    pub claimable: i128,
    /// Redeemable company fee rebates.
    pub rebates: i128,
    /// Escrow + bonds + streams + pooled + claimable + rebates, using the
    /// running totals: everything the contract owes someone in this token.
    pub tracked_total: i128,
    /// The token's actual balance held by the contract.
    pub contract_balance: i128,
    /// `contract_balance - tracked_total`: positive is untracked (stray)
    /// tokens, negative is a shortfall.
    pub surplus: i128,
    /// Every summed value equals its running total.
    pub totals_consistent: bool,
    /// `contract_balance >= tracked_total`.
    pub solvent: bool,
    pub ok: bool,
}

/// A recruiter's counter-proposal on an `Offered` engagement (issue #676),
/// returned by `get_counter_offer`.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct CounterOffer {
    /// Address that signed the counter (the recruiter or its co-signer).
    pub proposer: Address,
    /// Recruiter bound to the engagement if the company accepts. Differs
    /// from the engagement's recruiter only on an open offer (issue #677).
    pub recruiter: Address,
    /// Proposed new `total_amount`.
    pub total_amount: i128,
    /// Proposed `payment_percent` per milestone, by index; sums to 100.
    pub milestone_percents: Vec<u32>,
    /// Proposed retention window in days, one per `Retention` milestone, if
    /// the counter changes them. `None` keeps the current windows.
    pub retention_days: Option<Vec<u32>>,
    /// Ledger at which the counter was made.
    pub proposed_at_ledger: u32,
}

/// A recruiter's application to an open offer (issue #757), returned by
/// `get_open_offer_applications`.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct OpenOfferApplication {
    /// Eligible recruiter the application is for (the co-signer's recruiter
    /// when the co-signer applied).
    pub applicant: Address,
    /// Hash of the recruiter's pitch, stored off-chain.
    pub pitch_hash: String,
    /// Ledger at which the application was made.
    pub applied_at_ledger: u32,
}

/// Pending mutual settlement of a disputed milestone (issue #564), stored
/// under `DataKey2::DisputeSettlementProposal`.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct DisputeSettlementProposal {
    /// Address that proposed the settlement.
    pub proposer: Address,
    /// `true` if the company side proposed; `false` if the recruiter side did.
    /// The other side must accept.
    pub proposed_by_company: bool,
    /// Share of the milestone amount, in basis points, paid to the recruiter;
    /// the remainder is refunded to the company.
    pub recruiter_bps: u32,
    /// Dispute cycle (`get_dispute_cycles`) the proposal was made in. A
    /// proposal only settles that dispute, never a later one.
    pub dispute_cycle: u32,
    /// Ledger at which the proposal was made.
    pub proposed_at_ledger: u32,
}

/// One admin-defined recruiter stake tier (issue #663): a recruiter whose
/// active stake is at least `min_stake` gets `extra_active_slots` added to the
/// admin-wide active-engagement cap. Configured via `set_recruiter_stake_tiers`.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct RecruiterStakeTier {
    /// Minimum active stake (inclusive), in the stake token's smallest unit.
    pub min_stake: i128,
    /// Extra active-engagement slots granted on top of the base cap.
    pub extra_active_slots: u32,
}

/// A recruiter's stake record (issue #663), stored under
/// `DataKey3::RecruiterStake(recruiter)`.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct RecruiterStake {
    /// Token the stake is held in. A recruiter holds stake in one token at a
    /// time.
    pub token: Address,
    /// Active stake: counts toward the tier bonus. Includes sponsored stake
    /// (issue #765), which is tracked per sponsor in `SponsorStake`.
    pub amount: i128,
    /// Stake queued by `unstake_recruiter`. It no longer counts toward the
    /// tier bonus and is paid out by `withdraw_unbonded_stake`. Excludes
    /// sponsored stake.
    pub unbonding_amount: i128,
    /// Ledger at or after which `unbonding_amount` can be withdrawn. Every
    /// new `unstake_recruiter` call restarts it.
    pub unbonding_release_ledger: u32,
}

/// Shares an underwriter queued for withdrawal (issue #761), stored under
/// `DataKey4::UnderwriterUnbonding(provider, token)`. The shares stay in the
/// token's total until they are claimed, so they keep absorbing claims.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct UnderwriterUnbond {
    /// Shares waiting for the unbonding delay to elapse.
    pub shares: i128,
    /// Ledger at or after which the shares can be claimed. Every new
    /// `withdraw_underwriting` call restarts it.
    pub release_ledger: u32,
}

/// Insurance claim filed by a company against an engagement (issue #760),
/// stored under `DataKey4::EngagementInsuranceClaim(engagement_id)`. A claim
/// is open while `paid` is false and the ledger is at or before
/// `voting_deadline_ledger`; after that it has lapsed.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct InsuranceClaim {
    /// Hash of the off-chain evidence supporting the claim.
    pub evidence_hash: BytesN<32>,
    /// Ledger at which the claim was filed.
    pub filed_at_ledger: u32,
    /// Last ledger at which arbiters may approve the claim.
    pub voting_deadline_ledger: u32,
    /// Arbiters who have approved the claim so far.
    pub approvals: Vec<Address>,
    /// Set once quorum approval has paid the claim out.
    pub paid: bool,
}

/// Receipt written when the company confirms a milestone through
/// `confirm_milestone`, `confirm_milestone_with_note` or
/// `batch_confirm_milestones` (issue #665). A later confirmation of the same
/// milestone (after a replacement reset) overwrites it.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct MilestoneReceipt {
    /// Index of the confirmed milestone (issue #669).
    pub milestone_index: u32,
    /// Address that confirmed: the company, a co-signer, a team member, the
    /// placement oracle, or the `force_confirm_milestone` caller. `None` for
    /// permissionless auto-confirmation in `close_engagement_at_end`.
    pub confirmed_by: Option<Address>,
    /// Ledger of the confirmation.
    pub confirmed_at_ledger: u32,
    /// Gross amount released by the confirmation, before the platform fee.
    pub payment: i128,
    /// Recruiter-supplied invoice reference, if one was set before
    /// confirmation (issue #669).
    pub invoice_ref: Option<String>,
    /// Optional note hash (e.g. an IPFS CID) the company attached, recording
    /// why or with what caveats it confirmed (issue #665).
    pub note_hash: Option<String>,
    /// Gross performance bonus paid with the confirmation, before the platform
    /// fee and withholding; `0` when none was paid (issue #777).
    pub bonus: i128,
}

/// One entry of `get_engagement_notes` (issue #778).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct EngagementNote {
    /// Address that added the note.
    pub author: Address,
    /// Hash of the off-chain note (e.g. an IPFS CID).
    pub note_hash: String,
    /// Ledger at which the note was added.
    pub ledger: u32,
}

/// One entry of `get_proof_history` (issue #666).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct ProofHistoryEntry {
    /// Whether the proof was submitted or withdrawn.
    pub action: ProofAction,
    /// The proof hash submitted, or the one withdrawn.
    pub proof_hash: String,
    /// Address that made the call (the recruiter or its co-signer).
    pub actor: Address,
    /// Ledger of the call.
    pub ledger: u32,
}

/// Running M-of-N emergency-signer veto tally for the pending WASM upgrade
/// (issue #691). Cleared whenever a new proposal replaces the pending one and
/// when the proposal is executed or cancelled.
#[contracttype]
#[derive(Clone)]
pub struct UpgradeVetoTally {
    pub voters: Vec<Address>,
    pub started_at_ledger: u32,
}

/// Which configuration branch supplied the base platform-fee bps for a quote
/// (issue #542). Mirrors the precedence in `payout_fee_bps`.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub enum FeeBpsSource {
    /// Contract-wide `PlatformFee.bps`.
    Global,
    /// Live fee tier resolved from `engagement.total_amount`.
    Tier,
    /// Per-token override configured with `set_token_platform_fee`.
    Token,
    /// Rate snapshotted at engagement creation (`snapshot_fee_tier`).
    Snapshot,
    /// Per-company override configured with `set_company_platform_fee`.
    Company,
    /// Admin waived the fee for this engagement, so the rate is zero.
    Waived,
}

/// Read-only preview of every fee component applied to a hypothetical
/// milestone payout (issue #542). Produced by `get_fee_quote` from the same
/// helpers `confirm_milestone` uses, so the numbers cannot drift.
#[contracttype]
#[derive(Clone)]
pub struct FeeQuote {
    /// Full milestone share before any fee, including top-up growth.
    pub gross_amount: i128,
    /// Which branch of the fee configuration supplied the base rate.
    pub base_bps_source: FeeBpsSource,
    /// Rate after referral discount, in basis points (cap 10,000).
    pub effective_bps: u32,
    /// Basis points removed by a recognised referrer's discount.
    pub referral_discount: u32,
    /// Amount by which the admin fee floor raised the bps-derived fee.
    pub floor_adjustment: i128,
    /// New rebate credit created by this payout.
    pub rebate_credit: i128,
    /// Arbiter fee charged when the milestone is disputed; `None` otherwise.
    pub arbiter_fee: Option<i128>,
    /// Amount left for the recruiter side after platform and arbiter fees.
    pub net_recruiter_amount: i128,
}

/// Who issued a verification badge (issue #661), returned by
/// `get_recruiter_verification` / `get_company_verification`.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct VerificationRecord {
    /// The admin or registered attester that issued the badge.
    pub issuer: Address,
    /// Ledger at which the badge was issued.
    pub issued_at_ledger: u32,
}

/// Owner of a candidate commitment for a company (issue #675).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct CandidateOwner {
    /// Recruiter that registered the commitment first.
    pub recruiter: Address,
    /// Engagement the commitment was registered against. Cleared when that
    /// engagement is cancelled.
    pub engagement_id: String,
    /// Ledger at which ownership began; ownership expires
    /// `ownership_window_ledgers` later.
    pub registered_at_ledger: u32,
}

/// One entry of a token's insured-engagement index (issue #794). Terminal
/// engagements stay listed; `status` reports where each one stands.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct InsuredEngagement {
    pub engagement_id: String,
    pub status: EngagementStatus,
}

/// Time-to-fill statistics for a company or recruiter (issue #792). A
/// placement's time-to-fill runs from engagement creation, or from the
/// replacement request that reopened it, to the ledger its `Placement`
/// milestone was confirmed. Seconds are estimated from the configured
/// ledgers-per-day rate.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct TimeToFill {
    pub placements: u32,
    pub total_ledgers: u64,
    pub average_ledgers: u64,
    pub average_seconds: u64,
}

/// Company-proposed change to a retainer instalment amount (issue #800),
/// stored under `DataKey4::RetainerChange` until the recruiter accepts or it
/// expires.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct RetainerChangeProposal {
    pub proposer: Address,
    // Instalment amount when the change was proposed; acceptance fails if
    // it has since changed.
    pub current_amount: i128,
    pub new_amount: i128,
    pub expires_at_ledger: u32,
}

/// Fee quote / payout breakdown for a gross milestone amount (issue #670).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct PayoutBreakdown {
    pub gross: i128,
    pub platform_fee: i128,
    pub withholding: i128,
    /// Candidate referrer share carved out of the net (issue #752). Quoted as
    /// a Placement payout; Retention and Retainer payouts never pay it.
    pub candidate_referral: i128,
    pub net: i128,
    pub total_bps: u32,
}

/// Terms of a [`MilestoneKind::FixedRetainer`] milestone (issue #802).
#[contracttype]
#[derive(Clone, PartialEq, Debug)]
pub struct RetainerSchedule {
    /// Ledgers between instalment unlocks. Must be non-zero.
    pub interval_ledgers: u32,
    /// Number of instalments agreed up front. Must be non-zero.
    pub max_instalments: u32,
}

/// Progress of a retainer milestone, returned by `get_retainer_progress`
/// (issue #802).
#[contracttype]
#[derive(Clone, PartialEq, Debug)]
pub struct RetainerProgress {
    /// Instalments claimed so far.
    pub claimed: u32,
    /// Agreed instalment count; `None` for an unbounded retainer.
    pub total: Option<u32>,
    /// Gross amount released by the claimed instalments.
    pub released: i128,
}

/// Certificate a withholding address attached for one recruiter, token and
/// UTC calendar year (issue #803).
#[contracttype]
#[derive(Clone, PartialEq, Debug)]
pub struct WithholdingCertificate {
    /// Hash of the off-chain withholding certificate document.
    pub certificate_hash: BytesN<32>,
    /// Amount withheld by this address for the period when it was attached.
    pub amount: i128,
    /// Ledger at which the certificate was (last) attached.
    pub attached_at_ledger: u32,
}

/// Point-in-time reputation attestation for a recruiter (issue #766).
/// Built from the same counters as `get_recruiter_rating` and
/// `get_party_dispute_stats`, plus a count of the recruiter's completed
/// engagements. `hash` is `sha256` over the canonical encoding of the other
/// fields (see `snapshot_reputation`), so off-chain consumers can verify it.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct ReputationSnapshot {
    /// Engagements the recruiter currently holds that are `Completed`.
    pub completed_count: u32,
    /// Number of star ratings received (`RatingSummary::rating_count`).
    pub rating_count: u32,
    /// Lifetime average rating as stars × 100 (0 when unrated).
    pub average_rating_x100: u32,
    /// Dispute counters for the recruiter address (`get_party_dispute_stats`).
    pub dispute_stats: DisputeStats,
    /// Ledger sequence at which the snapshot was taken.
    pub ledger: u32,
    /// `sha256` commitment over the fields above and the recruiter address.
    pub hash: BytesN<32>,
}

/// A sponsor's stake behind a recruiter (issue #765), stored under
/// `DataKey4::SponsorStake(recruiter, sponsor)`. Its `amount` is also counted
/// in the recruiter's `RecruiterStake::amount`, so it earns the tier bonus.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct SponsorStake {
    /// Token the sponsored stake is held in; always the configured stake token.
    pub token: Address,
    /// Active sponsored stake.
    pub amount: i128,
    /// Sponsored stake queued by `unstake_sponsor_stake`, paid out only to the
    /// sponsor by `withdraw_sponsor_stake`.
    pub unbonding_amount: i128,
    /// Ledger at or after which `unbonding_amount` can be withdrawn.
    pub unbonding_release_ledger: u32,
}

/// Pending external reference change (issue #791).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct ExternalRefChangeProposal {
    pub proposer: Address,
    pub proposed_by_company: bool,
    pub new_external_ref: String,
    /// Last ledger at which the proposal can be accepted.
    pub expires_at_ledger: u32,
}

/// Issue #750: exclusive search mandate on a `(company, job_title)` pair,
/// stored under `DataKey4::ExclusiveMandate`.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExclusiveMandate {
    /// Recruiter holding exclusivity on the role.
    pub recruiter: Address,
    /// Ledger at which the mandate lapses (exclusive).
    pub until_ledger: u32,
    /// Engagement that granted the mandate; cancelling it ends the mandate.
    pub engagement_id: String,
}

/// Admin oracle stake settings (issue #788).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct OracleStakeConfig {
    pub token: Address,
    /// Stake `add_placement_oracle` requires; `0` requires none.
    pub min_stake: i128,
    pub unbonding_ledgers: u32,
}

/// A placement oracle's stake (issue #788).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct OracleStake {
    pub token: Address,
    pub amount: i128,
    pub unbonding: bool,
    /// Ledger from which an unbonding stake can be withdrawn.
    pub release_ledger: u32,
}

/// Fraud case on an oracle-confirmed milestone (issue #788).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct OracleFraudCase {
    pub oracle: Address,
    pub reporter: Address,
    pub reported_at_ledger: u32,
    pub status: OracleFraudStatus,
    pub approvals: Vec<Address>,
    pub rejections: Vec<Address>,
    pub slashed_amount: i128,
}

