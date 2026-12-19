use soroban_sdk::{contractimpl, xdr::ToXdr, Address, Env, String, Symbol, Vec};
use crate::*;
use soroban_sdk::{contractimpl, Address, Env, String, Symbol};

#[contractimpl]
impl HireSettleContract {
    // ----------------------------------------------------------
    // ISSUE #470 — RECRUITER RATINGS
    // ----------------------------------------------------------

    /// Company rates the recruiter of a completed engagement with 1–5 stars.
    /// Each engagement can be rated at most once; the rating is added to the
    /// recruiter's running `RatingSummary`.
    ///
    /// # Panics
    /// - `"ContractPaused"` — the contract is paused.
    /// - `"InvalidRating"` — `stars` is outside 1–5.
    /// - `"unauthorized"` — caller is not the engagement's company or co-signer.
    /// - `"EngagementNotCompleted"` — the engagement is not `Completed`.
    /// - `"AlreadyRated"` — this engagement has already been rated.
    /// - `"RatingWindowClosed"` — the admin rating window has elapsed since completion.
    ///
    /// # Events
    /// Emits `("recruiter_rated", engagement_id)` with `(recruiter, stars)`.
    pub fn rate_recruiter(env: Env, company: Address, engagement_id: String, stars: u32) {
        Self::rate_recruiter_internal(env, company, engagement_id, stars, None);
    }

    /// Rate the recruiter and anchor an off-chain written review by its hash
    /// (issue #595). The hash follows the same size limit as a proof hash and
    /// is queryable with [`Self::get_engagement_review`]. All rating rules are
    /// identical to [`Self::rate_recruiter`].
    pub fn rate_recruiter_with_review(
        env: Env,
        company: Address,
        engagement_id: String,
        stars: u32,
        review_hash: String,
    ) {
        if review_hash.is_empty() {
            panic!("InvalidReviewHash");
        }
        if review_hash.len() > Self::get_max_proof_hash_length_internal(&env) {
            panic!("ReviewHashTooLong");
        }
        Self::rate_recruiter_internal(env, company, engagement_id, stars, Some(review_hash));
    }

    fn rate_recruiter_internal(
        env: Env,
        company: Address,
        engagement_id: String,
        stars: u32,
        review_hash: Option<String>,
    ) {
        Self::assert_not_paused(&env);
        company.require_auth();

        if !(MIN_RATING_STARS..=MAX_RATING_STARS).contains(&stars) {
            panic!("InvalidRating");
        }

        let engagement = Self::get_engagement_internal(&env, &engagement_id);

        if !Self::is_authorized_company(&env, &company, &engagement.company) {
            panic!("{}", ERR_UNAUTHORIZED);
        }

        if engagement.status != EngagementStatus::Completed {
            panic!("EngagementNotCompleted");
        }

        // ISSUE #768 — the rating window runs from the completion ledger.
        // Engagements completed before the window existed have no marker and
        // stay ratable, so the window never locks out pre-existing engagements.
        let window = Self::get_rating_window_ledgers_internal(&env);
        if window > 0 {
            if let Some(completed_at) = env
                .storage()
                .persistent()
                .get::<_, u32>(&DataKey3::EngagementCompletedAt(engagement_id.clone()))
            {
                if env.ledger().sequence() > completed_at.saturating_add(window) {
                    panic!("RatingWindowClosed");
                }
            }
        }

        let rated_key = DataKey2::EngagementRated(engagement_id.clone());
        if env.storage().persistent().has(&rated_key) {
            panic!("AlreadyRated");
        }
        env.storage().persistent().set(&rated_key, &true);
        env.storage()
            .persistent()
            .extend_ttl(&rated_key, 100_000, 6_300_000);

        // Issue #685: keep the star value per engagement so it can be read
        // back alongside the recruiter's reply.
        let stars_key = DataKey3::EngagementStars(engagement_id.clone());
        env.storage().persistent().set(&stars_key, &stars);
        env.storage()
            .persistent()
            .extend_ttl(&stars_key, 100_000, 6_300_000);

        let rating_key = DataKey2::RecruiterRating(engagement.recruiter.clone());
        let mut summary: RatingSummary =
            env.storage()
                .persistent()
                .get(&rating_key)
                .unwrap_or(RatingSummary {
                    total_stars: 0,
                    rating_count: 0,
                });
        summary.total_stars += stars as u64;
        summary.rating_count += 1;
        env.storage().persistent().set(&rating_key, &summary);
        env.storage()
            .persistent()
            .extend_ttl(&rating_key, 100_000, 6_300_000);

        let value_weight = Self::rating_value_weight(engagement.total_amount, &env);
        let engagement_rating = EngagementRating {
            stars,
            value_weight,
            rated_at_ledger: env.ledger().sequence(),
        };
        let engagement_rating_key = DataKey3::EngagementRating(engagement_id.clone());
        env.storage()
            .persistent()
            .set(&engagement_rating_key, &engagement_rating);
        env.storage()
            .persistent()
            .extend_ttl(&engagement_rating_key, 100_000, 6_300_000);

        // ISSUE #596 — recency-weighted rating. Decay the running weighted
        // totals by the configured half-life (in ledgers) before folding in
        // the new rating, so older ratings contribute exponentially less.
        let weighted_key = DataKey3::RecruiterWeightedRating(engagement.recruiter.clone());
        let mut weighted: WeightedRatingSummary = env
            .storage()
            .persistent()
            .get(&weighted_key)
            .unwrap_or(WeightedRatingSummary {
                weighted_stars: 0,
                weighted_count: 0,
                last_ledger: env.ledger().sequence(),
            });
        Self::decay_weighted_rating(&env, &mut weighted);
        weighted.weighted_stars += (stars as u64) * WEIGHTED_RATING_SCALE;
        weighted.weighted_count += WEIGHTED_RATING_SCALE;
        weighted.last_ledger = env.ledger().sequence();
        env.storage().persistent().set(&weighted_key, &weighted);
        env.storage()
            .persistent()
            .extend_ttl(&weighted_key, 100_000, 6_300_000);

        let value_weighted_key =
            DataKey3::RecruiterValueWeightedRating(engagement.recruiter.clone());
        let mut value_weighted: ValueWeightedRatingSummary = env
            .storage()
            .persistent()
            .get(&value_weighted_key)
            .unwrap_or(ValueWeightedRatingSummary {
                total_weighted_stars: 0,
                total_weight: 0,
                recent_weighted_stars: 0,
                recent_weight: 0,
                last_ledger: env.ledger().sequence(),
            });
        Self::decay_value_weighted_rating(&env, &mut value_weighted);
        let weight = u128::from(value_weight);
        value_weighted.total_weighted_stars = value_weighted
            .total_weighted_stars
            .saturating_add(weight.saturating_mul(u128::from(stars)));
        value_weighted.total_weight = value_weighted.total_weight.saturating_add(weight);
        value_weighted.recent_weighted_stars = value_weighted
            .recent_weighted_stars
            .saturating_add(weight.saturating_mul(u128::from(stars)));
        value_weighted.recent_weight = value_weighted.recent_weight.saturating_add(weight);
        value_weighted.last_ledger = env.ledger().sequence();
        env.storage()
            .persistent()
            .set(&value_weighted_key, &value_weighted);
        env.storage()
            .persistent()
            .extend_ttl(&value_weighted_key, 100_000, 6_300_000);

        // Issue #595: the review is keyed by engagement, so a recruiter
        // transfer before completion attributes it to the recruiter that
        // actually finishes the engagement (the address rated here).
        if let Some(hash) = review_hash {
            let review_key = DataKey3::EngagementReview(engagement_id.clone());
            env.storage()
                .persistent()
                .set(&review_key, &(stars, hash.clone()));
            env.storage()
                .persistent()
                .extend_ttl(&review_key, 100_000, 6_300_000);
            env.events().publish(
                (
                    Symbol::new(&env, "recruiter_review_recorded"),
                    engagement_id.clone(),
                ),
                (engagement.recruiter.clone(), hash),
            );
        }

        env.events().publish(
            (Symbol::new(&env, "recruiter_rated"), engagement_id),
            (engagement.recruiter, stars),
        );
    }

    // ----------------------------------------------------------
    // ISSUE #685 — PUBLIC RATING RESPONSE
    // ----------------------------------------------------------

    /// The recruiter rated on `engagement_id` posts a public reply, anchored
    /// by `response_hash` (same size limit as a proof hash). Each rating has
    /// one reply. The first call records it; later calls replace it only
    /// while `RATING_RESPONSE_EDIT_WINDOW_LEDGERS` have not passed since the
    /// first reply, and the window does not restart on edits.
    ///
    /// # Panics
    /// - `"ContractPaused"` — the contract is paused.
    /// - `"InvalidResponseHash"` — `response_hash` is empty.
    /// - `"ResponseHashTooLong"` — `response_hash` exceeds the proof-hash limit.
    /// - `"unauthorized"` — `responder` is not the engagement's recruiter.
    /// - `"NotRated"` — the engagement has not been rated yet.
    /// - `"RatingResponseLocked"` — the reply can no longer be edited.
    ///
    /// # Events
    /// Emits `("rating_responded", engagement_id)` with `(recruiter, response_hash)`.
    pub fn respond_to_rating(
        env: Env,
        responder: Address,
        engagement_id: String,
        response_hash: String,
    ) {
        Self::assert_not_paused(&env);
        responder.require_auth();

        if response_hash.is_empty() {
            panic!("InvalidResponseHash");
        }
        if response_hash.len() > Self::get_max_proof_hash_length_internal(&env) {
            panic!("ResponseHashTooLong");
        }

        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        if !Self::is_authorized_recruiter(&env, &responder, &engagement.recruiter) {
            panic!("{}", ERR_UNAUTHORIZED);
        }
        if !env
            .storage()
            .persistent()
            .has(&DataKey2::EngagementRated(engagement_id.clone()))
        {
            panic!("NotRated");
        }

        let key = DataKey3::RatingResponse(engagement_id.clone());
        let now = env.ledger().sequence();
        let responded_at = match env.storage().persistent().get::<_, RatingResponse>(&key) {
            Some(existing) => {
                if now
                    > existing
                        .responded_at_ledger
                        .saturating_add(RATING_RESPONSE_EDIT_WINDOW_LEDGERS)
                {
                    panic!("RatingResponseLocked");
                }
                existing.responded_at_ledger
            }
            None => now,
        };

        let record = RatingResponse {
            response_hash: response_hash.clone(),
            responded_at_ledger: responded_at,
        };
        env.storage().persistent().set(&key, &record);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);

        env.events().publish(
            (Symbol::new(&env, "rating_responded"), engagement_id),
            (engagement.recruiter, response_hash),
        );
    }

    // ----------------------------------------------------------
    // ISSUE #768 — RATING SUBMISSION WINDOW
    // ----------------------------------------------------------

    /// Admin sets how many ledgers after completion a company may still rate
    /// the recruiter. `0` disables the window (unlimited). Existing ratings
    /// are unaffected; the window only gates future rating submissions.
    pub fn set_rating_window_ledgers(env: Env, admin: Address, window_ledgers: u32) {
        Self::assert_admin(&env, &admin);
        env.storage().instance().set(
            &DataKey::Config(ConfigKey::RatingWindowLedgers),
            &window_ledgers,
        );
        env.events().publish(
            (Symbol::new(&env, "rating_window_set"),),
            window_ledgers,
        );
    }

    /// Return the configured rating window in ledgers (`0` ⇒ unlimited).
    pub fn get_rating_window_ledgers(env: Env) -> u32 {
        Self::get_rating_window_ledgers_internal(&env)
    }

    pub(crate) fn get_rating_window_ledgers_internal(env: &Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::RatingWindowLedgers))
            .unwrap_or(0)
    }

    /// Return the rating recorded for `engagement_id` together with the
    /// recruiter's reply, or `None` when the engagement has not been rated.
    pub fn get_rating_detail(env: Env, engagement_id: String) -> Option<RatingDetail> {
        if !env
            .storage()
            .persistent()
            .has(&DataKey2::EngagementRated(engagement_id.clone()))
        {
            return None;
        }
        let stars: u32 = env
            .storage()
            .persistent()
            .get(&DataKey3::EngagementStars(engagement_id.clone()))
            .unwrap_or(0);
        let reply: Option<RatingResponse> = env
            .storage()
            .persistent()
            .get(&DataKey3::RatingResponse(engagement_id));
        let (response_hash, responded_at_ledger) = match reply {
            Some(rec) => (Some(rec.response_hash), Some(rec.responded_at_ledger)),
            None => (None, None),
        };
        Some(RatingDetail {
            stars,
            response_hash,
            responded_at_ledger,
        })
    }

    /// Return the stars and review hash recorded for an engagement.
    pub fn get_engagement_review(env: Env, engagement_id: String) -> Option<(u32, String)> {
        env.storage()
            .persistent()
            .get(&DataKey3::EngagementReview(engagement_id))
    }

    /// Return the recruiter's accumulated rating, or `None` if they have never
    /// been rated.
    pub fn get_recruiter_rating(env: Env, recruiter: Address) -> Option<RatingSummary> {
        env.storage()
            .persistent()
            .get(&DataKey2::RecruiterRating(recruiter))
    }

    /// Return the value-weighted lifetime rating as stars × 100.
    pub fn get_recruiter_value_rating(env: Env, recruiter: Address) -> Option<u32> {
        let summary: ValueWeightedRatingSummary = env
            .storage()
            .persistent()
            .get(&DataKey3::RecruiterValueWeightedRating(recruiter))?;
        if summary.total_weight == 0 {
            return None;
        }
        Some((summary.total_weighted_stars.saturating_mul(100) / summary.total_weight) as u32)
    }

    pub fn set_weight_ratings_by_value(env: Env, admin: Address, enabled: bool) {
        Self::assert_admin(&env, &admin);
        env.storage()
            .instance()
            .set(&DataKey::Config(ConfigKey::WeightRatingsByValue), &enabled);
        env.events()
            .publish((Symbol::new(&env, "rating_value_weighting_set"),), enabled);
    }

    pub fn get_weight_ratings_by_value(env: Env) -> bool {
        Self::weight_ratings_by_value_internal(&env)
    }

    /// A zero cap means use the full engagement amount, safely clamped to
    /// `u64::MAX` for the stored contribution weight.
    pub fn set_rating_value_weight_cap(env: Env, admin: Address, cap: u64) {
        Self::assert_admin(&env, &admin);
        env.storage()
            .instance()
            .set(&DataKey::Config(ConfigKey::RatingValueWeightCap), &cap);
        env.events()
            .publish((Symbol::new(&env, "rating_value_cap_set"),), cap);
    }

    pub fn get_rating_value_weight_cap(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::RatingValueWeightCap))
            .unwrap_or(0)
    }

    pub fn set_rating_edit_grace_ledgers(env: Env, admin: Address, ledgers: u32) {
        Self::assert_admin(&env, &admin);
        env.storage().instance().set(
            &DataKey::Config(ConfigKey::RatingEditGraceLedgers),
            &ledgers,
        );
        env.events()
            .publish((Symbol::new(&env, "rating_edit_grace_set"),), ledgers);
    }

    pub fn get_rating_edit_grace_ledgers(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::RatingEditGraceLedgers))
            .unwrap_or(0)
    }

    /// Replace the original stars and review hash once during the configured
    /// edit grace period. A recruiter response is intentionally left intact.
    pub fn edit_rating(
        env: Env,
        company: Address,
        engagement_id: String,
        stars: u32,
        review_hash: String,
    ) {
        Self::assert_not_paused(&env);
        company.require_auth();
        if !(MIN_RATING_STARS..=MAX_RATING_STARS).contains(&stars) {
            panic!("InvalidRating");
        }
        if review_hash.is_empty() {
            panic!("InvalidReviewHash");
        }
        if review_hash.len() > Self::get_max_proof_hash_length_internal(&env) {
            panic!("ReviewHashTooLong");
        }

        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        if !Self::is_authorized_company(&env, &company, &engagement.company) {
            panic!("{}", ERR_UNAUTHORIZED);
        }
        if engagement.status != EngagementStatus::Completed {
            panic!("EngagementNotCompleted");
        }

        let rating_key = DataKey3::EngagementRating(engagement_id.clone());
        let mut rating: EngagementRating = env
            .storage()
            .persistent()
            .get(&rating_key)
            .unwrap_or_else(|| panic!("NotRated"));
        let grace = Self::get_rating_edit_grace_ledgers(env.clone());
        let now = env.ledger().sequence();
        if grace == 0 || now > rating.rated_at_ledger.saturating_add(grace) {
            panic!("RatingEditWindowClosed");
        }
        let edited_key = DataKey3::EngagementRatingEdited(engagement_id.clone());
        if env.storage().persistent().has(&edited_key) {
            panic!("RatingAlreadyEdited");
        }

        let old_stars = rating.stars;
        let summary_key = DataKey2::RecruiterRating(engagement.recruiter.clone());
        let mut summary: RatingSummary = env
            .storage()
            .persistent()
            .get(&summary_key)
            .unwrap_or_else(|| panic!("RatingSummaryMissing"));
        summary.total_stars = summary
            .total_stars
            .saturating_sub(u64::from(old_stars))
            .saturating_add(u64::from(stars));
        env.storage().persistent().set(&summary_key, &summary);
        env.storage()
            .persistent()
            .extend_ttl(&summary_key, 100_000, 6_300_000);

        let weighted_key = DataKey3::RecruiterWeightedRating(engagement.recruiter.clone());
        let mut weighted: WeightedRatingSummary = env
            .storage()
            .persistent()
            .get(&weighted_key)
            .unwrap_or_else(|| panic!("RatingSummaryMissing"));
        Self::decay_weighted_rating(&env, &mut weighted);
        let factor = Self::rating_age_factor(&env, rating.rated_at_ledger, now);
        let old_weighted_stars = (u64::from(old_stars) * WEIGHTED_RATING_SCALE)
            .saturating_mul(factor)
            / WEIGHTED_RATING_SCALE;
        let old_weighted_count =
            WEIGHTED_RATING_SCALE.saturating_mul(factor) / WEIGHTED_RATING_SCALE;
        weighted.weighted_stars = weighted
            .weighted_stars
            .saturating_sub(old_weighted_stars)
            .saturating_add(u64::from(stars) * WEIGHTED_RATING_SCALE);
        weighted.weighted_count = weighted
            .weighted_count
            .saturating_sub(old_weighted_count)
            .saturating_add(WEIGHTED_RATING_SCALE);
        env.storage().persistent().set(&weighted_key, &weighted);
        env.storage()
            .persistent()
            .extend_ttl(&weighted_key, 100_000, 6_300_000);

        let value_key = DataKey3::RecruiterValueWeightedRating(engagement.recruiter.clone());
        let mut value_weighted: ValueWeightedRatingSummary = env
            .storage()
            .persistent()
            .get(&value_key)
            .unwrap_or_else(|| panic!("RatingSummaryMissing"));
        Self::decay_value_weighted_rating(&env, &mut value_weighted);
        let weight = u128::from(rating.value_weight);
        let old_lifetime_stars = weight.saturating_mul(u128::from(old_stars));
        let old_recent_stars = old_lifetime_stars.saturating_mul(u128::from(factor))
            / u128::from(WEIGHTED_RATING_SCALE);
        let old_recent_count =
            weight.saturating_mul(u128::from(factor)) / u128::from(WEIGHTED_RATING_SCALE);
        value_weighted.total_weighted_stars = value_weighted
            .total_weighted_stars
            .saturating_sub(old_lifetime_stars)
            .saturating_add(weight.saturating_mul(u128::from(stars)));
        value_weighted.recent_weighted_stars = value_weighted
            .recent_weighted_stars
            .saturating_sub(old_recent_stars)
            .saturating_add(weight.saturating_mul(u128::from(stars)));
        value_weighted.recent_weight = value_weighted
            .recent_weight
            .saturating_sub(old_recent_count)
            .saturating_add(weight);
        env.storage().persistent().set(&value_key, &value_weighted);
        env.storage()
            .persistent()
            .extend_ttl(&value_key, 100_000, 6_300_000);

        rating.stars = stars;
        env.storage().persistent().set(&rating_key, &rating);
        env.storage()
            .persistent()
            .extend_ttl(&rating_key, 100_000, 6_300_000);
        env.storage().persistent().set(&edited_key, &true);
        env.storage()
            .persistent()
            .extend_ttl(&edited_key, 100_000, 6_300_000);
        env.storage()
            .persistent()
            .set(&DataKey3::EngagementStars(engagement_id.clone()), &stars);
        env.storage().persistent().extend_ttl(
            &DataKey3::EngagementStars(engagement_id.clone()),
            100_000,
            6_300_000,
        );
        let review_key = DataKey3::EngagementReview(engagement_id.clone());
        env.storage()
            .persistent()
            .set(&review_key, &(stars, review_hash.clone()));
        env.storage()
            .persistent()
            .extend_ttl(&review_key, 100_000, 6_300_000);

        env.events().publish(
            (Symbol::new(&env, "rating_edited"), engagement_id),
            (old_stars, stars),
        );
    }

    // ----------------------------------------------------------
    // ISSUE #766 — RECRUITER REPUTATION SNAPSHOT ATTESTATION
    // ----------------------------------------------------------

    /// Permissionless. Compute the recruiter's current reputation (completed
    /// engagements, rating count and average, dispute stats, ledger), store it
    /// as the recruiter's latest snapshot (replacing the previous one) and emit
    /// it. `hash` is `sha256` over the recruiter's XDR-encoded address followed
    /// by the big-endian `u32` fields in declaration order (`completed_count`,
    /// `rating_count`, `average_rating_x100`, `disputes_raised`, `disputes_won`,
    /// `disputes_lost`, `escalations`, `ledger`), so it can be recomputed off-chain.
    ///
    /// # Events
    /// Emits `("reputation_snapshot", recruiter)` with the `ReputationSnapshot`.
    pub fn snapshot_reputation(env: Env, recruiter: Address) -> ReputationSnapshot {
        let ids: Vec<String> = env
            .storage()
            .persistent()
            .get(&DataKey::RecruiterEngagements(recruiter.clone()))
            .unwrap_or_else(|| Vec::new(&env));
        let mut completed_count: u32 = 0;
        for i in 0..ids.len() {
            let id = ids.get(i).unwrap();
            // Same skip rule as `get_engagement_ids_by_status`: expired records are ignored.
            if let Some(engagement) = env
                .storage()
                .persistent()
                .get::<_, Engagement>(&DataKey::Engagement(id))
            {
                if engagement.recruiter == recruiter
                    && engagement.status == EngagementStatus::Completed
                {
                    completed_count += 1;
                }
            }
        }

        let (rating_count, average_rating_x100) = match env
            .storage()
            .persistent()
            .get::<_, RatingSummary>(&DataKey2::RecruiterRating(recruiter.clone()))
        {
            Some(summary) if summary.rating_count > 0 => (
                summary.rating_count,
                (summary.total_stars * 100 / summary.rating_count as u64) as u32,
            ),
            _ => (0, 0),
        };

        let dispute_stats = Self::get_party_dispute_stats(env.clone(), recruiter.clone());
        let ledger = env.ledger().sequence();

        let mut preimage = recruiter.clone().to_xdr(&env);
        preimage.extend_from_array(&completed_count.to_be_bytes());
        preimage.extend_from_array(&rating_count.to_be_bytes());
        preimage.extend_from_array(&average_rating_x100.to_be_bytes());
        preimage.extend_from_array(&dispute_stats.disputes_raised.to_be_bytes());
        preimage.extend_from_array(&dispute_stats.disputes_won.to_be_bytes());
        preimage.extend_from_array(&dispute_stats.disputes_lost.to_be_bytes());
        preimage.extend_from_array(&dispute_stats.escalations.to_be_bytes());
        preimage.extend_from_array(&ledger.to_be_bytes());
        let hash = env.crypto().sha256(&preimage).to_bytes();

        let snapshot = ReputationSnapshot {
            completed_count,
            rating_count,
            average_rating_x100,
            dispute_stats,
            ledger,
            hash,
        };
        let key = DataKey4::ReputationSnapshot(recruiter.clone());
        env.storage().persistent().set(&key, &snapshot);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 6_300_000);

        env.events().publish(
            (Symbol::new(&env, "reputation_snapshot"), recruiter),
            snapshot.clone(),
        );
        snapshot
    }

    /// Return the recruiter's latest stored reputation snapshot, or `None` if
    /// `snapshot_reputation` has never been called for them.
    pub fn get_reputation_snapshot(env: Env, recruiter: Address) -> Option<ReputationSnapshot> {
        env.storage()
            .persistent()
            .get(&DataKey4::ReputationSnapshot(recruiter))
    }

    // ----------------------------------------------------------
    // ISSUE #596 — RECENCY-WEIGHTED RECRUITER RATING
    // ----------------------------------------------------------

    /// Admin configures the half-life (in ledgers) used to exponentially decay
    /// a recruiter's weighted rating. A half-life of 0 disables decay (the
    /// weighted rating then tracks the lifetime average).
    pub fn set_weighted_rating_half_life(env: Env, admin: Address, half_life_ledgers: u32) {
        Self::assert_admin(&env, &admin);
        env.storage().instance().set(
            &DataKey::Config(ConfigKey::WeightedRatingHalfLife),
            &half_life_ledgers,
        );
        env.events()
            .publish((Symbol::new(&env, "weighted_hl_set"),), half_life_ledgers);
    }

    /// Return the configured weighted-rating half-life in ledgers (0 if unset).
    pub fn get_weighted_rating_half_life(env: Env) -> u32 {
        Self::get_weighted_rating_half_life_internal(&env)
    }

    /// Return the recruiter's recency-weighted rating as stars × 100, or `None`
    /// if they have never been rated. The stored weighted totals are decayed to
    /// the current ledger before the average is computed.
    pub fn get_recruiter_recent_rating(env: Env, recruiter: Address) -> Option<u32> {
        if Self::weight_ratings_by_value_internal(&env) {
            let mut weighted: ValueWeightedRatingSummary = env
                .storage()
                .persistent()
                .get(&DataKey3::RecruiterValueWeightedRating(recruiter))?;
            if weighted.recent_weight == 0 {
                return None;
            }
            Self::decay_value_weighted_rating(&env, &mut weighted);
            if weighted.recent_weight == 0 {
                return None;
            }
            return Some(
                (weighted.recent_weighted_stars.saturating_mul(100) / weighted.recent_weight)
                    as u32,
            );
        }
        let key = DataKey3::RecruiterWeightedRating(recruiter);
        let mut weighted: WeightedRatingSummary = env.storage().persistent().get(&key)?;
        if weighted.weighted_count == 0 {
            return None;
        }
        Self::decay_weighted_rating(&env, &mut weighted);
        let stars_x100 = weighted.weighted_stars.saturating_mul(100) / weighted.weighted_count;
        Some(stars_x100 as u32)
    }

    pub(crate) fn get_weighted_rating_half_life_internal(env: &Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::WeightedRatingHalfLife))
            .unwrap_or(0)
    }

    pub(crate) fn weight_ratings_by_value_internal(env: &Env) -> bool {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::WeightRatingsByValue))
            .unwrap_or(false)
    }

    pub(crate) fn rating_value_weight(amount: i128, env: &Env) -> u64 {
        let cap = Self::get_rating_value_weight_cap(env.clone());
        let amount = u64::try_from(amount.max(1)).unwrap_or(u64::MAX);
        if cap == 0 {
            amount
        } else {
            amount.min(cap.max(1))
        }
    }

    fn rating_age_factor(env: &Env, rated_at: u32, now: u32) -> u64 {
        let half_life = Self::get_weighted_rating_half_life_internal(env);
        Self::decay_factor(now.saturating_sub(rated_at) as u64, half_life as u64)
    }

    fn decay_value_weighted_rating(env: &Env, weighted: &mut ValueWeightedRatingSummary) {
        let half_life = Self::get_weighted_rating_half_life_internal(env);
        let now = env.ledger().sequence();
        if half_life == 0 || now <= weighted.last_ledger {
            weighted.last_ledger = now;
            return;
        }
        let factor = u128::from(Self::decay_factor(
            (now - weighted.last_ledger) as u64,
            half_life as u64,
        ));
        let scale = u128::from(WEIGHTED_RATING_SCALE);
        weighted.recent_weighted_stars =
            weighted.recent_weighted_stars.saturating_mul(factor) / scale;
        weighted.recent_weight = weighted.recent_weight.saturating_mul(factor) / scale;
        weighted.last_ledger = now;
    }

    /// Apply exponential decay to `weighted` for the ledgers elapsed since its
    /// `last_ledger`, using the configured half-life. Decay is applied in
    /// `WEIGHTED_RATING_SCALE` fixed-point units; a zero half-life is a no-op.
    pub(crate) fn decay_weighted_rating(env: &Env, weighted: &mut WeightedRatingSummary) {
        let half_life = Self::get_weighted_rating_half_life_internal(env);
        let now = env.ledger().sequence();
        if half_life == 0 || now <= weighted.last_ledger {
            weighted.last_ledger = now;
            return;
        }
        let elapsed = (now - weighted.last_ledger) as u64;
        let factor = Self::decay_factor(elapsed, half_life as u64);
        weighted.weighted_stars =
            weighted.weighted_stars.saturating_mul(factor) / WEIGHTED_RATING_SCALE;
        weighted.weighted_count =
            weighted.weighted_count.saturating_mul(factor) / WEIGHTED_RATING_SCALE;
        weighted.last_ledger = now;
    }

    /// Deterministic fixed-point decay factor for `elapsed` ledgers given a
    /// `half_life`, expressed in `WEIGHTED_RATING_SCALE` units. Computed as
    /// `SCALE * (1/2)^(elapsed/half_life)` using integer halving steps so the
    /// result is fully deterministic across platforms.
    pub(crate) fn decay_factor(elapsed: u64, half_life: u64) -> u64 {
        if half_life == 0 {
            return WEIGHTED_RATING_SCALE;
        }
        let mut factor = WEIGHTED_RATING_SCALE;
        let mut remaining = elapsed;
        while remaining >= half_life {
            factor /= 2;
            remaining -= half_life;
            if factor == 0 {
                return 0;
            }
        }
        // Linear interpolation for the sub-half-life remainder keeps the curve
        // smooth while staying integer-deterministic.
        if remaining > 0 {
            let step = WEIGHTED_RATING_SCALE / 2;
            let drop = step.saturating_mul(remaining) / half_life;
            factor = factor.saturating_sub(drop);
        }
        factor
    }

    // ----------------------------------------------------------
    // ISSUE #470 — RATING-BASED PROOF COOLDOWN DISCOUNT
    // ----------------------------------------------------------

    /// Admin configures how much a recruiter's average rating shortens their
    /// proof resubmission cooldown, and the floor it can never drop below.
    /// Setting `discount_per_star_ledgers` to 0 disables the discount.
    ///
    /// Named `set_cooldown_rating_discount` rather than issue #470's
    /// `set_proof_cooldown_rating_discount` to fit Soroban's 32-character
    /// contract function name limit.
    pub fn set_cooldown_rating_discount(
        env: Env,
        admin: Address,
        discount_per_star_ledgers: u32,
        min_cooldown_ledgers: u32,
    ) {
        Self::assert_admin(&env, &admin);
        env.storage().instance().set(
            &DataKey::Config(ConfigKey::ProofCooldownDiscount),
            &ProofCooldownDiscount {
                discount_per_star_ledgers,
                min_cooldown_ledgers,
            },
        );
        env.events().publish(
            (Symbol::new(&env, "cooldown_discount_set"),),
            (discount_per_star_ledgers, min_cooldown_ledgers),
        );
    }

    /// Return the configured cooldown discount curve (all zeros if unset).
    pub fn get_cooldown_rating_discount(env: Env) -> ProofCooldownDiscount {
        Self::get_proof_cooldown_discount_internal(&env)
    }

    /// Admin selects whether the proof cooldown discount uses the recruiter's
    /// lifetime rating (`false`, the default) or their recency-weighted rating
    /// (`true`).
    pub fn set_cooldown_uses_recent_rating(env: Env, admin: Address, use_recent: bool) {
        Self::assert_admin(&env, &admin);
        env.storage().instance().set(
            &DataKey::Config(ConfigKey::CooldownUsesRecentRating),
            &use_recent,
        );
        env.events()
            .publish((Symbol::new(&env, "cooldown_recent_set"),), use_recent);
    }

    /// Return whether the cooldown discount uses the recency-weighted rating.
    pub fn get_cooldown_uses_recent_rating(env: Env) -> bool {
        Self::cooldown_uses_recent_rating_internal(&env)
    }

    /// Return the proof resubmission cooldown that applies to `recruiter`:
    /// `max(min_cooldown_ledgers, base_cooldown - average_stars * discount_per_star_ledgers)`,
    /// using the recruiter's rating at read time.
    ///
    /// An unrated recruiter, or an unconfigured discount, gets the full base
    /// cooldown. The average is applied fractionally (`total_stars *
    /// discount / rating_count`, rounded down), and the result never exceeds
    /// the base cooldown, even if the floor is configured above it.
    pub fn get_effective_proof_cooldown(env: Env, recruiter: Address) -> u32 {
        Self::effective_proof_cooldown_internal(&env, &recruiter)
    }

    pub(crate) fn get_proof_cooldown_discount_internal(env: &Env) -> ProofCooldownDiscount {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::ProofCooldownDiscount))
            .unwrap_or(ProofCooldownDiscount {
                discount_per_star_ledgers: 0,
                min_cooldown_ledgers: 0,
            })
    }

    pub(crate) fn cooldown_uses_recent_rating_internal(env: &Env) -> bool {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::CooldownUsesRecentRating))
            .unwrap_or(false)
    }

    pub(crate) fn effective_proof_cooldown_internal(env: &Env, recruiter: &Address) -> u32 {
        let base = Self::get_proof_cooldown(env);
        let config = Self::get_proof_cooldown_discount_internal(env);
        if config.discount_per_star_ledgers == 0 {
            return base;
        }

        // ISSUE #596 — the admin flag selects lifetime vs recency-weighted
        // rating for the discount. Both are expressed as stars × 100 so the
        // fractional discount maths is shared.
        let stars_x100: u64 = if Self::cooldown_uses_recent_rating_internal(env) {
            match Self::get_recruiter_recent_rating(env.clone(), recruiter.clone()) {
                Some(v) => v as u64,
                None => return base,
            }
        } else {
            let summary: Option<RatingSummary> = env
                .storage()
                .persistent()
                .get(&DataKey2::RecruiterRating(recruiter.clone()));
            match summary {
                Some(s) if s.rating_count > 0 => {
                    s.total_stars.saturating_mul(100) / s.rating_count as u64
                }
                _ => return base,
            }
        };

        let discount = stars_x100.saturating_mul(config.discount_per_star_ledgers as u64) / 100;
        let discounted = (base as u64).saturating_sub(discount) as u32;
        discounted.max(config.min_cooldown_ledgers).min(base)
    }
}
