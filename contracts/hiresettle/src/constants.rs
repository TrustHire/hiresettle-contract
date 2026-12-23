//! Numeric/default configuration constants used throughout the contract.

pub(crate) const MAX_PLATFORM_FEE_BPS: u32 = 500;
/// Maximum number of weighted fee treasuries (issue #540).
pub(crate) const MAX_FEE_TREASURIES: u32 = 10;
pub(crate) const MAX_ARBITER_FEE_BPS: u32 = 200;
/// Maximum mediator fee deducted from the recruiter's accepted settlement share.
pub(crate) const MAX_MEDIATOR_FEE_BPS: u32 = 10_000;
/// Default recruiter swap-slippage tolerance for converted payouts
/// (issue #549): 100 bps = 1 %.
pub(crate) const DEFAULT_MAX_SLIPPAGE_BPS: u32 = 100;
pub(crate) const FULL_SPLIT_BPS: u32 = 10_000;
/// Maximum number of entries in an N-way recruiter split (issue #574).
pub(crate) const MAX_RECRUITER_SPLITS: u32 = 5;
/// Upper bound for `set_min_quorum_ratio_bps` (issue #502): 10 000 bps
/// (100 %) forces a unanimous panel.
pub(crate) const MAX_MIN_QUORUM_RATIO_BPS: u32 = 10_000;

pub(crate) const LEDGERS_PER_DAY: u32 = 17_280; // 86 400s ÷ 5s per ledger
/// Default length of the commit-reveal commit phase (issue #656): ~5 minutes.
pub(crate) const DEFAULT_COMMIT_PHASE_LEDGERS: u32 = 60;
/// Default dispute evidence window in ledgers (issue #657). `0` preserves the
/// current behaviour: voting opens immediately when a dispute is raised.
pub(crate) const DEFAULT_EVIDENCE_WINDOW_LEDGERS: u32 = 0;
pub(crate) const DEFAULT_PROOF_COOLDOWN: u32 = 2_880; // ~4 hours
pub(crate) const DEFAULT_MAX_RETENTION_DAYS: u32 = 365;
pub(crate) const DEFAULT_MAX_MILESTONES: u32 = 10;
pub(crate) const DEFAULT_INACTIVITY_TIMEOUT_LEDGERS: u32 = 1_036_800; // ~60 days
pub(crate) const DEFAULT_STORAGE_TTL_EXTEND_TO: u32 = 1_036_800; // ~60 days
pub(crate) const DEFAULT_VERSION: &str = "0.2.0";
/// Maximum length (in characters) of a `request_replacement` reason string
/// (issue #51). Mirrors the dispute-reason cap to keep storage bounded.
pub(crate) const MAX_REPLACEMENT_REASON_LEN: u32 = 128;
/// Maximum length (in characters) of a `pause_engagement` reason string (issue #327).
pub(crate) const MAX_PAUSE_REASON_LEN: u32 = 128;
/// Maximum length (in characters) of a `hold_milestone` reason string (issue #492).
pub(crate) const MAX_HOLD_REASON_LEN: u32 = 128;
/// Maximum length (in characters) of a milestone invoice reference (issue #669).
pub(crate) const MAX_INVOICE_REF_LEN: u32 = 64;
/// Maximum length (in characters) of an engagement external reference (issue #572).
pub(crate) const MAX_EXTERNAL_REF_LEN: u32 = 64;

/// Maximum placement oracles per engagement (issue #787). Bounds the per-vote
/// tally, which reads every oracle's vote.
pub(crate) const MAX_PLACEMENT_ORACLES: u32 = 8;
pub(crate) const DEFAULT_MIN_ENGAGEMENT_AMOUNT: i128 = 100_000; // 0.01 USDC
pub(crate) const DEFAULT_CONFIRM_WINDOW_LEDGERS: u32 = 86_400; // ~5 days
pub(crate) const DEFAULT_DISPUTE_WINDOW_LEDGERS: u32 = 51_840; // ~3 days
pub(crate) const MAX_VERSION_LENGTH: u32 = 32;
pub(crate) const MAX_PROOF_HASH_LENGTH: u32 = 200;
pub(crate) const MAX_ENGAGEMENT_ID_LENGTH: u32 = 64;
pub(crate) const DEFAULT_MAX_ACTIVE_PER_COMPANY: u32 = 50;
/// Default maximum number of replacements allowed per engagement (issue #31).
pub(crate) const DEFAULT_MAX_REPLACEMENTS: u32 = 3;
/// Default deadline, in ledgers, for the super-arbiter to resolve an
/// escalated dispute before `resolve_escalation_timeout` can auto-favor the
/// recruiter (issue #318). Mirrors the default dispute window (~3 days).
pub(crate) const DEFAULT_SUPER_ARBITER_RESPONSE_WINDOW_LEDGERS: u32 = 51_840;
/// Maximum number of tags stored on an engagement (issue #248).
pub(crate) const MAX_TAGS: u32 = 10;
/// Maximum length, in characters, of a single engagement tag (issue #248).
pub(crate) const MAX_TAG_LENGTH: u32 = 32;
/// Maximum length, in characters, of an engagement's department name (issue #782).
pub(crate) const MAX_DEPARTMENT_LENGTH: u32 = 64;
/// Selection weight given to arbiter-pool members with no dispute history yet
/// (issue #468): the midpoint of the 1–100 weight range, so newcomers are
/// neither favoured nor excluded.
pub(crate) const DEFAULT_ARBITER_SELECTION_WEIGHT: u32 = 50;
/// Average response time, in ledgers, at which an arbiter's speed score is
/// halved in `get_arbiter_selection_weight` (issue #468). ~1 day.
pub(crate) const ARBITER_RESPONSE_REFERENCE_LEDGERS: u64 = 17_280;
/// TTL for a pending dispute-window override proposal (issue #469). ~1 day.
pub(crate) const DISPUTE_WINDOW_PROPOSAL_TTL_LEDGERS: u32 = 17_280;
/// Default TTL for amendment / split-amendment proposals (~1 day).
pub(crate) const DEFAULT_AMENDMENT_TTL_LEDGERS: u32 = 17_280;
/// `milestone_index` reported in `platform_fee_collected` for the fee taken on
/// a negotiated cancellation's recruiter compensation (issue #576), which is
/// not tied to any single milestone.
pub(crate) const CANCELLATION_FEE_MILESTONE_INDEX: u32 = u32::MAX;
/// FIFO cap on per-engagement split amendment log entries (issue #471).
pub(crate) const MAX_AMENDMENT_LOG_ENTRIES: u32 = 20;
/// FIFO cap on per-engagement dispute history entries (issue #501).
pub(crate) const MAX_DISPUTE_HISTORY_ENTRIES: u32 = 50;
/// FIFO cap on per-engagement status history entries (issue #501).
pub(crate) const MAX_STATUS_HISTORY_ENTRIES: u32 = 50;
/// FIFO cap on per-engagement notes (issue #778).
pub(crate) const MAX_ENGAGEMENT_NOTES: u32 = 50;
/// Maximum number of sibling hashes accepted by `verify_proof_inclusion`
/// (issue #486). 32 levels covers 2^32 evidence items, far beyond any real
/// milestone, and bounds the hashing cost of the read-only helper.
pub(crate) const MAX_MERKLE_PROOF_DEPTH: u32 = 32;
/// Prefix of the `proof_hash` string recorded on a milestone when its proof
/// is committed as a Merkle root (issue #486), followed by the root in hex.
pub(crate) const MERKLE_ROOT_PROOF_PREFIX: &str = "merkle:";

/// Minimum stars accepted by `rate_recruiter` (issue #470).
pub(crate) const MIN_RATING_STARS: u32 = 1;
/// Maximum stars accepted by `rate_recruiter` (issue #470).
pub(crate) const MAX_RATING_STARS: u32 = 5;
/// Default window for emergency pause votes to accumulate (issue #474).
pub(crate) const DEFAULT_EMERGENCY_VOTE_WINDOW_LEDGERS: u32 = 1_728;
/// Sensitive-setter function ids for cosigner gating (issue #473).
/// `fn_id` of a bare `propose_config_change` proposal: accepting it applies nothing.
pub(crate) const FN_CONFIG_CHANGE_NOOP: u32 = 0;
pub(crate) const FN_SET_PLATFORM_FEE: u32 = 1;
pub(crate) const FN_SET_TOKEN_ALLOWLIST_ENABLED: u32 = 2;
pub(crate) const FN_SET_REFERRAL_DISCOUNT_BPS: u32 = 3;
pub(crate) const FN_SET_ARBITER_FEE: u32 = 4;
pub(crate) const FN_SET_MIN_AMOUNT: u32 = 5;
pub(crate) const FN_SET_FEE_REBATE_BPS: u32 = 6;
/// `recover_stray_tokens` (issue #672). Mark it sensitive with
/// `set_sensitive_functions` to require the config cosigner's acceptance.
pub(crate) const FN_RECOVER_STRAY_TOKENS: u32 = 7;
/// Maximum size of an open offer's `eligible_recruiters` allowlist
/// (issue #677). Bounds the scan in `accept_engagement`.
pub(crate) const MAX_ELIGIBLE_RECRUITERS: u32 = 20;
/// Maximum applications stored per open offer (issue #757). Applicants must be
/// eligible recruiters, so this matches the allowlist bound.
pub(crate) const MAX_OPEN_OFFER_APPLICATIONS: u32 = MAX_ELIGIBLE_RECRUITERS;
/// Per-function pause ids for `set_function_paused` (issue #589). They share
/// the same `u32` id scheme as the sensitive setters but live in a disjoint
/// range so the two features never collide.
pub(crate) const FN_CREATE_ENGAGEMENT: u32 = 10;
pub(crate) const FN_CONFIRM_MILESTONE: u32 = 11;
pub(crate) const FN_BATCH_CONFIRM_MILESTONES: u32 = 12;
pub(crate) const FN_RAISE_DISPUTE: u32 = 13;
pub(crate) const FN_SUBMIT_PROOF: u32 = 14;
pub(crate) const FN_CANCEL_ENGAGEMENT: u32 = 15;
pub(crate) const FN_TOP_UP_ESCROW: u32 = 16;
pub(crate) const FN_UNLOCK_MILESTONE: u32 = 17;

/// Default risk-score points per active dispute (issue #480).
pub(crate) const DEFAULT_RISK_DISPUTE_WEIGHT: u32 = 30;
/// Default risk-score points per recruiter replacement (issue #480).
pub(crate) const DEFAULT_RISK_REPLACEMENT_WEIGHT: u32 = 20;
/// Default risk-score points per granted milestone extension (issue #480).
pub(crate) const DEFAULT_RISK_EXTENSION_WEIGHT: u32 = 10;

/// Storage layout version this WASM expects (issue #693). `init` stamps this
/// value on fresh deployments; contracts upgraded from an older WASM are left
/// at their stored version and must call `migrate` before any state-changing
/// entry point will accept calls.
pub(crate) const EXPECTED_STORAGE_SCHEMA_VERSION: u32 = 1;
/// Implicit version of storage written by deployments made before issue #693
/// introduced explicit schema versioning.
pub(crate) const LEGACY_STORAGE_SCHEMA_VERSION: u32 = 0;

/// Schema version stamped onto every emitted event (issue #585).
///
/// Bump this whenever any event's topics or data change so indexers can
/// detect payload-shape changes instead of breaking silently. The value is
/// appended as the last topic of every `env.events().publish` call and is
/// exposed to off-chain consumers via `get_event_schema_version()`.
#[allow(dead_code)]
pub(crate) const EVENT_SCHEMA_VERSION: u32 = 1;

/// Fixed-point scale for recency-weighted ratings (issue #596).
pub(crate) const WEIGHTED_RATING_SCALE: u64 = 1_000_000;

/// Default TTL, in ledgers, for a pending config change proposal (~1 day).
pub(crate) const DEFAULT_CONFIG_CHANGE_TTL: u32 = 17_280;

/// Maximum number of recruiter stake tiers (issue #663).
pub(crate) const MAX_RECRUITER_STAKE_TIERS: u32 = 10;
/// Default ledgers unstaked recruiter stake waits before withdrawal
/// (issue #663): ~7 days.
pub(crate) const DEFAULT_STAKE_UNBONDING_DELAY_LEDGERS: u32 = 120_960;
/// Ledgers an underwriter's withdrawn shares wait before they can be claimed
/// (issue #761): ~7 days.
pub(crate) const UNDERWRITING_UNBONDING_DELAY_LEDGERS: u32 = 120_960;
/// Ledgers an arbiter panel has to approve a filed insurance claim (issue
/// #760) before it lapses: ~3 days, matching the dispute window.
pub(crate) const INSURANCE_CLAIM_VOTING_LEDGERS: u32 = 51_840;
/// FIFO cap on per-milestone proof history entries (issue #666).
pub(crate) const MAX_PROOF_HISTORY_ENTRIES: u32 = 20;
/// Maximum number of job-category specialization tags a pool arbiter may
/// carry (issue #683).
pub(crate) const MAX_ARBITER_SPECIALIZATIONS: u32 = 8;
/// Maximum number of pre-approved arbiters a company may list (issue #751).
pub(crate) const MAX_PREFERRED_ARBITERS: u32 = 10;
/// Maximum length, in bytes, of a cancellation reason (issue #700).
pub(crate) const MAX_CANCEL_REASON_LEN: u32 = 128;
/// Ledgers after the first public rating reply during which the recruiter may
/// edit it (issue #685). ~1 day.
pub(crate) const RATING_RESPONSE_EDIT_WINDOW_LEDGERS: u32 = 17_280;
/// Default rolling window, in ledgers, that a per-token outflow circuit
/// breaker measures its outflow limit over (issue #690). ~1 day.
pub(crate) const DEFAULT_CIRCUIT_BREAKER_WINDOW_LEDGERS: u32 = 17_280;
/// Sensitive-setter function id for `set_token_outflow_limit` (issue #690):
/// the per-token outflow cap may only be raised via a co-signed config change.
pub(crate) const FN_SET_TOKEN_OUTFLOW_LIMIT: u32 = 18;

/// Maximum number of weighted payout routes a recruiter may set (issue #799).
pub(crate) const MAX_PAYOUT_ROUTES: u32 = 5;

/// Domain tag prefixed to the payload of a relayed, signed milestone
/// confirmation (issue #798).
pub(crate) const SIGNED_CONFIRM_DOMAIN: &str = "hiresettle:confirm_milestone_signed:v1";

/// Maximum length, in bytes, of a promo code redeemed at `create_engagement` (issue #759).
pub(crate) const MAX_PROMO_CODE_LEN: u32 = 64;

/// Default cap on the referral and promo discounts combined, in bps (issue #759).
/// Equal to the max platform fee, so it never trims an existing referral discount.
pub(crate) const DEFAULT_MAX_STACKED_DISCOUNT_BPS: u32 = MAX_PLATFORM_FEE_BPS;

/// Maximum number of engagements a scoped company team member may be limited
/// to (`add_company_member`'s `engagement_ids`). Bounds the scope scan on
/// every confirm and dispute.
pub(crate) const MAX_COMPANY_MEMBER_SCOPE: u32 = 20;

/// Maximum number of distinct sponsors backing one recruiter's stake
/// (issue #765).
pub(crate) const MAX_STAKE_SPONSORS: u32 = 20;

/// Largest page `get_insured_engagements` returns; bigger requests are
/// clamped (issue #794).
pub(crate) const MAX_INSURED_PAGE_SIZE: u32 = 100;

/// Largest page `get_engagements_by_oracle` returns (issue #793).
pub(crate) const MAX_ORACLE_ENGAGEMENTS_PAGE_SIZE: u32 = 100;

/// Largest page `get_open_offers` returns (issue #795).
pub(crate) const MAX_OPEN_OFFERS_PAGE_SIZE: u32 = 50;
