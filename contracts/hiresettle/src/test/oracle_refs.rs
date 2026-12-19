//! Tests for issues #788 (oracle stake and slashing), #790 (invoice reference
//! uniqueness), #791 (external reference change) and #793 (engagements by
//! oracle). Reuses the fixtures of the parent `test` module.

use super::*;

/// Create a standard engagement with an optional placement oracle and
/// external reference.
fn create_with(
    env: &Env,
    client: &HireSettleContractClient,
    token_id: &Address,
    company: &Address,
    recruiter: &Address,
    arbiter: &Address,
    id: &str,
    oracle: Option<Address>,
    external_ref: Option<&str>,
) -> String {
    let mut config = default_config();
    config.placement_oracle = oracle;
    config.external_ref = external_ref.map(|r| String::from_str(env, r));
    let engagement_id = String::from_str(env, id);
    client.create_engagement(
        &engagement_id,
        company,
        recruiter,
        &ArbiterSetup {
            arbiters: vec![env, arbiter.clone()],
            quorum: 1,
            weights: None,
        },
        token_id,
        &1_000_000_000,
        &String::from_str(env, "Senior Engineer"),
        &build_milestones(env),
        &vec![env, 30u32, 90u32],
        &config,
    );
    engagement_id
}

fn s(env: &Env, v: &str) -> String {
    String::from_str(env, v)
}

/// A second company funded with the test token.
fn funded_company(env: &Env, token_id: &Address) -> Address {
    let other = Address::generate(env);
    token::StellarAssetClient::new(env, token_id).mint(&other, &100_000_000_000);
    other
}

// ============================================================
// ISSUE #790 — INVOICE REFERENCE UNIQUENESS PER COMPANY
// ============================================================

#[test]
fn test_invoice_ref_indexed_and_queryable() {
    let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let id = create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "INV-1", None, None);

    client.set_milestone_invoice_ref(&recruiter, &id, &1, &s(&env, "INV-0001"));

    assert_eq!(
        client.get_milestone_by_invoice_ref(&company, &s(&env, "INV-0001")),
        Some((id.clone(), 1))
    );
    assert_eq!(client.get_milestone_by_invoice_ref(&company, &s(&env, "INV-9999")), None);
    // Setting the same reference again on the same milestone is a no-op.
    client.set_milestone_invoice_ref(&recruiter, &id, &1, &s(&env, "INV-0001"));
    assert_eq!(
        client.get_milestone_by_invoice_ref(&company, &s(&env, "INV-0001")),
        Some((id, 1))
    );
}

#[test]
#[should_panic(expected = "DuplicateInvoiceRef")]
fn test_invoice_ref_duplicate_across_engagements_rejected() {
    let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let a = create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "INV-A", None, None);
    let b = create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "INV-B", None, None);

    client.set_milestone_invoice_ref(&recruiter, &a, &0, &s(&env, "INV-1"));
    client.set_milestone_invoice_ref(&recruiter, &b, &0, &s(&env, "INV-1"));
}

#[test]
#[should_panic(expected = "DuplicateInvoiceRef")]
fn test_invoice_ref_duplicate_within_engagement_rejected() {
    let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let a = create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "INV-A", None, None);

    client.set_milestone_invoice_ref(&recruiter, &a, &0, &s(&env, "INV-1"));
    client.set_milestone_invoice_ref(&recruiter, &a, &1, &s(&env, "INV-1"));
}

#[test]
fn test_invoice_ref_same_value_allowed_for_different_companies() {
    let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let other = funded_company(&env, &token_id);
    let a = create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "INV-A", None, None);
    let b = create_with(&env, &client, &token_id, &other, &recruiter, &arbiter, "INV-B", None, None);

    client.set_milestone_invoice_ref(&recruiter, &a, &0, &s(&env, "INV-1"));
    client.set_milestone_invoice_ref(&recruiter, &b, &0, &s(&env, "INV-1"));

    assert_eq!(client.get_milestone_by_invoice_ref(&company, &s(&env, "INV-1")), Some((a, 0)));
    assert_eq!(client.get_milestone_by_invoice_ref(&other, &s(&env, "INV-1")), Some((b, 0)));
}

#[test]
fn test_invoice_ref_change_before_confirmation_frees_old() {
    let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let a = create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "INV-A", None, None);
    let b = create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "INV-B", None, None);

    client.set_milestone_invoice_ref(&recruiter, &a, &0, &s(&env, "OLD"));
    client.set_milestone_invoice_ref(&recruiter, &a, &0, &s(&env, "NEW"));

    assert_eq!(client.get_milestone_by_invoice_ref(&company, &s(&env, "OLD")), None);
    assert_eq!(
        client.get_milestone_by_invoice_ref(&company, &s(&env, "NEW")),
        Some((a.clone(), 0))
    );
    // The freed reference can now be used by another milestone.
    client.set_milestone_invoice_ref(&recruiter, &b, &0, &s(&env, "OLD"));
    assert_eq!(client.get_milestone_by_invoice_ref(&company, &s(&env, "OLD")), Some((b, 0)));
}

#[test]
fn test_invoice_ref_stays_reserved_after_confirmation() {
    let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let a = create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "INV-A", None, None);

    client.set_milestone_invoice_ref(&recruiter, &a, &0, &s(&env, "INV-1"));
    client.submit_proof(&recruiter, &a, &0, &s(&env, "ipfs://proof"));
    client.confirm_milestone(&company, &a, &0);

    assert_eq!(client.get_milestone_by_invoice_ref(&company, &s(&env, "INV-1")), Some((a, 0)));
}

#[test]
fn test_invoice_ref_index_survives_transfer_company() {
    let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let new_company = Address::generate(&env);
    let a = create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "INV-A", None, None);

    client.set_milestone_invoice_ref(&recruiter, &a, &0, &s(&env, "INV-1"));
    client.set_milestone_invoice_ref(&recruiter, &a, &2, &s(&env, "INV-3"));
    client.transfer_company(&company, &a, &new_company);

    assert_eq!(client.get_milestone_by_invoice_ref(&company, &s(&env, "INV-1")), None);
    assert_eq!(
        client.get_milestone_by_invoice_ref(&new_company, &s(&env, "INV-1")),
        Some((a.clone(), 0))
    );
    assert_eq!(
        client.get_milestone_by_invoice_ref(&new_company, &s(&env, "INV-3")),
        Some((a.clone(), 2))
    );
    // Changing a reference after the transfer frees it under the new company.
    client.set_milestone_invoice_ref(&recruiter, &a, &0, &s(&env, "INV-1B"));
    assert_eq!(client.get_milestone_by_invoice_ref(&new_company, &s(&env, "INV-1")), None);
}

#[test]
#[should_panic(expected = "DuplicateInvoiceRef")]
fn test_transfer_company_invoice_ref_clash_rejected() {
    let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let other = funded_company(&env, &token_id);
    let a = create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "INV-A", None, None);
    let b = create_with(&env, &client, &token_id, &other, &recruiter, &arbiter, "INV-B", None, None);

    client.set_milestone_invoice_ref(&recruiter, &a, &0, &s(&env, "INV-1"));
    client.set_milestone_invoice_ref(&recruiter, &b, &0, &s(&env, "INV-1"));
    client.transfer_company(&company, &a, &other);
}

// ============================================================
// ISSUE #791 — EXTERNAL REFERENCE CHANGE BY MUTUAL CONSENT
// ============================================================

#[test]
fn test_external_ref_change_company_proposes_recruiter_accepts() {
    let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let a = create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "EXT-A", None, Some("ATS-1"));

    client.propose_external_ref_change(&company, &a, &s(&env, "ATS-2"));
    let proposal = client.get_external_ref_change_proposal(&a).unwrap();
    assert!(proposal.proposed_by_company);
    assert_eq!(proposal.new_external_ref, s(&env, "ATS-2"));
    assert_eq!(
        proposal.expires_at_ledger,
        env.ledger().sequence() + client.get_amendment_ttl()
    );
    // Nothing changes until the counterparty accepts.
    assert_eq!(client.get_engagement_by_external_ref(&company, &s(&env, "ATS-1")), Some(a.clone()));

    client.accept_external_ref_change(&recruiter, &a);
    assert!(has_event(&env, "external_ref_changed"));
    assert_eq!(client.get_engagement_external_ref(&a), Some(s(&env, "ATS-2")));
    assert_eq!(client.get_engagement_by_external_ref(&company, &s(&env, "ATS-1")), None);
    assert_eq!(client.get_engagement_by_external_ref(&company, &s(&env, "ATS-2")), Some(a.clone()));
    assert_eq!(client.get_external_ref_change_proposal(&a), None);

    // The old reference is free again.
    let b = create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "EXT-B", None, Some("ATS-1"));
    assert_eq!(client.get_engagement_by_external_ref(&company, &s(&env, "ATS-1")), Some(b));
}

#[test]
fn test_external_ref_change_recruiter_proposes_company_accepts() {
    let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let a = create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "EXT-A", None, None);

    // An engagement created without a reference can gain one.
    client.propose_external_ref_change(&recruiter, &a, &s(&env, "ATS-9"));
    client.accept_external_ref_change(&company, &a);
    assert_eq!(client.get_engagement_by_external_ref(&company, &s(&env, "ATS-9")), Some(a));
}

#[test]
#[should_panic(expected = "unauthorized")]
fn test_external_ref_change_proposer_cannot_accept() {
    let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let a = create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "EXT-A", None, Some("ATS-1"));

    client.propose_external_ref_change(&company, &a, &s(&env, "ATS-2"));
    client.accept_external_ref_change(&company, &a);
}

#[test]
#[should_panic(expected = "unauthorized")]
fn test_external_ref_change_outsider_cannot_propose() {
    let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let a = create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "EXT-A", None, Some("ATS-1"));

    client.propose_external_ref_change(&Address::generate(&env), &a, &s(&env, "ATS-2"));
}

#[test]
#[should_panic(expected = "ExternalRefChangeExpired")]
fn test_external_ref_change_expires_after_amendment_ttl() {
    let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let a = create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "EXT-A", None, Some("ATS-1"));

    client.set_amendment_ttl(&company, &50);
    client.propose_external_ref_change(&company, &a, &s(&env, "ATS-2"));
    advance_ledger(&env, 51);
    client.accept_external_ref_change(&recruiter, &a);
}

#[test]
fn test_external_ref_change_accepted_at_ttl_boundary() {
    let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let a = create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "EXT-A", None, Some("ATS-1"));

    client.set_amendment_ttl(&company, &50);
    client.propose_external_ref_change(&company, &a, &s(&env, "ATS-2"));
    advance_ledger(&env, 50);
    client.accept_external_ref_change(&recruiter, &a);
    assert_eq!(client.get_engagement_external_ref(&a), Some(s(&env, "ATS-2")));
}

#[test]
#[should_panic(expected = "DuplicateExternalRef")]
fn test_external_ref_change_to_used_ref_rejected() {
    let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let a = create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "EXT-A", None, Some("ATS-1"));
    create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "EXT-B", None, Some("ATS-2"));

    client.propose_external_ref_change(&company, &a, &s(&env, "ATS-2"));
}

#[test]
#[should_panic(expected = "DuplicateExternalRef")]
fn test_external_ref_change_taken_before_accept_rejected() {
    let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let a = create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "EXT-A", None, Some("ATS-1"));

    client.propose_external_ref_change(&company, &a, &s(&env, "ATS-2"));
    create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "EXT-B", None, Some("ATS-2"));
    client.accept_external_ref_change(&recruiter, &a);
}

#[test]
#[should_panic(expected = "ExternalRefUnchanged")]
fn test_external_ref_change_to_same_ref_rejected() {
    let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let a = create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "EXT-A", None, Some("ATS-1"));

    client.propose_external_ref_change(&company, &a, &s(&env, "ATS-1"));
}

#[test]
#[should_panic(expected = "NoExternalRefChangeProposal")]
fn test_transfer_company_discards_external_ref_proposal() {
    let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let new_company = Address::generate(&env);
    let a = create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "EXT-A", None, Some("ATS-1"));

    client.propose_external_ref_change(&recruiter, &a, &s(&env, "ATS-2"));
    client.transfer_company(&company, &a, &new_company);
    client.accept_external_ref_change(&new_company, &a);
}

// ============================================================
// ISSUE #793 — ENGAGEMENTS BY ORACLE
// ============================================================

#[test]
fn test_get_engagements_by_oracle_paginates() {
    let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let oracle = Address::generate(&env);
    let other_oracle = Address::generate(&env);
    client.add_placement_oracle(&company, &oracle);
    client.add_placement_oracle(&company, &other_oracle);

    let ids = ["ORC-1", "ORC-2", "ORC-3"];
    for id in ids {
        create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, id, Some(oracle.clone()), None);
    }
    create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "ORC-X", Some(other_oracle.clone()), None);
    create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "ORC-N", None, None);

    assert_eq!(client.get_engagement_count_by_oracle(&oracle), 3);
    assert_eq!(
        client.get_engagements_by_oracle(&oracle, &0, &2),
        vec![&env, s(&env, "ORC-1"), s(&env, "ORC-2")]
    );
    assert_eq!(client.get_engagements_by_oracle(&oracle, &1, &2), vec![&env, s(&env, "ORC-3")]);
    assert_eq!(client.get_engagements_by_oracle(&oracle, &2, &2).len(), 0);
    assert_eq!(client.get_engagements_by_oracle(&oracle, &0, &0).len(), 0);
    assert_eq!(client.get_engagements_by_oracle(&oracle, &u32::MAX, &u32::MAX).len(), 0);
    assert_eq!(client.get_engagements_by_oracle(&other_oracle, &0, &10), vec![&env, s(&env, "ORC-X")]);
    assert_eq!(client.get_engagement_count_by_oracle(&Address::generate(&env)), 0);
}

#[test]
fn test_get_engagements_by_oracle_page_size_is_bounded() {
    let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let oracle = Address::generate(&env);
    client.add_placement_oracle(&company, &oracle);

    // Spread across companies to stay under the per-company active cap.
    let count = MAX_ORACLE_ENGAGEMENTS_PAGE_SIZE + 5;
    let mut owner = company.clone();
    for i in 0..count {
        if i > 0 && i % 40 == 0 {
            owner = funded_company(&env, &token_id);
        }
        let id = std::format!("ORC-{}", i);
        create_with(&env, &client, &token_id, &owner, &recruiter, &arbiter, &id, Some(oracle.clone()), None);
    }

    assert_eq!(client.get_engagement_count_by_oracle(&oracle), count);
    let first = client.get_engagements_by_oracle(&oracle, &0, &1_000);
    assert_eq!(first.len(), MAX_ORACLE_ENGAGEMENTS_PAGE_SIZE);
    // Pages are counted in the clamped size.
    let second = client.get_engagements_by_oracle(&oracle, &1, &1_000);
    assert_eq!(second.len(), 5);
    assert_eq!(second.get(0).unwrap(), s(&env, "ORC-100"));
}

#[test]
fn test_removed_oracle_keeps_engagement_index() {
    let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let oracle = Address::generate(&env);
    client.add_placement_oracle(&company, &oracle);
    create_with(&env, &client, &token_id, &company, &recruiter, &arbiter, "ORC-1", Some(oracle.clone()), None);

    client.remove_placement_oracle(&company, &oracle);
    assert!(!client.is_placement_oracle(&oracle));
    assert_eq!(client.get_engagements_by_oracle(&oracle, &0, &10), vec![&env, s(&env, "ORC-1")]);
}

// ============================================================
// ISSUE #788 — PLACEMENT ORACLE STAKE AND SLASHING
// ============================================================

const MIN_STAKE: i128 = 5_000_000;

/// Oracle funded with tokens and staked at the minimum, then registered.
fn staked_oracle(env: &Env, client: &HireSettleContractClient, token_id: &Address, admin: &Address) -> Address {
    let oracle = Address::generate(env);
    token::StellarAssetClient::new(env, token_id).mint(&oracle, &(MIN_STAKE * 4));
    client.stake_oracle(&oracle, &MIN_STAKE);
    client.add_placement_oracle(admin, &oracle);
    oracle
}

/// Engagement under `company` with `oracle`; the oracle confirms milestone 0.
fn oracle_confirmed(
    env: &Env,
    client: &HireSettleContractClient,
    token_id: &Address,
    company: &Address,
    recruiter: &Address,
    arbiter: &Address,
    oracle: &Address,
    id: &str,
) -> String {
    let id = create_with(env, client, token_id, company, recruiter, arbiter, id, Some(oracle.clone()), None);
    client.submit_proof(recruiter, &id, &0, &s(env, "ipfs://offer"));
    client.oracle_confirm_milestone(oracle, &id, &0);
    id
}

#[test]
fn test_oracle_stake_config_and_stake() {
    let (env, contract_id, token_id, company, _recruiter, _arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    client.set_oracle_stake_config(&company, &token_id, &MIN_STAKE, &1_000);
    assert_eq!(
        client.get_oracle_stake_config(),
        Some(OracleStakeConfig { token: token_id.clone(), min_stake: MIN_STAKE, unbonding_ledgers: 1_000 })
    );

    let oracle = staked_oracle(&env, &client, &token_id, &company);
    assert!(has_event(&env, "placement_oracle_added"));
    client.stake_oracle(&oracle, &1);
    let stake = client.get_oracle_stake(&oracle).unwrap();
    assert_eq!(stake.amount, MIN_STAKE + 1);
    assert_eq!(stake.token, token_id);
    assert!(!stake.unbonding);
    assert_eq!(token::Client::new(&env, &token_id).balance(&oracle), MIN_STAKE * 3 - 1);
    // Oracle stake is tracked: it is not recoverable as stray tokens.
    assert_eq!(client.get_stray_token_balance(&token_id), 0);
}

#[test]
#[should_panic(expected = "OracleStakeRequired")]
fn test_add_placement_oracle_requires_stake() {
    let (env, contract_id, token_id, company, _recruiter, _arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    client.set_oracle_stake_config(&company, &token_id, &MIN_STAKE, &1_000);
    client.add_placement_oracle(&company, &Address::generate(&env));
}

#[test]
#[should_panic(expected = "OracleStakeRequired")]
fn test_add_placement_oracle_rejects_stake_below_minimum() {
    let (env, contract_id, token_id, company, _recruiter, _arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    client.set_oracle_stake_config(&company, &token_id, &MIN_STAKE, &1_000);
    let oracle = Address::generate(&env);
    token::StellarAssetClient::new(&env, &token_id).mint(&oracle, &MIN_STAKE);
    client.stake_oracle(&oracle, &(MIN_STAKE - 1));
    client.add_placement_oracle(&company, &oracle);
}

#[test]
#[should_panic(expected = "OracleStakingNotConfigured")]
fn test_stake_oracle_requires_config() {
    let (env, contract_id, _token_id, _company, _recruiter, _arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    client.stake_oracle(&Address::generate(&env), &1);
}

#[test]
#[should_panic(expected = "InvalidOracleStake")]
fn test_negative_min_oracle_stake_rejected() {
    let (env, contract_id, token_id, company, _recruiter, _arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    client.set_oracle_stake_config(&company, &token_id, &-1, &1_000);
}

#[test]
fn test_existing_oracle_grandfathered_until_restake() {
    let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    // Registered before any stake was required.
    let oracle = Address::generate(&env);
    client.add_placement_oracle(&company, &oracle);
    client.set_oracle_stake_config(&company, &token_id, &MIN_STAKE, &1_000);

    assert_eq!(client.get_oracle_stake(&oracle), None);
    let id = oracle_confirmed(&env, &client, &token_id, &company, &recruiter, &arbiter, &oracle, "GF-1");
    assert_eq!(client.get_milestone(&id, &0).status, MilestoneStatus::Confirmed);
}

#[test]
#[should_panic(expected = "OracleStakeInsufficient")]
fn test_restaked_oracle_loses_grandfathering() {
    let (env, contract_id, token_id, company, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let oracle = Address::generate(&env);
    client.add_placement_oracle(&company, &oracle);
    client.set_oracle_stake_config(&company, &token_id, &MIN_STAKE, &1_000);

    token::StellarAssetClient::new(&env, &token_id).mint(&oracle, &MIN_STAKE);
    client.stake_oracle(&oracle, &(MIN_STAKE - 1));
    oracle_confirmed(&env, &client, &token_id, &company, &recruiter, &arbiter, &oracle, "GF-1");
}

#[test]
#[should_panic(expected = "OracleStillRegistered")]
fn test_unstake_requires_deregistration() {
    let (env, contract_id, token_id, company, _recruiter, _arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    client.set_oracle_stake_config(&company, &token_id, &MIN_STAKE, &1_000);
    let oracle = staked_oracle(&env, &client, &token_id, &company);
    client.unstake_oracle(&oracle);
}

#[test]
fn test_unstake_after_deregistration_and_unbonding_delay() {
    let (env, contract_id, token_id, company, _recruiter, _arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let token_client = token::Client::new(&env, &token_id);
    client.set_oracle_stake_config(&company, &token_id, &MIN_STAKE, &1_000);
    let oracle = staked_oracle(&env, &client, &token_id, &company);
    let before = token_client.balance(&oracle);

    client.remove_placement_oracle(&company, &oracle);
    client.unstake_oracle(&oracle);
    let stake = client.get_oracle_stake(&oracle).unwrap();
    assert!(stake.unbonding);
    assert_eq!(stake.release_ledger, env.ledger().sequence() + 1_000);

    advance_ledger(&env, 1_000);
    assert_eq!(client.withdraw_oracle_stake(&oracle), MIN_STAKE);
    assert_eq!(token_client.balance(&oracle), before + MIN_STAKE);
    assert_eq!(client.get_oracle_stake(&oracle), None);
}

#[test]
#[should_panic(expected = "UnbondingNotElapsed")]
fn test_withdraw_oracle_stake_before_delay_rejected() {
    let (env, contract_id, token_id, company, _recruiter, _arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    client.set_oracle_stake_config(&company, &token_id, &MIN_STAKE, &1_000);
    let oracle = staked_oracle(&env, &client, &token_id, &company);
    client.remove_placement_oracle(&company, &oracle);
    client.unstake_oracle(&oracle);
    advance_ledger(&env, 999);
    client.withdraw_oracle_stake(&oracle);
}

#[test]
#[should_panic(expected = "OracleStakeNotUnbonding")]
fn test_withdraw_oracle_stake_without_unstake_rejected() {
    let (env, contract_id, token_id, company, _recruiter, _arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    client.set_oracle_stake_config(&company, &token_id, &MIN_STAKE, &1_000);
    let oracle = staked_oracle(&env, &client, &token_id, &company);
    client.remove_placement_oracle(&company, &oracle);
    client.withdraw_oracle_stake(&oracle);
}

#[test]
#[should_panic(expected = "OracleStakeUnbonding")]
fn test_stake_while_unbonding_rejected() {
    let (env, contract_id, token_id, company, _recruiter, _arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    client.set_oracle_stake_config(&company, &token_id, &MIN_STAKE, &1_000);
    let oracle = staked_oracle(&env, &client, &token_id, &company);
    client.remove_placement_oracle(&company, &oracle);
    client.unstake_oracle(&oracle);
    client.stake_oracle(&oracle, &1);
}

#[test]
fn test_fraud_ruling_and_slash_to_company() {
    let (env, contract_id, token_id, admin, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let token_client = token::Client::new(&env, &token_id);
    let super_arbiter = Address::generate(&env);
    client.set_super_arbiter(&admin, &super_arbiter);
    client.set_oracle_stake_config(&admin, &token_id, &MIN_STAKE, &1_000);
    let company = funded_company(&env, &token_id);
    let oracle = staked_oracle(&env, &client, &token_id, &admin);
    let id = oracle_confirmed(&env, &client, &token_id, &company, &recruiter, &arbiter, &oracle, "FR-1");

    client.report_oracle_fraud(&company, &id, &0, &s(&env, "candidate never started"));
    let case = client.get_oracle_fraud_case(&id, &0).unwrap();
    assert_eq!(case.status, OracleFraudStatus::Reported);
    assert_eq!(case.oracle, oracle);

    client.rule_oracle_fraud(&super_arbiter, &id, &0, &true);
    assert!(has_event(&env, "oracle_fraud_ruled"));
    assert_eq!(client.get_oracle_fraud_case(&id, &0).unwrap().status, OracleFraudStatus::Fraudulent);

    let company_before = token_client.balance(&company);
    client.slash_oracle_stake(&admin, &id, &0, &(MIN_STAKE / 2));
    assert!(has_event(&env, "oracle_stake_slashed"));
    assert_eq!(token_client.balance(&company), company_before + MIN_STAKE / 2);
    assert_eq!(client.get_oracle_stake(&oracle).unwrap().amount, MIN_STAKE / 2);
    let case = client.get_oracle_fraud_case(&id, &0).unwrap();
    assert_eq!(case.status, OracleFraudStatus::Slashed);
    assert_eq!(case.slashed_amount, MIN_STAKE / 2);
    assert_eq!(client.get_stray_token_balance(&token_id), 0);
}

#[test]
#[should_panic(expected = "OracleStakeInsufficient")]
fn test_slashed_oracle_below_minimum_cannot_confirm() {
    let (env, contract_id, token_id, admin, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let super_arbiter = Address::generate(&env);
    client.set_super_arbiter(&admin, &super_arbiter);
    client.set_oracle_stake_config(&admin, &token_id, &MIN_STAKE, &1_000);
    let oracle = staked_oracle(&env, &client, &token_id, &admin);
    let id = oracle_confirmed(&env, &client, &token_id, &admin, &recruiter, &arbiter, &oracle, "FR-1");
    client.report_oracle_fraud(&admin, &id, &0, &s(&env, "fake"));
    client.rule_oracle_fraud(&super_arbiter, &id, &0, &true);
    client.slash_oracle_stake(&admin, &id, &0, &MIN_STAKE);
    assert_eq!(client.get_oracle_stake(&oracle).unwrap().amount, 0);

    oracle_confirmed(&env, &client, &token_id, &admin, &recruiter, &arbiter, &oracle, "FR-2");
}

#[test]
#[should_panic(expected = "OracleFraudNotEstablished")]
fn test_dismissed_fraud_case_cannot_be_slashed() {
    let (env, contract_id, token_id, admin, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let super_arbiter = Address::generate(&env);
    client.set_super_arbiter(&admin, &super_arbiter);
    client.set_oracle_stake_config(&admin, &token_id, &MIN_STAKE, &1_000);
    let oracle = staked_oracle(&env, &client, &token_id, &admin);
    let id = oracle_confirmed(&env, &client, &token_id, &admin, &recruiter, &arbiter, &oracle, "FR-1");
    client.report_oracle_fraud(&admin, &id, &0, &s(&env, "fake"));
    client.rule_oracle_fraud(&super_arbiter, &id, &0, &false);
    assert_eq!(client.get_oracle_fraud_case(&id, &0).unwrap().status, OracleFraudStatus::Dismissed);
    client.slash_oracle_stake(&admin, &id, &0, &1);
}

#[test]
#[should_panic(expected = "OracleFraudNotEstablished")]
fn test_slash_before_ruling_rejected() {
    let (env, contract_id, token_id, admin, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    client.set_oracle_stake_config(&admin, &token_id, &MIN_STAKE, &1_000);
    let oracle = staked_oracle(&env, &client, &token_id, &admin);
    let id = oracle_confirmed(&env, &client, &token_id, &admin, &recruiter, &arbiter, &oracle, "FR-1");
    client.report_oracle_fraud(&admin, &id, &0, &s(&env, "fake"));
    client.slash_oracle_stake(&admin, &id, &0, &1);
}

#[test]
#[should_panic(expected = "InvalidSlashAmount")]
fn test_slash_more_than_stake_rejected() {
    let (env, contract_id, token_id, admin, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let super_arbiter = Address::generate(&env);
    client.set_super_arbiter(&admin, &super_arbiter);
    client.set_oracle_stake_config(&admin, &token_id, &MIN_STAKE, &1_000);
    let oracle = staked_oracle(&env, &client, &token_id, &admin);
    let id = oracle_confirmed(&env, &client, &token_id, &admin, &recruiter, &arbiter, &oracle, "FR-1");
    client.report_oracle_fraud(&admin, &id, &0, &s(&env, "fake"));
    client.rule_oracle_fraud(&super_arbiter, &id, &0, &true);
    client.slash_oracle_stake(&admin, &id, &0, &(MIN_STAKE + 1));
}

#[test]
#[should_panic(expected = "NotOracleConfirmed")]
fn test_report_fraud_on_company_confirmed_milestone_rejected() {
    let (env, contract_id, token_id, admin, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    client.set_oracle_stake_config(&admin, &token_id, &MIN_STAKE, &1_000);
    let oracle = staked_oracle(&env, &client, &token_id, &admin);
    let id = create_with(&env, &client, &token_id, &admin, &recruiter, &arbiter, "FR-1", Some(oracle), None);
    client.submit_proof(&recruiter, &id, &0, &s(&env, "ipfs://offer"));
    client.confirm_milestone(&admin, &id, &0);
    client.report_oracle_fraud(&admin, &id, &0, &s(&env, "fake"));
}

#[test]
#[should_panic(expected = "unauthorized")]
fn test_report_fraud_by_outsider_rejected() {
    let (env, contract_id, token_id, admin, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    client.set_oracle_stake_config(&admin, &token_id, &MIN_STAKE, &1_000);
    let oracle = staked_oracle(&env, &client, &token_id, &admin);
    let id = oracle_confirmed(&env, &client, &token_id, &admin, &recruiter, &arbiter, &oracle, "FR-1");
    client.report_oracle_fraud(&Address::generate(&env), &id, &0, &s(&env, "fake"));
}

#[test]
#[should_panic(expected = "OracleFraudAlreadyReported")]
fn test_report_fraud_twice_rejected() {
    let (env, contract_id, token_id, admin, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    client.set_oracle_stake_config(&admin, &token_id, &MIN_STAKE, &1_000);
    let oracle = staked_oracle(&env, &client, &token_id, &admin);
    let id = oracle_confirmed(&env, &client, &token_id, &admin, &recruiter, &arbiter, &oracle, "FR-1");
    client.report_oracle_fraud(&admin, &id, &0, &s(&env, "fake"));
    client.report_oracle_fraud(&admin, &id, &0, &s(&env, "fake"));
}

#[test]
#[should_panic(expected = "unauthorized")]
fn test_rule_fraud_by_non_super_arbiter_rejected() {
    let (env, contract_id, token_id, admin, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    client.set_super_arbiter(&admin, &Address::generate(&env));
    client.set_oracle_stake_config(&admin, &token_id, &MIN_STAKE, &1_000);
    let oracle = staked_oracle(&env, &client, &token_id, &admin);
    let id = oracle_confirmed(&env, &client, &token_id, &admin, &recruiter, &arbiter, &oracle, "FR-1");
    client.report_oracle_fraud(&admin, &id, &0, &s(&env, "fake"));
    client.rule_oracle_fraud(&Address::generate(&env), &id, &0, &true);
}

#[test]
fn test_fraud_ruling_by_super_arbiter_panel_quorum() {
    let (env, contract_id, token_id, admin, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let (m1, m2, m3) = (Address::generate(&env), Address::generate(&env), Address::generate(&env));
    client.set_super_arbiter_panel(&admin, &vec![&env, m1.clone(), m2.clone(), m3.clone()], &2);
    client.set_oracle_stake_config(&admin, &token_id, &MIN_STAKE, &1_000);
    let oracle = staked_oracle(&env, &client, &token_id, &admin);
    let a = oracle_confirmed(&env, &client, &token_id, &admin, &recruiter, &arbiter, &oracle, "FR-1");
    let b = oracle_confirmed(&env, &client, &token_id, &admin, &recruiter, &arbiter, &oracle, "FR-2");
    client.report_oracle_fraud(&admin, &a, &0, &s(&env, "fake"));
    client.report_oracle_fraud(&admin, &b, &0, &s(&env, "fake"));

    // 2-of-3 fraudulent votes uphold the case.
    client.rule_oracle_fraud(&m1, &a, &0, &true);
    assert_eq!(client.get_oracle_fraud_case(&a, &0).unwrap().status, OracleFraudStatus::Reported);
    client.rule_oracle_fraud(&m3, &a, &0, &true);
    assert_eq!(client.get_oracle_fraud_case(&a, &0).unwrap().status, OracleFraudStatus::Fraudulent);

    // Two rejections make quorum unreachable: dismissed.
    client.rule_oracle_fraud(&m1, &b, &0, &false);
    client.rule_oracle_fraud(&m2, &b, &0, &true);
    assert_eq!(client.get_oracle_fraud_case(&b, &0).unwrap().status, OracleFraudStatus::Reported);
    client.rule_oracle_fraud(&m3, &b, &0, &false);
    assert_eq!(client.get_oracle_fraud_case(&b, &0).unwrap().status, OracleFraudStatus::Dismissed);
}

#[test]
#[should_panic(expected = "AlreadyVoted")]
fn test_fraud_ruling_double_vote_rejected() {
    let (env, contract_id, token_id, admin, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let (m1, m2) = (Address::generate(&env), Address::generate(&env));
    client.set_super_arbiter_panel(&admin, &vec![&env, m1.clone(), m2.clone()], &2);
    client.set_oracle_stake_config(&admin, &token_id, &MIN_STAKE, &1_000);
    let oracle = staked_oracle(&env, &client, &token_id, &admin);
    let id = oracle_confirmed(&env, &client, &token_id, &admin, &recruiter, &arbiter, &oracle, "FR-1");
    client.report_oracle_fraud(&admin, &id, &0, &s(&env, "fake"));
    client.rule_oracle_fraud(&m1, &id, &0, &true);
    client.rule_oracle_fraud(&m1, &id, &0, &true);
}

#[test]
#[should_panic(expected = "OracleFraudCasePending")]
fn test_withdraw_blocked_while_fraud_case_open() {
    let (env, contract_id, token_id, admin, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    client.set_oracle_stake_config(&admin, &token_id, &MIN_STAKE, &1_000);
    let oracle = staked_oracle(&env, &client, &token_id, &admin);
    let id = oracle_confirmed(&env, &client, &token_id, &admin, &recruiter, &arbiter, &oracle, "FR-1");
    client.report_oracle_fraud(&admin, &id, &0, &s(&env, "fake"));

    client.remove_placement_oracle(&admin, &oracle);
    client.unstake_oracle(&oracle);
    advance_ledger(&env, 1_000);
    client.withdraw_oracle_stake(&oracle);
}

#[test]
fn test_withdraw_allowed_after_fraud_case_dismissed() {
    let (env, contract_id, token_id, admin, recruiter, arbiter) = setup();
    let client = HireSettleContractClient::new(&env, &contract_id);
    let super_arbiter = Address::generate(&env);
    client.set_super_arbiter(&admin, &super_arbiter);
    client.set_oracle_stake_config(&admin, &token_id, &MIN_STAKE, &1_000);
    let oracle = staked_oracle(&env, &client, &token_id, &admin);
    let id = oracle_confirmed(&env, &client, &token_id, &admin, &recruiter, &arbiter, &oracle, "FR-1");
    client.report_oracle_fraud(&admin, &id, &0, &s(&env, "fake"));

    client.remove_placement_oracle(&admin, &oracle);
    client.unstake_oracle(&oracle);
    // Still slashable while unbonding; the ruling here clears the oracle.
    client.rule_oracle_fraud(&super_arbiter, &id, &0, &false);
    advance_ledger(&env, 1_000);
    assert_eq!(client.withdraw_oracle_stake(&oracle), MIN_STAKE);
}
