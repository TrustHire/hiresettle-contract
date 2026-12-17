use soroban_sdk::{contractimpl, Address, Env, Symbol, Vec};
use crate::*;

#[contractimpl]
impl HireSettleContract {
    // ----------------------------------------------------------
    // ISSUE #783 — RECRUITER AGENCY ACCOUNTS
    // ----------------------------------------------------------

    /// Register `agency` as an agency account with no members yet.
    ///
    /// # Caller
    /// `agency` — must sign the transaction.
    ///
    /// # Panics
    /// - `"AgencyAlreadyRegistered"` — `agency` is already registered.
    ///
    /// # Events
    /// `("agency_registered",)` with `agency`.
    pub fn register_agency(env: Env, agency: Address) {
        agency.require_auth();
        let key = DataKey::Ext(ExtKey::AgencyMembers(agency.clone()));
        if env.storage().persistent().has(&key) {
            panic!("AgencyAlreadyRegistered");
        }
        env.storage()
            .persistent()
            .set(&key, &Vec::<Address>::new(&env));
        env.storage().persistent().extend_ttl(&key, 100_000, 6_300_000);
        env.events()
            .publish((Symbol::new(&env, "agency_registered"),), agency);
    }

    /// Add `recruiter` to `agency`. Both must sign: the agency invites and the
    /// recruiter consents. A recruiter belongs to at most one agency.
    ///
    /// Membership does not change any engagement the recruiter already holds.
    ///
    /// # Caller
    /// `agency` and `recruiter` — both must sign the transaction.
    ///
    /// # Panics
    /// - `"AgencyNotFound"` — `agency` is not registered.
    /// - `"AlreadyInAgency"` — `recruiter` already belongs to an agency
    ///   (including this one).
    ///
    /// # Events
    /// `("agency_recruiter_added", agency)` with `recruiter`.
    pub fn add_agency_recruiter(env: Env, agency: Address, recruiter: Address) {
        agency.require_auth();
        recruiter.require_auth();

        let members_key = DataKey::Ext(ExtKey::AgencyMembers(agency.clone()));
        let mut members: Vec<Address> = env
            .storage()
            .persistent()
            .get(&members_key)
            .unwrap_or_else(|| panic!("AgencyNotFound"));

        let membership_key = DataKey::Ext(ExtKey::RecruiterAgency(recruiter.clone()));
        if env.storage().persistent().has(&membership_key) {
            panic!("AlreadyInAgency");
        }

        members.push_back(recruiter.clone());
        env.storage().persistent().set(&members_key, &members);
        env.storage()
            .persistent()
            .extend_ttl(&members_key, 100_000, 6_300_000);

        env.storage().persistent().set(&membership_key, &agency);
        env.storage()
            .persistent()
            .extend_ttl(&membership_key, 100_000, 6_300_000);

        env.events().publish(
            (Symbol::new(&env, "agency_recruiter_added"), agency),
            recruiter,
        );
    }

    /// Remove `recruiter` from their agency. Only the recruiter can leave.
    ///
    /// Leaving changes membership only. Engagements the recruiter holds keep
    /// their recruiter, status, escrow and payouts.
    ///
    /// # Caller
    /// `recruiter` — must sign the transaction.
    ///
    /// # Panics
    /// - `"NotInAgency"` — `recruiter` does not belong to an agency.
    ///
    /// # Events
    /// `("agency_recruiter_left", agency)` with `recruiter`.
    pub fn leave_agency(env: Env, recruiter: Address) {
        recruiter.require_auth();

        let membership_key = DataKey::Ext(ExtKey::RecruiterAgency(recruiter.clone()));
        let agency: Address = env
            .storage()
            .persistent()
            .get(&membership_key)
            .unwrap_or_else(|| panic!("NotInAgency"));

        let members_key = DataKey::Ext(ExtKey::AgencyMembers(agency.clone()));
        let members: Vec<Address> = env
            .storage()
            .persistent()
            .get(&members_key)
            .unwrap_or(Vec::new(&env));
        let mut remaining: Vec<Address> = Vec::new(&env);
        for member in members.iter() {
            if member != recruiter {
                remaining.push_back(member);
            }
        }
        env.storage().persistent().set(&members_key, &remaining);
        env.storage()
            .persistent()
            .extend_ttl(&members_key, 100_000, 6_300_000);
        env.storage().persistent().remove(&membership_key);

        env.events().publish(
            (Symbol::new(&env, "agency_recruiter_left"), agency),
            recruiter,
        );
    }

    /// The agency `recruiter` belongs to, or `None` if they belong to none.
    pub fn get_recruiter_agency(env: Env, recruiter: Address) -> Option<Address> {
        env.storage()
            .persistent()
            .get(&DataKey::Ext(ExtKey::RecruiterAgency(recruiter)))
    }

    /// The recruiters currently in `agency`, or an empty list if it is not
    /// registered.
    pub fn get_agency_members(env: Env, agency: Address) -> Vec<Address> {
        env.storage()
            .persistent()
            .get(&DataKey::Ext(ExtKey::AgencyMembers(agency)))
            .unwrap_or(Vec::new(&env))
    }

    /// Aggregate reputation across the current members of `agency`: member
    /// count plus the sum of every member's star ratings and rating count.
    /// Average rating is `total_stars / rating_count`.
    ///
    /// # Panics
    /// - `"AgencyNotFound"` — `agency` is not registered.
    pub fn get_agency_stats(env: Env, agency: Address) -> AgencyStats {
        let members: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey::Ext(ExtKey::AgencyMembers(agency)))
            .unwrap_or_else(|| panic!("AgencyNotFound"));

        let mut stats = AgencyStats {
            member_count: members.len(),
            total_stars: 0,
            rating_count: 0,
        };
        for member in members.iter() {
            if let Some(summary) = Self::get_recruiter_rating(env.clone(), member) {
                stats.total_stars += summary.total_stars;
                stats.rating_count += summary.rating_count;
            }
        }
        stats
    }
}
