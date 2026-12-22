//! Recruiter collateral bonds (issue #459), co-recruiter collateral bonds
//! (issue #506) and engagement bundles (issue #464).

use soroban_sdk::{contractimpl, token, Address, Env, String, Symbol, Vec};
use crate::*;

#[contractimpl]
impl HireSettleContract {
    // ----------------------------------------------------------
    // ISSUE #459 — RECRUITER COLLATERAL BOND
    // ----------------------------------------------------------

    /// Return `(amount, forfeited)` for the engagement's recruiter bond, or
    /// `None` if the engagement was created without one.
    pub fn get_recruiter_bond(env: Env, engagement_id: String) -> Option<(i128, bool)> {
        env.storage()
            .persistent()
            .get::<DataKey2, RecruiterBond>(&DataKey2::RecruiterBond(engagement_id))
            .map(|b| (b.amount, b.forfeited))
    }

    /// Admin sets the fraction of a recruiter bond, in basis points, that is
    /// forfeited to the company when the forfeit condition is met. The rest
    /// is returned to the recruiter. Must be ≤ 10 000; default 10 000 (100 %).
    pub fn set_bond_forfeit_bps(env: Env, admin: Address, bps: u32) {
        Self::assert_admin(&env, &admin);
        if bps > FULL_SPLIT_BPS {
            panic!("InvalidBondForfeitBps");
        }
        env.storage()
            .instance()
            .set(&DataKey::Config(ConfigKey::BondForfeitBps), &bps);
        env.events()
            .publish((Symbol::new(&env, "bond_forfeit_bps_set"),), bps);
    }

    /// Return the configured bond forfeit fraction in basis points.
    pub fn get_bond_forfeit_bps(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::BondForfeitBps))
            .unwrap_or(FULL_SPLIT_BPS)
    }

    /// Escrow the recruiter's bond at engagement creation. Caller has already
    /// validated the engagement; this only validates the amount, authorizes
    /// the recruiter and pulls the funds.
    pub(crate) fn escrow_recruiter_bond(
        env: &Env,
        engagement_id: &String,
        recruiter: &Address,
        token: &Address,
        amount: i128,
    ) {
        Self::escrow_bond(
            env,
            DataKey2::RecruiterBond(engagement_id.clone()),
            recruiter,
            token,
            amount,
        );
        env.events().publish(
            (Symbol::new(env, "recruiter_bond_posted"), engagement_id.clone()),
            amount,
        );
    }

    /// Validate `amount`, authorize `payer`, pull the funds into escrow and
    /// store a fresh bond record under `key`.
    fn escrow_bond(env: &Env, key: DataKey2, payer: &Address, token: &Address, amount: i128) {
        if amount <= 0 {
            panic!("InvalidBondAmount");
        }
        payer.require_auth();
        token::Client::new(env, token).transfer(payer, &env.current_contract_address(), &amount);
        // Issue #672: held until `settle_bonds`.
        Self::add_token_aggregate(env, DataKey3::TokenBonded(token.clone()), amount);
        env.storage().persistent().set(
            &key,
            &RecruiterBond {
                amount,
                forfeited: false,
                settled: false,
                rejected_milestones: Vec::new(env),
            },
        );
        env.storage().persistent().extend_ttl(&key, 100_000, 6_300_000);
    }

    /// Record that a dispute on `milestone_index` resolved against the
    /// recruiter's proof, on the recruiter bond and the co-recruiter bond
    /// (issue #506) independently. No-op for a bond the engagement lacks.
    pub(crate) fn bond_record_rejection(env: &Env, engagement_id: &String, milestone_index: u32) {
        for key in [
            DataKey2::RecruiterBond(engagement_id.clone()),
            DataKey2::CoRecruiterBond(engagement_id.clone()),
        ] {
            if let Some(mut bond) = env.storage().persistent().get::<DataKey2, RecruiterBond>(&key) {
                if !bond.rejected_milestones.contains(milestone_index) {
                    bond.rejected_milestones.push_back(milestone_index);
                    env.storage().persistent().set(&key, &bond);
                }
            }
        }
    }

    /// Clear the rejection mark on `milestone_index` once it is confirmed or
    /// resolved — the recruiter successfully resubmitted. Applies to both
    /// bonds; no-op for a bond the engagement lacks.
    pub(crate) fn bond_clear_rejection(env: &Env, engagement_id: &String, milestone_index: u32) {
        for key in [
            DataKey2::RecruiterBond(engagement_id.clone()),
            DataKey2::CoRecruiterBond(engagement_id.clone()),
        ] {
            if let Some(mut bond) = env.storage().persistent().get::<DataKey2, RecruiterBond>(&key) {
                if let Some(pos) = bond.rejected_milestones.first_index_of(milestone_index) {
                    bond.rejected_milestones.remove(pos);
                    env.storage().persistent().set(&key, &bond);
                }
            }
        }
    }

    /// Settle every bond on an engagement that just reached a terminal state
    /// (`Completed`, `Cancelled` or `Expired`).
    pub(crate) fn settle_bonds(env: &Env, engagement: &Engagement) {
        Self::settle_recruiter_bond(env, engagement);
        Self::settle_co_recruiter_bond(env, engagement);
        Self::settle_candidate_bonus(env, engagement);
    }

    /// Pay out the bond when the engagement reaches a terminal state
    /// (`Completed`, `Cancelled` or `Expired`). If any rejected milestone was
    /// never subsequently confirmed/resolved, the configured forfeit fraction
    /// goes to the company and the remainder to the recruiter; otherwise the
    /// full bond is returned to the recruiter. Settles at most once; no-op
    /// without a bond.
    pub(crate) fn settle_recruiter_bond(env: &Env, engagement: &Engagement) {
        let key = DataKey2::RecruiterBond(engagement.id.clone());
        let mut bond = match env.storage().persistent().get::<DataKey2, RecruiterBond>(&key) {
            Some(b) if !b.settled => b,
            _ => return,
        };

        let forfeit = if bond.rejected_milestones.is_empty() {
            0
        } else {
            let bps = Self::get_bond_forfeit_bps(env.clone()) as i128;
            (bond.amount * bps) / (FULL_SPLIT_BPS as i128)
        };
        let refund = bond.amount - forfeit;

        let token_client = token::Client::new(env, &engagement.token);
        if forfeit > 0 {
            token_client.transfer(&env.current_contract_address(), &engagement.company, &forfeit);
        }
        if refund > 0 {
            // Issue #547: credited rather than pushed on pull-payout engagements.
            Self::pay_or_credit_recruiter(env, engagement, &token_client, &engagement.recruiter, refund);
        }

        bond.forfeited = forfeit > 0;
        bond.settled = true;
        env.storage().persistent().set(&key, &bond);
        Self::add_token_aggregate(env, DataKey3::TokenBonded(engagement.token.clone()), -bond.amount);

        env.events().publish(
            (Symbol::new(env, "recruiter_bond_settled"), engagement.id.clone()),
            (forfeit, refund),
        );
    }

    /// Admin sets the fraction of remaining escrow, in basis points, that a
    /// recruiter bond must keep covering (issue #763). Must be ≤ 10 000;
    /// default 10 000 (100 %), which never releases bond below remaining escrow.
    pub fn set_bond_ratio_bps(env: Env, admin: Address, bps: u32) {
        Self::assert_admin(&env, &admin);
        if bps > FULL_SPLIT_BPS {
            panic!("InvalidBondRatioBps");
        }
        env.storage()
            .instance()
            .set(&DataKey::Config(ConfigKey::BondRatioBps), &bps);
        env.events()
            .publish((Symbol::new(&env, "bond_ratio_bps_set"),), bps);
    }

    /// Return the configured bond ratio in basis points (issue #763).
    pub fn get_bond_ratio_bps(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::Config(ConfigKey::BondRatioBps))
            .unwrap_or(FULL_SPLIT_BPS)
    }

    /// Recruiter adds collateral to their engagement's unsettled recruiter
    /// bond (issue #763). Panics with `"NoOpenRecruiterBond"` when there is no
    /// unsettled bond to top up.
    pub fn top_up_recruiter_bond(env: Env, recruiter: Address, engagement_id: String, amount: i128) {
        Self::assert_not_paused(&env);
        recruiter.require_auth();

        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        if engagement.recruiter != recruiter {
            panic!("{}", ERR_UNAUTHORIZED);
        }
        let key = DataKey2::RecruiterBond(engagement_id.clone());
        let mut bond = match env.storage().persistent().get::<DataKey2, RecruiterBond>(&key) {
            Some(b) if !b.settled => b,
            _ => panic!("NoOpenRecruiterBond"),
        };
        if amount <= 0 {
            panic!("InvalidBondAmount");
        }

        token::Client::new(&env, &engagement.token).transfer(
            &recruiter,
            &env.current_contract_address(),
            &amount,
        );
        bond.amount += amount;
        env.storage().persistent().set(&key, &bond);
        env.storage().persistent().extend_ttl(&key, 100_000, 6_300_000);
        Self::add_token_aggregate(&env, DataKey3::TokenBonded(engagement.token.clone()), amount);

        env.events().publish(
            (Symbol::new(&env, "recruiter_bond_topped_up"), engagement_id),
            (amount, bond.amount),
        );
    }

    /// Release the part of the recruiter bond above
    /// `remaining_escrow * bond_ratio` back to the recruiter (issue #763).
    /// Returns the amount released, which is `0` when nothing is excess.
    ///
    /// The bond is only reduced here, so a later forfeit is computed on the
    /// current bond amount.
    ///
    /// # Panics
    /// - `"unauthorized"` — `recruiter` is not the engagement's recruiter.
    /// - `"NoOpenRecruiterBond"` — no unsettled recruiter bond exists.
    /// - `"MilestoneDisputed"` — a milestone is `Disputed`; no release while a
    ///   dispute is open.
    /// - `"BondRejectionPending"` — a rejected milestone was never
    ///   re-confirmed or resolved, so the bond is still at forfeit risk.
    pub fn release_excess_bond(env: Env, recruiter: Address, engagement_id: String) -> i128 {
        Self::assert_not_paused(&env);
        recruiter.require_auth();

        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        if engagement.recruiter != recruiter {
            panic!("{}", ERR_UNAUTHORIZED);
        }
        for i in 0..engagement.milestones.len() {
            if engagement.milestones.get(i).unwrap().status == MilestoneStatus::Disputed {
                panic!("MilestoneDisputed");
            }
        }

        let key = DataKey2::RecruiterBond(engagement_id.clone());
        let mut bond = match env.storage().persistent().get::<DataKey2, RecruiterBond>(&key) {
            Some(b) if !b.settled => b,
            _ => panic!("NoOpenRecruiterBond"),
        };
        if !bond.rejected_milestones.is_empty() {
            panic!("BondRejectionPending");
        }

        let remaining = Self::get_escrow_balance(env.clone(), engagement_id.clone());
        let ratio = Self::get_bond_ratio_bps(env.clone()) as i128;
        let required = (remaining * ratio) / (FULL_SPLIT_BPS as i128);
        let excess = bond.amount - required;
        if excess <= 0 {
            return 0;
        }

        bond.amount -= excess;
        env.storage().persistent().set(&key, &bond);
        env.storage().persistent().extend_ttl(&key, 100_000, 6_300_000);
        Self::add_token_aggregate(&env, DataKey3::TokenBonded(engagement.token.clone()), -excess);

        let token_client = token::Client::new(&env, &engagement.token);
        Self::pay_or_credit_recruiter(&env, &engagement, &token_client, &recruiter, excess);

        env.events().publish(
            (Symbol::new(&env, "recruiter_bond_excess_released"), engagement_id),
            (excess, bond.amount),
        );
        excess
    }

    // ----------------------------------------------------------
    // ISSUE #753 — CANDIDATE SIGN-ON BONUS
    // ----------------------------------------------------------

    /// Return `(amount, settled)` for the engagement's candidate sign-on
    /// bonus, or `None` if the engagement was created without one. `settled`
    /// is `true` once the bonus was paid to the candidate or refunded to the
    /// company.
    pub fn get_candidate_bonus(env: Env, engagement_id: String) -> Option<(i128, bool)> {
        env.storage()
            .persistent()
            .get::<DataKey2, CandidateBonus>(&DataKey2::CandidateBonus(engagement_id))
            .map(|b| (b.amount, b.settled))
    }

    /// Escrow the company's candidate sign-on bonus at engagement creation.
    /// The amount was validated by `create_engagement_impl`.
    pub(crate) fn escrow_candidate_bonus(
        env: &Env,
        engagement_id: &String,
        company: &Address,
        token: &Address,
        amount: i128,
    ) {
        company.require_auth();
        token::Client::new(env, token).transfer(company, &env.current_contract_address(), &amount);
        Self::add_token_aggregate(env, DataKey3::TokenBonded(token.clone()), amount);
        let key = DataKey2::CandidateBonus(engagement_id.clone());
        env.storage().persistent().set(
            &key,
            &CandidateBonus {
                amount,
                settled: false,
            },
        );
        env.storage().persistent().extend_ttl(&key, 100_000, 6_300_000);
        env.events().publish(
            (Symbol::new(env, "candidate_bonus_posted"), engagement_id.clone()),
            amount,
        );
    }

    /// Pay the candidate sign-on bonus when milestone `milestone_index` is
    /// confirmed, provided it is a Placement the configured candidate has
    /// attested. Every path that sets a milestone to `Confirmed` calls this.
    /// Settles at most once; no-op otherwise, leaving the bonus for
    /// `settle_candidate_bonus` to refund at a terminal state.
    pub(crate) fn pay_candidate_bonus(env: &Env, engagement: &Engagement, milestone_index: u32) {
        let key = DataKey2::CandidateBonus(engagement.id.clone());
        let mut bonus = match env.storage().persistent().get::<DataKey2, CandidateBonus>(&key) {
            Some(b) if !b.settled => b,
            _ => return,
        };
        let candidate = match &engagement.candidate {
            Some(candidate) => candidate,
            None => return,
        };
        let is_placement = engagement
            .milestones
            .get(milestone_index)
            .is_some_and(|m| m.kind == MilestoneKind::Placement);
        let attested: Option<Address> = env
            .storage()
            .persistent()
            .get(&DataKey3::PlacementAttestation(engagement.id.clone(), milestone_index));
        if !is_placement || attested.as_ref() != Some(candidate) {
            return;
        }

        // Issue #547: credited rather than pushed on pull-payout engagements,
        // so a candidate that cannot receive tokens never blocks a confirmation.
        if Self::is_pull_payouts_internal(env, &engagement.id) {
            Self::credit_claimable_payout(
                env,
                &engagement.id,
                candidate,
                &engagement.token,
                bonus.amount,
            );
        } else {
            token::Client::new(env, &engagement.token).transfer(
                &env.current_contract_address(),
                candidate,
                &bonus.amount,
            );
        }

        bonus.settled = true;
        env.storage().persistent().set(&key, &bonus);
        Self::add_token_aggregate(
            env,
            DataKey3::TokenBonded(engagement.token.clone()),
            -bonus.amount,
        );
        env.events().publish(
            (Symbol::new(env, "candidate_bonus_paid"), engagement.id.clone()),
            (candidate.clone(), bonus.amount),
        );
    }

    /// Refund an unpaid candidate sign-on bonus to the company when the
    /// engagement reaches a terminal state (`Completed`, `Cancelled` or
    /// `Expired`). A bonus that was paid is already settled. No-op otherwise.
    pub(crate) fn settle_candidate_bonus(env: &Env, engagement: &Engagement) {
        let key = DataKey2::CandidateBonus(engagement.id.clone());
        let mut bonus = match env.storage().persistent().get::<DataKey2, CandidateBonus>(&key) {
            Some(b) if !b.settled => b,
            _ => return,
        };

        token::Client::new(env, &engagement.token).transfer(
            &env.current_contract_address(),
            &engagement.company,
            &bonus.amount,
        );

        bonus.settled = true;
        env.storage().persistent().set(&key, &bonus);
        Self::add_token_aggregate(
            env,
            DataKey3::TokenBonded(engagement.token.clone()),
            -bonus.amount,
        );
        env.events().publish(
            (Symbol::new(env, "candidate_bonus_refunded"), engagement.id.clone()),
            bonus.amount,
        );
    }

    // ----------------------------------------------------------
    // ISSUE #506 — CO-RECRUITER COLLATERAL BOND
    // ----------------------------------------------------------

    /// Return `(amount, forfeited)` for the engagement's co-recruiter bond, or
    /// `None` if the engagement was created without one. Mirrors
    /// `get_recruiter_bond`.
    ///
    /// # Forfeiture rule
    /// The co-recruiter bond is escrowed from `co_recruiter` at creation when
    /// both `co_recruiter` and `co_recruiter_bond_amount` are set, and settled
    /// once, independently of the recruiter bond, when the engagement reaches
    /// `Completed`, `Cancelled` or `Expired`:
    ///
    /// - **Trigger** — the same one as the recruiter bond, tracked on the
    ///   co-recruiter bond's own record: some milestone had a dispute resolve
    ///   against its submitted proof and was never confirmed or resolved
    ///   afterwards.
    /// - **Amount** — the co-recruiter shares in payouts, so it shares that
    ///   liability pro rata to its payout share. It forfeits
    ///   `amount * bond_forfeit_bps * (10_000 - recruiter_split_bps) / 10_000²`
    ///   to the company, using `recruiter_split_bps` as it stands at
    ///   settlement. The rest returns to the co-recruiter.
    ///
    /// Without the trigger, the full bond returns to the co-recruiter. The
    /// recruiter bond's forfeiture is unaffected by this bond.
    pub fn get_co_recruiter_bond(env: Env, engagement_id: String) -> Option<(i128, bool)> {
        env.storage()
            .persistent()
            .get::<DataKey2, RecruiterBond>(&DataKey2::CoRecruiterBond(engagement_id))
            .map(|b| (b.amount, b.forfeited))
    }

    /// Escrow the co-recruiter's bond at engagement creation (issue #506).
    pub(crate) fn escrow_co_recruiter_bond(
        env: &Env,
        engagement_id: &String,
        co_recruiter: &Address,
        token: &Address,
        amount: i128,
    ) {
        Self::escrow_bond(
            env,
            DataKey2::CoRecruiterBond(engagement_id.clone()),
            co_recruiter,
            token,
            amount,
        );
        env.events().publish(
            (
                Symbol::new(env, "co_recruiter_bond_posted"),
                engagement_id.clone(),
            ),
            amount,
        );
    }

    /// Pay out the co-recruiter bond per the rule on `get_co_recruiter_bond`.
    /// Settles at most once; no-op without a bond.
    pub(crate) fn settle_co_recruiter_bond(env: &Env, engagement: &Engagement) {
        let key = DataKey2::CoRecruiterBond(engagement.id.clone());
        let mut bond = match env.storage().persistent().get::<DataKey2, RecruiterBond>(&key) {
            Some(b) if !b.settled => b,
            _ => return,
        };
        let co_recruiter = match &engagement.co_recruiter {
            Some(c) => c.clone(),
            None => return,
        };

        let forfeit = if bond.rejected_milestones.is_empty() {
            0
        } else {
            let bps = Self::get_bond_forfeit_bps(env.clone()) as i128;
            let co_share_bps = (FULL_SPLIT_BPS - engagement.recruiter_split_bps) as i128;
            let full = FULL_SPLIT_BPS as i128;
            (bond.amount * bps * co_share_bps) / (full * full)
        };
        let refund = bond.amount - forfeit;

        let token_client = token::Client::new(env, &engagement.token);
        if forfeit > 0 {
            token_client.transfer(&env.current_contract_address(), &engagement.company, &forfeit);
        }
        if refund > 0 {
            Self::pay_or_credit_recruiter(env, engagement, &token_client, &co_recruiter, refund);
        }

        bond.forfeited = forfeit > 0;
        bond.settled = true;
        env.storage().persistent().set(&key, &bond);
        Self::add_token_aggregate(env, DataKey3::TokenBonded(engagement.token.clone()), -bond.amount);

        env.events().publish(
            (
                Symbol::new(env, "co_recruiter_bond_settled"),
                engagement.id.clone(),
            ),
            (forfeit, refund),
        );
    }

    // ----------------------------------------------------------
    // ISSUE #464 — ENGAGEMENT BUNDLES
    // ----------------------------------------------------------

    /// Company registers a shared arbiter panel under `bundle_id`. Engagements
    /// created with `EngagementConfig::bundle_id` set to this ID take their
    /// arbiters/quorum from the bundle. Disputes still resolve independently
    /// per engagement and milestone — only the panel configuration is shared.
    ///
    /// # Panics
    /// - `"InvalidBundleId"` — `bundle_id` is empty or longer than 64 chars.
    /// - `"BundleAlreadyExists"` — `bundle_id` is already registered.
    /// - `"at least one arbiter required"` / `"invalid quorum"` — bad panel.
    /// - `"DuplicateArbiter"` — an arbiter address appears more than once.
    /// - `"CompanyArbiterCollision"` — `company` is in the arbiter set.
    pub fn create_engagement_bundle(
        env: Env,
        company: Address,
        bundle_id: String,
        arbiters: Vec<Address>,
        quorum: u32,
    ) {
        Self::assert_not_paused(&env);
        company.require_auth();

        if bundle_id.is_empty() || bundle_id.len() > MAX_ENGAGEMENT_ID_LENGTH {
            panic!("InvalidBundleId");
        }
        let key = DataKey2::Bundle(bundle_id.clone());
        if env.storage().persistent().has(&key) {
            panic!("BundleAlreadyExists");
        }
        if arbiters.is_empty() {
            panic!("at least one arbiter required");
        }
        if quorum == 0 || quorum > arbiters.len() {
            panic!("invalid quorum");
        }
        for i in 0..arbiters.len() {
            let a = arbiters.get(i).unwrap();
            if a == company {
                panic!("CompanyArbiterCollision");
            }
            for j in (i + 1)..arbiters.len() {
                if arbiters.get(j).unwrap() == a {
                    panic!("DuplicateArbiter");
                }
            }
        }

        env.storage().persistent().set(
            &key,
            &EngagementBundle {
                company: company.clone(),
                arbiters,
                quorum,
            },
        );
        env.storage().persistent().extend_ttl(&key, 100_000, 6_300_000);

        env.events().publish(
            (Symbol::new(&env, "bundle_created"), bundle_id),
            (company, quorum),
        );
    }

    /// Return the bundle's shared panel configuration, or `None` if unregistered.
    pub fn get_bundle(env: Env, bundle_id: String) -> Option<EngagementBundle> {
        env.storage().persistent().get(&DataKey2::Bundle(bundle_id))
    }

    /// Return a page of engagement IDs created under `bundle_id`, in creation
    /// order. `page` is 0-indexed; a `page_size` of 0, a page past the end, or
    /// an unknown bundle returns an empty vec.
    pub fn get_bundle_engagements(
        env: Env,
        bundle_id: String,
        page: u32,
        page_size: u32,
    ) -> Vec<String> {
        let ids: Vec<String> = env
            .storage()
            .persistent()
            .get(&DataKey2::BundleEngagements(bundle_id))
            .unwrap_or_else(|| Vec::new(&env));

        let total = ids.len();
        let start = page.saturating_mul(page_size);
        if page_size == 0 || start >= total {
            return Vec::new(&env);
        }
        let end = start.saturating_add(page_size).min(total);
        let mut result = Vec::new(&env);
        for i in start..end {
            result.push_back(ids.get(i).unwrap());
        }
        result
    }

    /// Resolve the bundle an engagement is joining, checking it exists and
    /// belongs to `company`.
    #[allow(dead_code)]
    pub(crate) fn load_bundle_for(env: &Env, bundle_id: &String, company: &Address) -> EngagementBundle {
        let bundle: EngagementBundle = env
            .storage()
            .persistent()
            .get(&DataKey2::Bundle(bundle_id.clone()))
            .unwrap_or_else(|| panic!("BundleNotFound"));
        if bundle.company != *company {
            panic!("BundleCompanyMismatch");
        }
        bundle
    }

    /// Append a newly created engagement to its bundle's member index.
    pub(crate) fn add_bundle_member(env: &Env, bundle_id: &String, engagement_id: &String) {
        let key = DataKey2::BundleEngagements(bundle_id.clone());
        let mut ids: Vec<String> = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| Vec::new(env));
        ids.push_back(engagement_id.clone());
        env.storage().persistent().set(&key, &ids);
        env.storage().persistent().extend_ttl(&key, 100_000, 6_300_000);
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use soroban_sdk::{
        testutils::{Address as _, Ledger},
        token, vec, Address, Env, String, Vec,
    };

    fn setup() -> (Env, Address, Address, Address, Address, Address) {
        let env = Env::default();
        env.mock_all_auths();

        env.ledger().set(soroban_sdk::testutils::LedgerInfo {
            timestamp: 0,
            protocol_version: 22,
            sequence_number: 100,
            network_id: Default::default(),
            base_reserve: 5_000_000,
            min_temp_entry_ttl: 16,
            min_persistent_entry_ttl: 6_300_000,
            max_entry_ttl: 6_300_000,
        });

        let contract_id = env.register(HireSettleContract, ());
        let token_admin = Address::generate(&env);
        let token_id = env
            .register_stellar_asset_contract_v2(token_admin.clone())
            .address();
        let token_client = token::StellarAssetClient::new(&env, &token_id);
        let company = Address::generate(&env);
        let recruiter = Address::generate(&env);
        let arbiter = Address::generate(&env);

        token_client.mint(&company, &500_000_000_000);
        token_client.mint(&recruiter, &100_000_000);

        let client = HireSettleContractClient::new(&env, &contract_id);
        client.init(&company);

        (env, contract_id, token_id, company, recruiter, arbiter)
    }

    fn build_milestones(env: &Env) -> Vec<Milestone> {
        vec![
            env,
            Milestone {
                name: String::from_str(env, "Placement"),
                payment_percent: 50,
                kind: MilestoneKind::Placement,
                valid_after_ledger: 0,
                proof_hash: String::from_str(env, ""),
                status: MilestoneStatus::Pending,
                proof_submitted_at: 0,
                replacement_paid_out: 0,
                prerequisites: Vec::new(env),
            },
            Milestone {
                name: String::from_str(env, "Retention"),
                payment_percent: 50,
                kind: MilestoneKind::Retention,
                valid_after_ledger: 0,
                proof_hash: String::from_str(env, ""),
                status: MilestoneStatus::Locked,
                proof_submitted_at: 0,
                replacement_paid_out: 0,
                prerequisites: vec![env, 0u32],
            },
        ]
    }

    fn default_config(env: &Env) -> EngagementConfig {
        EngagementConfig {
            metadata_hash: None,
            co_recruiter: None,
            recruiter_split_bps: 10_000,
            contract_pdf_hash: None,
            referrer: None,
            tags: None,
            is_public: false,
            stream_duration_ledgers: None,
            recruiter_bond_amount: None,
            bundle_id: None,
            insured: false,
            fund_from_pool: false,
            fund_on_accept: false,
            snapshot_fee_tier: false,
            promo_code: None,
            co_recruiter_bond_amount: None,
            pull_payouts: false,
            require_recruiter_acceptance: false,
            end_ledger: None,
            placement_oracles: vec![&env], oracle_quorum: 0,
            external_ref: None,
            candidate: None,
            recruiter_splits: None,
            withholding_address: None,
            withholding_bps: 0,
            candidate_referrer: None,
            candidate_referrer_bps: 0,
            candidate_bonus: None,
            department: None,
            exclusive_until_ledger: None,
            mediator: None,
            mediation_ledgers: 0,
            retainer_auto_fund: false,
        }
}

    // ============================================================
    // TEST 3: Co-recruiter bond with pro-rata forfeit calculation
    // ============================================================
    #[test]
    fn test_co_recruiter_bond_pro_rata_forfeit() {
        let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
        let client = HireSettleContractClient::new(&env, &contract_id);
        let co_recruiter = Address::generate(&env);
        let token_client = token::Client::new(&env, &token_id);

        token::StellarAssetClient::new(&env, &token_id).mint(&co_recruiter, &100_000_000);

        let recruiter_bond = 10_000_000i128;
        let co_recruiter_bond = 5_000_000i128;
        let recruiter_split_bps = 7000u32; // Recruiter gets 70%, co-recruiter gets 30%

        let mut config = default_config(&env);
        config.recruiter_bond_amount = Some(recruiter_bond);
        config.co_recruiter = Some(co_recruiter.clone());
        config.co_recruiter_bond_amount = Some(co_recruiter_bond);
        config.recruiter_split_bps = recruiter_split_bps;

        client.create_engagement(
            &String::from_str(&env, "eng-003"),
            &company,
            &recruiter,
            &ArbiterSetup {
                arbiters: vec![&env, arbiter.clone()],
                quorum: 1,
                weights: None,
            },
            &token_id,
            &100_000_000,
            &String::from_str(&env, "Engineer"),
            &build_milestones(&env),
            &vec![&env, 30u32],
            &config,
        );

        // Verify both bonds escrowed
        assert_eq!(
            client.get_recruiter_bond(&String::from_str(&env, "eng-003")),
            Some((recruiter_bond, false))
        );
        assert_eq!(
            client.get_co_recruiter_bond(&String::from_str(&env, "eng-003")),
            Some((co_recruiter_bond, false))
        );

        let company_balance_before = token_client.balance(&company);
        let co_recruiter_balance_before = token_client.balance(&co_recruiter);

        // Trigger forfeit condition
        client.submit_proof(&recruiter, &String::from_str(&env, "eng-003"), &0u32, &String::from_str(&env, "bad-proof"));
        client.raise_dispute(&company, &String::from_str(&env, "eng-003"), &0u32, &String::from_str(&env, "Invalid"), &DisputeCategory::ProofInvalid);
        client.cast_arbiter_vote(&arbiter, &String::from_str(&env, "eng-003"), &0u32, &false, &None);
        client.cancel_engagement(&company, &recruiter, &String::from_str(&env, "eng-003"));

        // Co-recruiter forfeit = bond * forfeit_bps * co_share_bps / (10_000^2)
        // co_share_bps = 10_000 - 7_000 = 3_000
        // forfeit = 5_000_000 * 10_000 * 3_000 / 100_000_000 = 1_500_000
        let co_forfeit = (co_recruiter_bond * 10_000 * 3_000) / 100_000_000;
        let co_refund = co_recruiter_bond - co_forfeit;

        let company_balance_after = token_client.balance(&company);
        let co_recruiter_balance_after = token_client.balance(&co_recruiter);

        // Company receives recruiter forfeit + co-recruiter forfeit
        let total_company_gain = company_balance_after - company_balance_before;
        assert!(total_company_gain >= co_forfeit);

        assert_eq!(
            co_recruiter_balance_after - co_recruiter_balance_before,
            co_refund
        );

        assert_eq!(
            client.get_co_recruiter_bond(&String::from_str(&env, "eng-003")),
            Some((co_recruiter_bond, true))
        );
    }

    // ============================================================
    // TEST 4: Bundle creation and engagement association
    // ============================================================
    #[test]
    fn test_bundle_creation_and_engagement_tracking() {
        let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
        let client = HireSettleContractClient::new(&env, &contract_id);

        let arbiter2 = Address::generate(&env);
        let arbiters = vec![&env, arbiter.clone(), arbiter2.clone()];

        // Create a bundle
        client.create_engagement_bundle(
            &company,
            &String::from_str(&env, "bundle-alpha"),
            &arbiters,
            &2u32,
        );

        // Verify bundle exists
        let bundle = client.get_bundle(&String::from_str(&env, "bundle-alpha"));
        assert!(bundle.is_some());
        let bundle_data = bundle.unwrap();
        assert_eq!(bundle_data.company, company);
        assert_eq!(bundle_data.quorum, 2);
        assert_eq!(bundle_data.arbiters.len(), 2);

        // Create engagements under the bundle
        let mut config = default_config(&env);
        config.bundle_id = Some(String::from_str(&env, "bundle-alpha"));

        for i in 0..3 {
            let eng_id = std::format!("eng-bundle-{}", i);
            client.create_engagement(
                &String::from_str(&env, &eng_id),
                &company,
                &recruiter,
                &ArbiterSetup {
                    arbiters: arbiters.clone(),
                    quorum: 2,
                    weights: None,
                },
                &token_id,
                &100_000_000,
                &String::from_str(&env, "Engineer"),
                &build_milestones(&env),
                &vec![&env, 30u32],
                &config,
            );
        }

        // Verify bundle tracks all engagements
        let bundle_engagements =
            client.get_bundle_engagements(&String::from_str(&env, "bundle-alpha"), &0u32, &10u32);
        assert_eq!(bundle_engagements.len(), 3);

        // Test pagination
        let page_0 = client.get_bundle_engagements(
            &String::from_str(&env, "bundle-alpha"),
            &0u32,
            &2u32,
        );
        assert_eq!(page_0.len(), 2);

        let page_1 = client.get_bundle_engagements(
            &String::from_str(&env, "bundle-alpha"),
            &1u32,
            &2u32,
        );
        assert_eq!(page_1.len(), 1);
    }

    /// Create a 100 000 000-stroop engagement with a 10 000 000 recruiter bond.
    fn create_recruiter_bonded_engagement(
        env: &Env,
        client: &HireSettleContractClient,
        token_id: &Address,
        company: &Address,
        recruiter: &Address,
        arbiter: &Address,
        engagement_id: &str,
    ) -> String {
        let id = String::from_str(env, engagement_id);
        let mut config = default_config(&env);
        config.recruiter_bond_amount = Some(10_000_000);
        client.create_engagement(
            &id,
            company,
            recruiter,
            &ArbiterSetup {
                arbiters: vec![env, arbiter.clone()],
                quorum: 1,
                weights: None,
            },
            token_id,
            &100_000_000,
            &String::from_str(env, "Engineer"),
            &build_milestones(env),
            &vec![env, 30u32],
            &config,
        );
        id
    }

    // ============================================================
    // ISSUE #763: top up the recruiter bond, then release the excess
    // ============================================================
    #[test]
    fn test_recruiter_bond_top_up_and_release_excess() {
        let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
        let client = HireSettleContractClient::new(&env, &contract_id);
        let token_client = token::Client::new(&env, &token_id);
        let id = create_recruiter_bonded_engagement(
            &env, &client, &token_id, &company, &recruiter, &arbiter, "eng-763a",
        );
        let tracked_bonded = || {
            env.as_contract(&contract_id, || {
                env.storage()
                    .persistent()
                    .get::<DataKey3, i128>(&DataKey3::TokenBonded(token_id.clone()))
                    .unwrap_or(0)
            })
        };

        // Ratio 10 %: required bond = 10 % of 100 000 000 remaining = 10 000 000.
        client.set_bond_ratio_bps(&company, &1_000u32);
        assert_eq!(client.release_excess_bond(&recruiter, &id), 0);

        client.top_up_recruiter_bond(&recruiter, &id, &5_000_000);
        assert_eq!(client.get_recruiter_bond(&id), Some((15_000_000, false)));
        assert_eq!(tracked_bonded(), 15_000_000);

        let recruiter_before = token_client.balance(&recruiter);
        assert_eq!(client.release_excess_bond(&recruiter, &id), 5_000_000);
        assert_eq!(client.get_recruiter_bond(&id), Some((10_000_000, false)));
        assert_eq!(tracked_bonded(), 10_000_000);
        assert_eq!(token_client.balance(&recruiter) - recruiter_before, 5_000_000);
    }

    // ============================================================
    // ISSUE #763: no excess release while a dispute is open
    // ============================================================
    #[test]
    #[should_panic(expected = "MilestoneDisputed")]
    fn test_recruiter_bond_excess_blocked_during_dispute() {
        let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
        let client = HireSettleContractClient::new(&env, &contract_id);
        let id = create_recruiter_bonded_engagement(
            &env, &client, &token_id, &company, &recruiter, &arbiter, "eng-763b",
        );

        client.set_bond_ratio_bps(&company, &1_000u32);
        client.top_up_recruiter_bond(&recruiter, &id, &5_000_000);
        client.submit_proof(&recruiter, &id, &0u32, &String::from_str(&env, "proof"));
        client.raise_dispute(
            &company,
            &id,
            &0u32,
            &String::from_str(&env, "Invalid"),
            &DisputeCategory::ProofInvalid,
        );

        client.release_excess_bond(&recruiter, &id);
    }
}
