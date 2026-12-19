//! Issue #795: discovery index of unclaimed open offers (issue #677).
//!
//! `is_open_offer` only answers for one engagement at a time. This module
//! keeps every unclaimed open offer in a dense, position-addressed index so
//! recruiters can page through them:
//!
//! - `OpenOfferCount` — number of indexed offers.
//! - `OpenOfferAt(i)` — engagement id at position `i` (`0..count`).
//! - `OpenOfferPos(id)` — position of `id`, for O(1) removal.
//!
//! An offer is added by `create_open_engagement` and removed by
//! `clear_offer_state`, which every exit from `Offered` goes through: claim
//! (`accept_engagement`, `accept_counter_offer`), `withdraw_offer` and
//! `expire_engagement`. Removal swaps the last entry into the freed slot, so
//! the listing order is not stable across removals.
//!
//! Both listing queries take a 0-indexed `page`; `page_size` is clamped to
//! `MAX_OPEN_OFFERS_PAGE_SIZE` (50), and a `page_size` of 0 or a page past
//! the end returns an empty vec. `get_open_offers_for_recruiter` keeps the
//! offers whose allowlist names the recruiter, or a recruiter whose
//! registered co-signer it is, and paginates over those matches. It scans
//! the whole index, so call it by simulation rather than in a transaction.

use soroban_sdk::{contractimpl, Address, Env, String, Vec};
use crate::*;

#[contractimpl]
impl HireSettleContract {
    /// Unclaimed open offers, paginated (issue #795).
    pub fn get_open_offers(env: Env, page: u32, page_size: u32) -> Vec<String> {
        Self::open_offers_page(&env, None, page, page_size)
    }

    /// Open offers `recruiter` may claim (issue #795).
    pub fn get_open_offers_for_recruiter(
        env: Env,
        recruiter: Address,
        page: u32,
        page_size: u32,
    ) -> Vec<String> {
        Self::open_offers_page(&env, Some(recruiter), page, page_size)
    }

    /// Shared body of the two listing queries: walk the index in order,
    /// keep the offers `recruiter` may claim (every offer when `None`), and
    /// return the `page`-th run of at most `page_size` matches.
    fn open_offers_page(
        env: &Env,
        recruiter: Option<Address>,
        page: u32,
        page_size: u32,
    ) -> Vec<String> {
        let mut out = Vec::new(env);
        let size = page_size.min(MAX_OPEN_OFFERS_PAGE_SIZE);
        if size == 0 {
            return out;
        }
        let skip = page.saturating_mul(size);
        let total = Self::open_offer_count(env);
        // Without a filter every entry matches, so jump straight to the page.
        let first = if recruiter.is_none() { skip.min(total) } else { 0 };
        let mut matched = first;
        for i in first..total {
            let id = match Self::open_offer_at(env, i) {
                Some(id) => id,
                None => continue,
            };
            if let Some(recruiter) = &recruiter {
                let eligible = Self::eligible_recruiters_internal(env, &id)
                    .unwrap_or_else(|| Vec::new(env));
                if !eligible
                    .iter()
                    .any(|candidate| Self::is_authorized_recruiter(env, recruiter, &candidate))
                {
                    continue;
                }
            }
            if matched >= skip {
                out.push_back(id);
                if out.len() >= size {
                    break;
                }
            }
            matched = matched.saturating_add(1);
        }
        out
    }

    /// Add `engagement_id` to the open-offer index. No-op if already indexed.
    pub(crate) fn index_open_offer(env: &Env, engagement_id: &String) {
        let pos_key = DataKey4::OpenOfferPos(engagement_id.clone());
        if env.storage().persistent().has(&pos_key) {
            return;
        }
        let count = Self::open_offer_count(env);
        let at_key = DataKey4::OpenOfferAt(count);
        env.storage().persistent().set(&at_key, engagement_id);
        env.storage().persistent().set(&pos_key, &count);
        env.storage()
            .persistent()
            .set(&DataKey4::OpenOfferCount, &(count + 1));
        for key in [at_key, pos_key, DataKey4::OpenOfferCount] {
            env.storage().persistent().extend_ttl(&key, 100_000, 6_300_000);
        }
    }

    /// Remove `engagement_id` from the open-offer index by moving the last
    /// entry into its slot. No-op if it is not indexed.
    pub(crate) fn unindex_open_offer(env: &Env, engagement_id: &String) {
        let pos_key = DataKey4::OpenOfferPos(engagement_id.clone());
        let pos: u32 = match env.storage().persistent().get(&pos_key) {
            Some(pos) => pos,
            None => return,
        };
        let last = Self::open_offer_count(env).saturating_sub(1);
        if pos != last {
            if let Some(moved) = Self::open_offer_at(env, last) {
                let moved_at = DataKey4::OpenOfferAt(pos);
                let moved_pos = DataKey4::OpenOfferPos(moved.clone());
                env.storage().persistent().set(&moved_at, &moved);
                env.storage().persistent().set(&moved_pos, &pos);
                env.storage()
                    .persistent()
                    .extend_ttl(&moved_at, 100_000, 6_300_000);
                env.storage()
                    .persistent()
                    .extend_ttl(&moved_pos, 100_000, 6_300_000);
            }
        }
        env.storage()
            .persistent()
            .remove(&DataKey4::OpenOfferAt(last));
        env.storage().persistent().remove(&pos_key);
        env.storage()
            .persistent()
            .set(&DataKey4::OpenOfferCount, &last);
        env.storage()
            .persistent()
            .extend_ttl(&DataKey4::OpenOfferCount, 100_000, 6_300_000);
    }

    fn open_offer_count(env: &Env) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey4::OpenOfferCount)
            .unwrap_or(0)
    }

    fn open_offer_at(env: &Env, index: u32) -> Option<String> {
        env.storage()
            .persistent()
            .get(&DataKey4::OpenOfferAt(index))
    }
}
