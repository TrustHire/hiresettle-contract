//! Relayed milestone confirmations signed off-chain (issue #798).
//!
//! A company registers an ed25519 public key once. Afterwards it can confirm
//! a milestone by signing a digest off-chain; anyone (a relayer holding XLM)
//! submits the signature with [`HireSettleContract::confirm_milestone_signed`].
//!
//! # Signed digest
//! The company signs the 32-byte digest
//!
//! ```text
//! sha256(
//!     SIGNED_CONFIRM_DOMAIN            // "hiresettle:confirm_milestone_signed:v1"
//!  || network_id                       // 32 bytes, binds the network
//!  || xdr(contract address)            // binds this contract instance
//!  || xdr(company address)
//!  || xdr(engagement_id)
//!  || milestone_index (u32, big-endian)
//!  || nonce           (u64, big-endian)
//! )
//! ```
//!
//! [`HireSettleContract::get_signed_confirm_digest`] returns the same digest,
//! so clients can check their encoding against the contract.
//!
//! # Replay protection
//! Each company has one sequential nonce, starting at `0`. A signature must
//! carry the current nonce and consumes it, so it cannot be replayed on this
//! or any other engagement, and including the network id and contract
//! address prevents replay on another network or deployment.

use soroban_sdk::{contractimpl, xdr::ToXdr, Address, Bytes, BytesN, Env, String, Symbol};
use crate::*;

#[contractimpl]
impl HireSettleContract {
    /// Company registers (or rotates) the ed25519 public key that signs its
    /// relayed confirmations. `None` removes it, disabling signed
    /// confirmations. Rotating keeps the nonce, so signatures made with the
    /// old key or an already-used nonce stay invalid.
    ///
    /// # Events
    /// `("confirm_key_set", company)` with `public_key`.
    pub fn set_company_confirm_key(env: Env, company: Address, public_key: Option<BytesN<32>>) {
        company.require_auth();
        let key = DataKey4::CompanyConfirmKey(company.clone());
        match &public_key {
            Some(pk) => {
                env.storage().persistent().set(&key, pk);
                env.storage().persistent().extend_ttl(&key, 100_000, 6_300_000);
            }
            None => env.storage().persistent().remove(&key),
        }
        env.events().publish(
            (Symbol::new(&env, "confirm_key_set"), company),
            public_key,
        );
    }

    /// The company's registered confirmation key, if any.
    pub fn get_company_confirm_key(env: Env, company: Address) -> Option<BytesN<32>> {
        env.storage()
            .persistent()
            .get(&DataKey4::CompanyConfirmKey(company))
    }

    /// The nonce the company's next signed confirmation must carry.
    pub fn get_company_confirm_nonce(env: Env, company: Address) -> u64 {
        Self::company_confirm_nonce(&env, &company)
    }

    /// The digest the engagement's company must sign to confirm
    /// `milestone_index` with `nonce` (see the module docs for its layout).
    pub fn get_signed_confirm_digest(
        env: Env,
        engagement_id: String,
        milestone_index: u32,
        nonce: u64,
    ) -> BytesN<32> {
        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        Self::signed_confirm_digest(&env, &engagement.company, &engagement_id, milestone_index, nonce)
    }

    /// Confirm a milestone with the company's off-chain ed25519 signature
    /// over [`Self::get_signed_confirm_digest`]. Anyone may relay the call; no
    /// Soroban authorization from the company is needed.
    ///
    /// Runs the same pause and hold checks as `confirm_milestone` (global
    /// pause, `confirm_milestone` function pause, engagement quarantine,
    /// milestone compliance hold) and then the same confirmation, payout and
    /// receipt logic, with the company recorded as the confirmer.
    ///
    /// # Panics
    /// Everything `confirm_milestone` raises after authorization, plus:
    /// - `"ConfirmKeyNotRegistered"` — the company has no confirmation key.
    /// - `"InvalidConfirmNonce"` — `nonce` is not the company's current nonce.
    /// - A host error when `signature` does not verify.
    ///
    /// # Events
    /// Everything `confirm_milestone` emits, plus
    /// `("milestone_confirmed_signed", engagement_id)` with
    /// `(milestone_index, nonce)`.
    pub fn confirm_milestone_signed(
        env: Env,
        engagement_id: String,
        milestone_index: u32,
        nonce: u64,
        signature: BytesN<64>,
    ) {
        Self::assert_not_paused(&env);
        Self::assert_function_not_paused(&env, FN_CONFIRM_MILESTONE);
        Self::assert_engagement_not_paused(&env, &engagement_id);
        Self::assert_milestone_not_on_hold(&env, &engagement_id, milestone_index);

        let engagement = Self::get_engagement_internal(&env, &engagement_id);
        if engagement.status != EngagementStatus::Active {
            panic!("{}", ERR_ENGAGEMENT_NOT_ACTIVE);
        }
        let company = engagement.company.clone();

        let public_key: BytesN<32> = env
            .storage()
            .persistent()
            .get(&DataKey4::CompanyConfirmKey(company.clone()))
            .unwrap_or_else(|| panic!("ConfirmKeyNotRegistered"));
        let expected_nonce = Self::company_confirm_nonce(&env, &company);
        if nonce != expected_nonce {
            panic!("InvalidConfirmNonce");
        }
        let digest =
            Self::signed_confirm_digest(&env, &company, &engagement_id, milestone_index, nonce);
        env.crypto()
            .ed25519_verify(&public_key, &Bytes::from(digest), &signature);

        // Consume the nonce before any external call made by the payout.
        let nonce_key = DataKey4::CompanyConfirmNonce(company.clone());
        env.storage().persistent().set(&nonce_key, &(nonce + 1));
        env.storage()
            .persistent()
            .extend_ttl(&nonce_key, 100_000, 6_300_000);

        Self::confirm_milestone_core(
            &env,
            engagement,
            &engagement_id,
            milestone_index,
            &company,
            false,
            None,
        );

        env.events().publish(
            (
                Symbol::new(&env, "milestone_confirmed_signed"),
                engagement_id,
            ),
            (milestone_index, nonce),
        );
    }

    fn company_confirm_nonce(env: &Env, company: &Address) -> u64 {
        env.storage()
            .persistent()
            .get(&DataKey4::CompanyConfirmNonce(company.clone()))
            .unwrap_or(0)
    }

    fn signed_confirm_digest(
        env: &Env,
        company: &Address,
        engagement_id: &String,
        milestone_index: u32,
        nonce: u64,
    ) -> BytesN<32> {
        let mut payload = Bytes::from_slice(env, SIGNED_CONFIRM_DOMAIN.as_bytes());
        payload.append(&Bytes::from(env.ledger().network_id()));
        payload.append(&env.current_contract_address().to_xdr(env));
        payload.append(&company.clone().to_xdr(env));
        payload.append(&engagement_id.clone().to_xdr(env));
        payload.extend_from_array(&milestone_index.to_be_bytes());
        payload.extend_from_array(&nonce.to_be_bytes());
        env.crypto().sha256(&payload).to_bytes()
    }
}
