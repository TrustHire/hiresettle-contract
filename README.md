# HireSettle — Recruitment Fee Settlement Contract

[![Test Status](https://github.com/TrustHire/hiresettle-contract/actions/workflows/test.yml/badge.svg)](https://github.com/TrustHire/hiresettle-contract/actions/workflows/test.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Version](https://img.shields.io/badge/version-0.1.0-blue.svg)](contracts/hiresettle/Cargo.toml)

A [Soroban](https://soroban.stellar.org/) smart contract deployed on Stellar for managing recruitment fee settlements through milestone-based escrow payments. Built with `#![no_std]` Rust and the Soroban SDK.

---

## Setup & Installation

### Prerequisites

Before getting started, ensure you have:

- Rust (latest stable version)
- Cargo
- Soroban CLI
- Stellar CLI
- Git

### Clone the Repository

```bash
git clone https://github.com/TrustHire/hiresettle-contract.git
cd hiresettle-contract
```

### Build the Contract

```bash
cd contracts/hiresettle
cargo build
```

### Build the Deployable WASM Artifact

The command above runs on your host target and is only useful for local development and editor tooling. To produce the artifact that actually gets deployed to Stellar, build for the `wasm32v1-none` target:

```bash
rustup target add wasm32v1-none   # one-time setup
cargo build --target wasm32v1-none --release
```

This is equivalent to the Stellar CLI invocation used in CI and the Makefile:

```bash
stellar contract build
```

The resulting WASM binary is emitted at `target/wasm32v1-none/release/hiresettle.wasm`. To optimize it for deployment:

```bash
stellar contract optimize --wasm target/wasm32v1-none/release/hiresettle.wasm
# or simply: make optimize
```

The optimized artifact is `target/wasm32v1-none/release/hiresettle.optimized.wasm`.

Because Soroban runs contracts inside the Stellar WASM VM, the contract must compile to a freestanding WASM binary with no reliance on the host OS — hence the crate is annotated `#![no_std]` and built with the `wasm32v1-none` target, which ships no standard library and no OS interface. By contrast, `cargo build` and `cargo test` (the host-target commands above) compile natively so the tests can run in a normal process with the Soroban host emulated by the SDK.

### Run the Tests

```bash
cargo test
```

---

## Getting Started: One Engagement End-to-End

This walkthrough takes a single engagement from deployment to completion on Stellar **testnet**. A company escrows 100 XLM for a hire, the recruiter proves a placement and gets paid half, and after a one-day retention window, the recruiter gets paid the rest. Finally, the company rates the recruiter.

It uses four roles, each with its own key:

| Role        | Does                                                      |
| ----------- | --------------------------------------------------------- |
| `admin`     | Deploys and initialises the contract                      |
| `company`   | Funds escrow, confirms milestones, rates the recruiter    |
| `recruiter` | Submits proof for each milestone and receives payouts     |
| `arbiter`   | Named on the engagement; only acts if a dispute is raised |

> **Want to see the whole flow in seconds instead of a day?** The same lifecycle, with three milestones and simulated ledger time, runs as a unit test:
> `cd contracts/hiresettle && cargo test test_full_engagement_lifecycle -- --nocapture`
> (see `test_full_engagement_lifecycle` in [`src/test.rs`](contracts/hiresettle/src/test.rs)).

### Step 0 — Build the WASM

Complete [Setup & Installation](#setup--installation) first, then build the optimized artifact from `contracts/hiresettle`:

```bash
cd contracts/hiresettle
make optimize
```

### Step 1 — Create and fund the accounts

```bash
for who in admin company recruiter arbiter; do
  stellar keys generate "$who" --network testnet --fund
done

ADMIN=$(stellar keys address admin)
COMPANY=$(stellar keys address company)
RECRUITER=$(stellar keys address recruiter)
ARBITER=$(stellar keys address arbiter)
```

Friendbot gives each account 10,000 XLM, which is plenty for the escrow and fees.

### Step 2 — Deploy and initialise the contract

```bash
CONTRACT=$(stellar contract deploy \
  --wasm target/wasm32v1-none/release/hiresettle.optimized.wasm \
  --source admin --network testnet)

stellar contract invoke --id "$CONTRACT" --source admin --network testnet \
  -- init --admin "$ADMIN"
```

`init` sets the platform fee to 0 bps (treasury = admin) and the minimum engagement amount to `100_000` raw units. The token allowlist is off by default, so any token is accepted.

### Step 3 — Pick the escrow token

This walkthrough uses native XLM through its Stellar Asset Contract (7 decimals, so `1 XLM = 10_000_000`). To use testnet USDC instead, see [Create a test engagement via CLI](#create-a-test-engagement-via-cli).

```bash
TOKEN=$(stellar contract id asset --asset native --network testnet)
```

### Step 4 — Company creates the engagement and funds escrow

The engagement has two milestones that must sum to 100%:

| Index | Name               | Kind        | Pays | Becomes provable               |
| ----- | ------------------ | ----------- | ---- | ------------------------------ |
| 0     | `Candidate Placed` | `Placement` | 50%  | Immediately (starts `Pending`) |
| 1     | `1-Day Retention`  | `Retention` | 50%  | After 1 day (starts `Locked`)  |

`retention_days` holds one entry per `Retention` milestone, in order. The contract computes each retention unlock ledger as `current_ledger + days × 17_280`. For milestone 1, `prerequisites: [0]` means it cannot be confirmed before milestone 0.

```bash
stellar contract invoke --id "$CONTRACT" --source company --network testnet \
  -- create_engagement \
  --engagement_id "ENG-DEMO-001" \
  --company "$COMPANY" \
  --recruiter "$RECRUITER" \
  --arbiter_setup "{\"arbiters\":[\"$ARBITER\"],\"quorum\":1,\"weights\":null}" \
  --token "$TOKEN" \
  --total_amount 1000000000 \
  --job_title "Senior Engineer" \
  --milestones '[
    {"name":"Candidate Placed","payment_percent":50,"kind":"Placement",
     "valid_after_ledger":0,"proof_hash":"","status":"Pending",
     "proof_submitted_at":0,"replacement_paid_out":"0","prerequisites":[]},
    {"name":"1-Day Retention","payment_percent":50,"kind":"Retention",
     "valid_after_ledger":0,"proof_hash":"","status":"Locked",
     "proof_submitted_at":0,"replacement_paid_out":"0","prerequisites":[0]}
  ]' \
  --retention_days '[1]' \
  --config '{"metadata_hash":null,"co_recruiter":null,"recruiter_split_bps":10000,
    "contract_pdf_hash":null,"referrer":null,"tags":null,"is_public":false,
    "stream_duration_ledgers":null,"recruiter_bond_amount":null,
    "bundle_id":null,"fund_from_pool":false,"snapshot_fee_tier":false,
    "co_recruiter_bond_amount":null,"pull_payouts":false,
    "require_recruiter_acceptance":false,"end_ledger":null,
    "placement_oracles":[],"oracle_quorum":0,"external_ref":null}'
```

This call transfers 100 XLM from the company to the contract. The contract sets each milestone's `valid_after_ledger` and `status` itself, so pass `0`, `""` and the starting status shown in the command. `recruiter_split_bps: 10000` sends the whole payout to the recruiter because there is no co-recruiter.

Check the result:

```bash
stellar contract invoke --id "$CONTRACT" --network testnet --source admin \
  -- get_engagement_summary --engagement_id "ENG-DEMO-001"     # status: Active, released_amount: 0

stellar contract invoke --id "$CONTRACT" --network testnet --source admin \
  -- get_all_milestone_statuses --engagement_id "ENG-DEMO-001" # ["Pending","Locked"]
```

### Step 5 — Recruiter submits placement proof

A proof is any non-empty string of up to 200 characters, usually an IPFS CID or URI pointing to the evidence (e.g. a signed offer letter). A proof hash cannot be reused on another milestone in the same engagement.

```bash
stellar contract invoke --id "$CONTRACT" --source recruiter --network testnet \
  -- submit_proof \
  --recruiter "$RECRUITER" \
  --engagement_id "ENG-DEMO-001" \
  --milestone_index 0 \
  --proof_hash "ipfs://QmOfferLetterDemo"
```

Milestone 0 moves to `ProofSubmitted`.

### Step 6 — Company confirms, and the first payment is released

```bash
stellar contract invoke --id "$CONTRACT" --source company --network testnet \
  -- confirm_milestone \
  --company "$COMPANY" \
  --engagement_id "ENG-DEMO-001" \
  --milestone_index 0
```

The contract pays `1_000_000_000 × 50 / 100 = 500_000_000` (50 XLM) to the recruiter, minus the [platform fee](#platformfee) (0 here). Milestone 0 is now `Confirmed`, and `get_escrow_balance` returns `500000000`.

If the company does not respond within the confirm window (~5 days), anyone can call [`force_confirm_milestone`](#force_confirm_milestone--confirm-window-timeout-override) to pay the recruiter. If the company disagrees with the proof, it calls `raise_dispute` instead, and the arbiter votes (see [Dispute Resolution Flow](#milestone-state-machine)).

### Step 7 — Wait out the retention window, then unlock

Milestone 1 stays `Locked` until its unlock ledger (~17,280 ledgers, about one day). Check how long is left:

```bash
stellar contract invoke --id "$CONTRACT" --network testnet --source admin \
  -- ledgers_until_unlock --engagement_id "ENG-DEMO-001" --milestone_index 1
```

When this returns `0`, anyone can unlock it. `unlock_milestone` is permissionless, so a keeper bot usually runs it:

```bash
stellar contract invoke --id "$CONTRACT" --source admin --network testnet \
  -- unlock_milestone --engagement_id "ENG-DEMO-001" --milestone_index 1
```

Milestone 1 moves from `Locked` to `Pending`.

### Step 8 — Retention proof and final confirmation

```bash
stellar contract invoke --id "$CONTRACT" --source recruiter --network testnet \
  -- submit_proof \
  --recruiter "$RECRUITER" \
  --engagement_id "ENG-DEMO-001" \
  --milestone_index 1 \
  --proof_hash "ipfs://QmRetentionPayrollDemo"

stellar contract invoke --id "$CONTRACT" --source company --network testnet \
  -- confirm_milestone \
  --company "$COMPANY" \
  --engagement_id "ENG-DEMO-001" \
  --milestone_index 1
```

This releases the remaining 50 XLM. All milestones are now `Confirmed`, so the engagement becomes `Completed` and emits `engagement_completed`.

### Step 9 — Rate the recruiter and verify

A company can rate the recruiter once per completed engagement, from 1 to 5 stars:

```bash
stellar contract invoke --id "$CONTRACT" --source company --network testnet \
  -- rate_recruiter --company "$COMPANY" --engagement_id "ENG-DEMO-001" --stars 5
```

Verify the final state:

```bash
stellar contract invoke --id "$CONTRACT" --network testnet --source admin \
  -- get_engagement_summary --engagement_id "ENG-DEMO-001"   # status: Completed, released_amount: 1000000000

stellar contract invoke --id "$CONTRACT" --network testnet --source admin \
  -- get_escrow_balance --engagement_id "ENG-DEMO-001"       # 0

stellar contract invoke --id "$CONTRACT" --network testnet --source admin \
  -- get_recruiter_rating --recruiter "$RECRUITER"           # {"rating_count":1,"total_stars":5}

stellar contract invoke --id "$TOKEN" --network testnet --source admin \
  -- balance --id "$RECRUITER"
```

The recruiter's XLM balance is about 100 XLM above its starting 10,000 XLM. It is slightly less than that because the recruiter paid transaction fees for its two `submit_proof` calls.

### What you just did

```
create_engagement ─► submit_proof(0) ─► confirm_milestone(0) ─► [~1 day] ─► unlock_milestone(1)
   (escrow 100)        Pending→Proof      50 XLM → recruiter                  Locked→Pending
                                                                                   │
rate_recruiter ◄── Completed ◄── confirm_milestone(1) ◄── submit_proof(1) ◄───────┘
                                   50 XLM → recruiter
```

### Where to go next

- **Things went wrong?** Look up `raise_dispute` / `cast_arbiter_vote`, `request_replacement`, `request_early_exit`, `cancel_engagement` and `expire_engagement` in [Which write function do I call?](#which-write-function-do-i-call).
- **Splitting a fee between two recruiters?** Set `co_recruiter` and `recruiter_split_bps` in the config (see [Key Features](#key-features)).
- **A call panicked?** Find the message in [Errors](#errors).
- **Building an indexer or UI?** See [Events](#events) and [Which query do I call?](#which-query-do-i-call).
- **Pausing one entry point, or requiring cosigner approval for admin setters?** See [Per-Function Pause and Sensitive Functions](#per-function-pause-and-sensitive-functions).
- **Letting another address pause, set fees, or manage the arbiter pool?** See [Role-Based Admin](#role-based-admin-pauser-fee-manager-arbiter-pool-manager).
- **Changing the platform fee with a delay, so payers see it coming?** See [Scheduled Platform Fee Changes (#541)](#scheduled-platform-fee-changes-541).
- **Paying a recruiter in another token?** See [Recruiter Payout Tokens and the Swap Adapter (#458)](#recruiter-payout-tokens-and-the-swap-adapter-458).
- **Vesting payouts over time?** See [Streamed Milestone Payouts (#466)](#streamed-milestone-payouts-466).
- **Capping how many engagements a recruiter holds?** See [Recruiter Active-Engagement Caps (#482)](#recruiter-active-engagement-caps-482).
- **Shortening proof cooldowns for well-rated recruiters?** See [Rating-Based Proof Cooldown Discount (#470)](#rating-based-proof-cooldown-discount-470).
- **Cancelling a pending contract upgrade, or delaying re-proposal of a rejected split amendment?** See [Contract Upgrades](#contract-upgrades) and [Amendment Re-proposal Cooldown](#amendment-re-proposal-cooldown).
- **Setting a hard deadline so the engagement closes automatically, or unblocking a paused engagement when the admin key is lost?** See [Hard End Dates and the Paused-Engagement Escape Hatch](#hard-end-dates-and-the-paused-engagement-escape-hatch).

---

## Overview

### Module Architecture

The contract is organized into focused feature modules, all re-exported from `lib.rs`. The diagram below shows the module-to-module dependency flow (coarse-grained, function-level dependencies omitted).

```mermaid
flowchart TD
    %% Foundational layer (no internal deps)
    constants["constants<br/>(numeric defaults)"]
    errors["errors<br/>(panic messages)"]

    %% Core types & storage keys
    enums["enums<br/>(MilestoneStatus, EngagementStatus,<br/>DataKey, ConfigKey, ExtKey, DataKey2, DataKey3)"]
    types["types<br/>(Engagement, Milestone, ArbiterVoteRecord,<br/>PlatformFee, FeeTier, ...)"]

    %% Internal utilities used by all feature modules
    helpers["helpers<br/>(storage access, auth guards,<br/>fee resolution, validation, TTL)"]

    %% Feature modules (alphabetical)
    admin["admin<br/>(init, config setters, pause, upgrade)"]
    engagement["engagement<br/>(create, lifecycle, top-up)"]
    milestones["milestones<br/>(unlock, proof, confirm, batch, force)"]
    disputes["disputes<br/>(raise, vote, escalate, super-arbiter)"]
    transfers["transfers<br/>(cosigners, role transfer)"]
    queries["queries<br/>(read-only getters)"]
    arbiter_pool["arbiter_pool<br/>(pool mgmt, random panel draw)"]
    payout["payout<br/>(swap adapter, token preference)"]
    ratings["ratings<br/>(star ratings, summaries)"]
    bonds["bonds<br/>(collateral bonds, bundles)"]
    features["features<br/>(pooled escrow, emergency pause, rebate)"]
    integrations["integrations<br/>(placement oracles, invoice refs,<br/>external refs, attesters)"]

    %% Dependency edges
    constants --> helpers
    errors --> helpers
    enums --> types
    enums --> helpers
    types --> helpers
    constants --> admin
    errors --> admin
    helpers --> admin
    types --> admin
    enums --> admin

    constants --> engagement
    errors --> engagement
    helpers --> engagement
    types --> engagement
    enums --> engagement

    constants --> milestones
    errors --> milestones
    helpers --> milestones
    types --> milestones
    enums --> milestones

    errors --> disputes
    helpers --> disputes
    types --> disputes
    enums --> disputes

    helpers --> transfers
    types --> transfers
    enums --> transfers

    helpers --> queries
    types --> queries
    enums --> queries

    constants --> arbiter_pool
    helpers --> arbiter_pool
    types --> arbiter_pool
    enums --> arbiter_pool

    types --> payout
    enums --> payout

    helpers --> ratings
    types --> ratings
    enums --> ratings

    helpers --> bonds
    types --> bonds
    enums --> bonds

    constants --> features
    helpers --> features
    types --> features
    enums --> features

    constants --> integrations
    errors --> integrations
    helpers --> integrations
    types --> integrations
    enums --> integrations
    milestones --> integrations

    %% Styling
    classDef foundational fill:#f5f5f5,stroke:#999,stroke-width:1px;
    classDef core fill:#e8f4fd,stroke:#2196f3,stroke-width:2px;
    classDef internal fill:#fff3e0,stroke:#ff9800,stroke-width:2px;
    classDef feature fill:#e8f5e9,stroke:#4caf50,stroke-width:1px;

    class constants,errors foundational;
    class enums,types core;
    class helpers internal;
    class admin,engagement,milestones,disputes,transfers,queries,arbiter_pool,payout,ratings,bonds,features,integrations feature;
```

## Glossary

- **Engagement**: An agreement or project contract initiated between parties on the platform.
- **Milestone**: A specific checkpoint or deliverable within an engagement that triggers payouts upon approval.
- **Retention**: Funds held in escrow until all engagement conditions or warranty periods are satisfied.
- **Cosigner**: An authorized third party required to sign or approve specific actions or state transitions.
- **Super-arbiter**: A high-level administrative entity with authority to resolve escalations and dispute deadlocks.
- **Quorum**: The minimum threshold of votes or signatures required to execute a governance or arbitration action.
- **Amendment**: A formal modification proposed and agreed upon to update the terms of an active engagement.

HireSettle governs the relationship between a **hiring company** and a **recruiter** by locking the total agreed fee in an escrow wallet at engagement creation. As the recruiter delivers on each milestone (placement, 30-day retention, 90-day retention, etc.), the company confirms the deliverable, releasing a proportional payment from escrow. If disputes arise, an M-of-N arbiter panel votes to resolve them. The contract handles the entire lifecycle: creation, proof submission, confirmation, dispute, replacement, early exit, cancellation, and expiry.

### Core Concepts

- **Engagement** — A single recruitment contract identified by a unique string ID. Stores the company, recruiter, arbiters, token, total fee, milestone list, and lifecycle status.
- **Milestone** — A discrete payment trigger with a name, payment percentage, type (`Placement` or `Retention`), time-gate ledger, proof hash, and status (`Locked` → `Pending` → `ProofSubmitted` → `Confirmed` / `Disputed` → `Resolved`).
- **Escrow** — Funds are transferred from the company to the contract at creation. Milestone payments release proportional amounts to the recruiter (minus platform fees). Remaining escrow is refunded on cancellation or expiry.
- **Dispute Resolution** — The company raises a dispute on a proof-submitted milestone. Arbiters vote approve/reject; if `approve_votes >= quorum`, payment is released; if `reject_votes > arbiters.len() - quorum`, the proof is cleared and the milestone returns to `Pending`.

### Milestone State Machine

Each milestone transitions through the following states. For `Retention` milestones the initial state is `Locked`; `Placement` milestones start in `Pending`.

```

   ┌────────┐  unlock   ┌─────────┐  submit   ┌───────────────┐
   │ Locked │ ────────> │ Pending │ ────────> │ ProofSubmitted │
   └────────┘           └─────────┘            └───────┬───────┘
                        ^                              │
                        │          ┌────────────────────┼────────────────┐
                        │          │                    │                │
                        │          v                    v                │
                        │   ┌──────────┐         ┌──────────┐           │
                        │   │ Resolved │         │ Disputed │           │
                        │   └──────────┘         └─────┬────┘           │
                        │                              │                │
                        │              ┌───────────────┼────────────┐   │
                        │              │               │            │   │
                        │              v               v            │   │
                        │    ┌──────────────────┐ ┌───────────┐     │   │
                        │    │ Reject quorum    │ │ Approve   │     │   │
                        │    │ (back to Pending)│ │ quorum    │     │   │
                        │    └──────────────────┘ │ (released)│     │   │
                        │                         └─────┬─────┘     │   │
                        │                               │           │   │
                        └───────────────────────────────┼───────────┘   │
                                                         │               │
                                                         v               │
                                                    ┌──────────┐         │
                                                    │ Confirmed│ <───────┘
                                                    └──────────┘

   force_confirm_milestone can also move ProofSubmitted → Confirmed
   after the confirm window elapses.

   batch_confirm_milestones can confirm multiple ProofSubmitted
   milestones atomically.

   close_engagement_at_end auto-confirms every ProofSubmitted milestone
   and refunds the rest once the engagement's end_ledger has passed.

   emergency_exit cancels a paused engagement and refunds all unreleased
   escrow once the quarantine has lasted longer than the configured
   pause-escape delay.
```

**Dispute Resolution Flow** (via `cast_arbiter_vote`):

1. Company calls `raise_dispute` → milestone moves to `Disputed`.
2. Arbiters call `cast_arbiter_vote(approve=true/false)`.
3. When `approve_votes >= quorum` → payment released, milestone → `Confirmed`.
4. When `reject_votes > arbiters.len() - quorum` → proof cleared, milestone returns to `Pending`.
5. Vote tally stored as `ArbiterVoteRecord`; duplicate votes rejected.

---

## Key Features

| Feature                           | Description                                                                                                                                                                                                                                                           |
| --------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Milestone-based escrow**        | Funds locked at creation; released per-milestone on confirmation. Percentages sum to 100%.                                                                                                                                                                            |
| **Placement & Retention types**   | Placement starts `Pending`; retention starts `Locked` and requires a ledger time-gate to elapse.                                                                                                                                                                      |
| **Multi-arbiter disputes**        | M-of-N arbiter voting to resolve disputes. Approve releases payment; reject resets milestone.                                                                                                                                                                         |
| **Co-recruiter split**            | Optional `co_recruiter` address with configurable basis-point split for shared-fee engagements.                                                                                                                                                                       |
| **Proof cooldown**                | Configurable minimum ledger gap between proof resubmissions (default ~4 hours).                                                                                                                                                                                       |
| **Admin configuration**           | Platform fee (up to 5%), token allowlist, max milestones, max retention days, inactivity timeout, confirm/dispute windows, arbiter fee (up to 2%), proof hash length, ledgers-per-day, storage TTL, upgrade lock duration, emergency pause config, dispute cycle cap. |
| **Auto / force confirm**          | If the company does not act within the confirm window (~5 days), any address can force-confirm.                                                                                                                                                                       |
| **Batch confirmation**            | Confirm multiple milestones atomically in a single transaction.                                                                                                                                                                                                       |
| **Recruiter early exit**          | Recruiter requests exit; company accepts (refunds remaining escrow) or rejects (returns to Active).                                                                                                                                                                   |
| **Candidate replacement**         | Company requests replacement, resetting milestones and adjusting retention timers.                                                                                                                                                                                    |
| **Engagement expiry**             | Permissionless keeper function — expires after an inactivity timeout (~60 days), refunds company.                                                                                                                                                                     |
| **Amendment proposals**           | Company or recruiter proposes a `payment_percent` change; the other party must accept within a TTL. Amendment history is logged (capped at 20 entries).                                                                                                               |
| **Arbiter succession**            | Arbiters can nominate and claim successors for their slots.                                                                                                                                                                                                           |
| **Contract upgrade**              | Admin proposes a WASM upgrade with a mandatory time-lock (~1 day); execution is permissionless after the lock.                                                                                                                                                        |
| **Admin renouncement**            | Admin can permanently renounce, making the contract immutable. All admin-gated functions fail after renouncement.                                                                                                                                                     |
| **Contract PDF attestation**      | Optional `contract_pdf_hash` (e.g. SHA-256 of the signed PDF) stored at creation for audit trail.                                                                                                                                                                     |
| **Engagement listing**            | Per-company paginated engagement ID list (issue #35) and global engagement counter (issue #34).                                                                                                                                                                       |
| **Unlock progress query**         | `get_unlock_progress()` returns `(unlocked_count, total)` — how many milestones are past `Locked` status.                                                                                                                                                             |
| **Cosigners**                     | A company or recruiter can register a secondary [cosigner](#cosigners) address equally authorized to act on its behalf, without sharing the primary key.                                                                                                              |
| **Emergency M-of-N pause**        | Admin configures an emergency signer set (M-of-N) that can pause the contract or individual engagements without admin approval. See [Emergency Multi-Sig Pause](#emergency-multi-sig-pause-474).                                                                      |
| **Emergency signer rotation**     | Emergency signers replace a member by M-of-N vote, or a signer replaces its own key via `rotate_emergency_signer`. See [Emergency Signer Rotation](#emergency-signer-rotation).                                                                                  |
| **Dispute cycle cap**             | Admin sets a maximum number of dispute cycles per milestone. When reached, escalation becomes instant. Default: unlimited. See [Dispute Cycle Cap](#dispute-cycle-cap-481).                                                                                           |
| **Retainer milestones**           | `MilestoneKind::Retainer(interval_ledgers)` pays a fixed instalment every interval without proof; the company can cancel future instalments. See [Retainer Milestones](#retainer-milestones-674). |
| **Placement oracles**             | Admin-registered integrations (e.g. an HRIS) that an engagement can opt into to confirm `Placement` milestones by quorum; the company keeps manual confirm and dispute. See [Placement Oracles](#placement-oracles-667). |
| **Verification badges & attesters** | Admin or registered attesters issue recruiter/company badges with issuer records; admin company badges can expire. See [Verification Badges and Attesters](#verification-badges-and-attesters-476-660-661). |
| **Per-engagement dispute window** | Company and recruiter can agree on a custom dispute window (overriding the global default) for a specific engagement. See [Per-Engagement Dispute Window Override](#per-engagement-dispute-window-override-469).                                                      |

---

## Data Types

### `Engagement`

The full on-chain record:

- `id`, `company`, `recruiter`, `arbiters`, `quorum`, `token`
- `total_amount`, `released_amount`, `job_title`
- `metadata_hash` (optional IPFS CID), `contract_pdf_hash` (optional attestation hash)
- `created_at_ledger`, `last_activity_ledger`
- `milestones` (Vec<Milestone>), `status`, `co_recruiter`, `recruiter_split_bps`

### `Milestone`

- `name`, `payment_percent`, `kind` (Placement | Retention | [Retainer(interval_ledgers)](#retainer-milestones-674) | Shortlist(min_candidates)), `valid_after_ledger`
- `proof_hash`, `status` (Locked | Pending | ProofSubmitted | Confirmed | Disputed | Resolved), `proof_submitted_at`

### `EngagementConfig`

Passed at creation to stay within Soroban's 10-parameter limit:

- `metadata_hash` (Option<String>), `contract_pdf_hash` (Option<String>)
- `co_recruiter` (Option<Address>), `recruiter_split_bps` (u32)
- `is_public` (bool) — opt the engagement into `get_public_engagement_ids`. Set once at creation and cannot be changed afterwards. See [Engagement visibility](#engagement-visibility).
- `pull_payouts` (bool) — credit payouts to a claimable balance instead of transferring them. Default `false`. See [Pull payouts](#pull-payouts-547).
- `require_recruiter_acceptance` (bool) — create the engagement as an `Offered` offer the recruiter must accept. Default `false`. See [Recruiter acceptance](#recruiter-acceptance-569).
- `placement_oracles` (Vec<Address>), `oracle_quorum` (u32) — registered oracles allowed to confirm `Placement` milestones, and how many votes confirm. Empty list and `0` keep manual-only confirmation. See [Placement Oracles](#placement-oracles-667).

### `EngagementStatus`

`Active` → `Completed` | `Cancelled` | `Expired` | `ReplacementRequested` | `ExitRequested`

`Offered` → `Active` (recruiter accepts) | `Cancelled` (company withdraws) | `Expired`. Only engagements created with `require_recruiter_acceptance` start as `Offered`.

### `EngagementSummary`

```rust
pub struct EngagementSummary {
    pub id: String,                  // unique engagement identifier
    pub job_title: String,           // short title set at creation
    pub company: Address,
    pub recruiter: Address,
    pub total_amount: i128,          // total fee locked (stroops)
    pub released_amount: i128,       // amount paid out so far
    pub status: EngagementStatus,
    pub milestone_count: u32,        // total milestones (does not change)
    pub created_at_ledger: u32,
}
```

Lightweight read-only view returned by `get_engagement_summary`, omitting the milestone vector for efficient dashboard listing.

### `ConfigSnapshot`

```rust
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
    pub due_soon_window_ledgers: u32,
    pub amendment_ttl_ledgers: u32,
    pub extension_ttl_ledgers: u32,
    pub inactivity_timeout_ledgers: u32,
    pub storage_ttl_extend_to: u32,
    pub upgrade_lock_duration_ledgers: u32,
    pub ledgers_per_day: u32,
    pub max_milestones: u32,
    pub max_retention_days: u32,
    pub max_replacements: u32,
    pub max_active_per_company: u32,
    pub max_proof_hash_length: u32,
    pub min_engagement_amount: i128,
    pub token_allowlist_enabled: bool,
    pub min_quorum_ratio_bps: u32,
}
```

Every admin-configurable contract parameter in one read-only struct, returned by
`get_config_snapshot`. Each field mirrors the value its dedicated getter would
return at the same ledger, including the defaults applied to parameters that were
never explicitly set.

#### Minimum Quorum Ratio

The `min_quorum_ratio_bps` field enforces a minimum ratio between the quorum and
the total number of arbiters (panel size) when creating an engagement. This prevents
configurations where an unreasonably small quorum could compromise dispute resolution
quality.

- **Configuration**: `set_min_quorum_ratio_bps(admin, bps)` — admin only. Value is in basis points (0–10000).
- **Query**: `get_min_quorum_ratio_bps()` — returns the current ratio in basis points. Default is 0 (no minimum).
- **Enforcement**: At `create_engagement` time, the contract checks:
  ```
  quorum * 10_000 >= arbiters.len() * min_quorum_ratio_bps
  ```
  If this condition fails, the transaction panics with "quorum below minimum ratio".

**Example**: With `min_quorum_ratio_bps` set to 5000 (50%), a 5-arbiter panel must have
a quorum of at least 3 (since 3/5 = 60% ≥ 50%). A quorum of 1 or 2 would be rejected.

### `AmendmentEntry`

```rust
pub struct AmendmentEntry {
    pub proposer: Address,           // company or recruiter who proposed
    pub old_payment_percent: u32,
    pub new_payment_percent: u32,
    pub ledger: u32,                 // ledger when the amendment was accepted
}
```

History entry recorded when a milestone payment-percent amendment is accepted.

### `AmendmentProposal`

```rust
pub struct AmendmentProposal {
    pub proposer: Address,
    pub new_payment_percent: u32,
    pub proposed_at_ledger: u32,
    pub expires_at_ledger: u32,      // proposal TTL; expires if not accepted in time
}
```

A pending milestone amendment proposal; either party may propose and the other must accept before expiry.

### `ArbiterSetup`

```rust
pub struct ArbiterSetup {
    pub arbiters: Vec<Address>,      // ordered list eligible to vote on disputes
    pub quorum: u32,                 // M-of-N votes required to resolve
}
```

Bundled argument passed to `create_engagement` to configure the arbitration panel (keeps parameter count within Soroban's 10-arg limit).

### `ArbiterVoteRecord`

```rust
pub struct ArbiterVoteRecord {
    pub approve_votes: u32,
    pub reject_votes: u32,
    pub voted: Vec<Address>,         // prevents double-voting
}
```

Per-dispute vote tally stored on-chain until the dispute resolves (approve or reject quorum is reached).

### `ArbiterVoteCounts`

```rust
pub struct ArbiterVoteCounts {
    pub approve_votes: u32,
    pub reject_votes: u32,
}
```

````

Returned by `get_arbiter_votes` — lightweight view of the current tally without the voter list.

### `ArbiterNomination`

```rust
pub struct ArbiterNomination {
    pub current: Address,            // nominating arbiter
    pub nominee: Address,            // successor
}
````

Stored under `DataKey::PendingArbiter` during arbiter succession; the nominee calls `claim_arbiter` to finalise.

### `UpgradeProposal`

```rust
pub struct UpgradeProposal {
    pub new_wasm_hash: BytesN<32>,   // new contract WASM hash
    pub execute_after_ledger: u32,   // earliest ledger at which execution is allowed
}
```

Pending contract WASM upgrade proposal; subject to an admin-configurable time-lock (default 17,280 ledgers ≈ 1 day).

## `PlatformFee`

The contract can deduct a configurable fee from every milestone payout before the recruiter is paid.

### Configuration

- **Set Fee**: `set_platform_fee(admin, bps, treasury)` — admin only. `bps` is capped at 500 (5%); exceeding it panics with `FeeTooHigh`.
- **Read Fee**: `get_platform_fee()` — returns `(bps, treasury)`. Permissionless.
- **Default**: 0 bps, treasury = admin, set at `init`. No fee is taken until an admin raises it.

### How it's applied

On `confirm_milestone`, `batch_confirm_milestones`, and `force_confirm_milestone`:

Platform fee is deducted from each milestone payment before release to the recruiter.

gross_share = total_amount × payment_percent ÷ 100
fee_amount = gross_share × platform_fee_bps ÷ 10_000
net_payment = gross_share − fee_amount // this is what the recruiter actually receives

`fee_amount` is transferred to `treasury`; a `platform_fee_collected` event `(milestone_index, fee_amount, treasury)` is emitted whenever `fee_amount > 0` (no event when the fee is 0). Approved disputes (`cast_arbiter_vote`, `cast_arbiter_split_vote`, `super_arbiter_resolve`) also deduct the platform fee, then take the arbiter fee from what is left (see `set_arbiter_fee`). Every payout path resolves the rate the same way; see [Which fee reductions apply on each payout path](#which-fee-reductions-apply-on-each-payout-path). When [multiple treasuries](#multiple-treasuries-540) are configured, the fee is split across them instead and one `platform_fee_collected` event is emitted per treasury.

When fee tiers are configured, `platform_fee_bps` in the formula above is the **resolved** rate for that engagement's `total_amount` (see [Fee tiers](#fee-tiers)), not necessarily the base `PlatformFee.bps` returned by `get_platform_fee()`.

### Fee tiers

Admin can scale the platform fee down for larger engagements instead of charging every size the same flat `bps`. Each bracket is a `FeeTier`. Tiers are optional: an empty list means the base `PlatformFee.bps` applies to every engagement.

#### Configuration

- **Set Tiers**: `set_fee_tiers(admin, tiers)` — admin only. Replaces the entire list. Pass an empty vector to clear all tiers (back to a flat fee). Emits `fee_tiers_set` with payload `tiers.len()`.
- **Read Tiers**: `get_fee_tiers()` — returns `Vec<FeeTier>`. Permissionless. Empty vector = no tiering.
- **Default**: no tiers stored. `get_platform_fee()` still returns the base `(bps, treasury)` even when tiers are set; it does not return the resolved rate for a given amount.

```rust
pub struct FeeTier {
    pub threshold: i128,             // inclusive min engagement.total_amount
    pub bps: u32,                    // platform fee for this bracket (basis points)
}
```

#### How a tier is selected

At fee-calculation time the contract walks the stored list from **highest `threshold` to lowest** and uses the first tier whose `threshold` is `<= engagement.total_amount`. If no tier matches, the base `PlatformFee.bps` applies.

Example with base fee `200` bps and two tiers `(10_000_000, 150)` then `(100_000_000, 100)`:

| `total_amount` | Rate used                               |
| -------------- | --------------------------------------- |
| `5_000_000`    | `200` (below every threshold → base)    |
| `10_000_000`   | `150`                                   |
| `100_000_000`  | `100` (highest matching threshold wins) |

#### Validation

`set_fee_tiers` panics unless all of the following hold:

| Rule                                        | Panic                                         |
| ------------------------------------------- | --------------------------------------------- |
| At most 10 tiers                            | `too many fee tiers`                          |
| Each `bps` ≤ current base `PlatformFee.bps` | `tier bps exceeds base platform fee`          |
| Each `threshold` > 0                        | `tier threshold must be positive`             |
| Thresholds strictly ascending               | `tiers must be sorted by ascending threshold` |

The 500 bps `FeeTooHigh` cap is enforced on `set_platform_fee`, not here. A tier cannot charge **more** than the current base fee (tiers are discounts for larger size, not surcharges). Caller must also be admin and the contract must not be paused (`ContractPaused`, `NoAdmin`, `unauthorized`).

#### Snapshot mode (#505)

By default an engagement's tier is re-resolved against the live tier list at every payout, so a later `set_fee_tiers` call changes the rate of engagements already in flight. Setting `EngagementConfig::snapshot_fee_tier = true` resolves the tier once in `create_engagement` and reuses it for every later payout on that engagement. When no tier matches, the base rate at creation is frozen instead.

Only the tier lookup is frozen. At payout time a fee waiver still zeroes the fee, and the live referral discount is still subtracted from the frozen rate. `get_fee_tier_snapshot(engagement_id)` returns the frozen bps, or `None` for engagements that track the live tiers. The snapshot is not re-resolved when `top_up_escrow` grows `total_amount`.

### Referral discount

Engagements may carry an optional `referrer` address (set at creation via
`Engagement` / `EngagementConfig`). That field alone does not change fees.

Admin setup:

- `add_referrer` / `remove_referrer` / `get_referrers` — maintain the recognised
  referrer list stored under `DataKey::Referrers`.
- `set_referral_discount_bps(admin, bps)` / `get_referral_discount_bps()` —
  configure how many basis points to subtract from the platform fee when the
  engagement’s `referrer` is on that list (max 500 bps, same cap as the platform
  fee). Default discount is `0`.

On every payout path the contract computes an **effective** platform-fee
rate as follows. An admin [fee waiver](#fee-waiver) overrides all of them.

1. Start from the base rate: the [company override](#per-company-fee-override-539)
   if one is set, otherwise the per-token override (or the global platform fee
   `bps`) run through the matching **fee tier** when `set_fee_tiers` is in use —
   larger `total_amount` can qualify for a lower tier `bps`.
2. If `engagement.referrer` is `Some(addr)` **and** `addr` is in the recognised
   referrer list, subtract `referral_discount_bps` from that rate.
3. Floor at `0` (the platform fee never goes negative).

Then:

```text
fee_amount  = payment × effective_bps ÷ 10_000
net_payment = payment − fee_amount
```

If there is no referrer, the referrer is not on the list, or the discount is `0`, the effective rate is unchanged from the base / tier rate.

Referral discount applies only to the **platform** fee path above. Arbiter fees from dispute resolution
(`cast_arbiter_vote` / `set_arbiter_fee`) are separate and are not reduced by the referral discount.

```rust
pub struct PlatformFee {
    pub bps: u32,                    // fee in basis points (max 500 = 5%)
    pub treasury: Address,           // fee recipient
}
```

### Fee waiver

The admin can switch off the platform fee for a single engagement, for example a promotional or goodwill placement, without changing the contract-wide fee.

| Function                                   | Caller | Description                                                                                   | Panics                                            |
| ------------------------------------------ | ------ | --------------------------------------------------------------------------------------------- | ------------------------------------------------- |
| `waive_platform_fee(admin, engagement_id)` | Admin  | Waive the platform fee for every **future** payout on this engagement.                        | `NoAdmin`, `unauthorized`, `engagement not found` |
| `is_fee_waived(engagement_id)` → `bool`    | Anyone | Return `true` if a waiver has been recorded. Unknown IDs return `false` instead of panicking. | —                                                 |

Behaviour:

- **It overrides every other fee setting.** While a waiver is in place the effective platform-fee rate is `0`, whatever the base `PlatformFee.bps`, the matching fee tier or the referral discount. This applies on every path that pays out a milestone: `confirm_milestone`, `batch_confirm_milestones`, `force_confirm_milestone`, `cast_arbiter_vote`, `cast_arbiter_split_vote`, `super_arbiter_resolve` and `resolve_escalation_timeout`.
- **Only the platform fee is waived.** On an approved dispute the arbiter fee (`set_arbiter_fee`) is still deducted, now from the full gross share.
- **No rebate activity.** With a fee of `0`, `collect_platform_fee` never runs, so the company's fee-rebate balance (`set_fee_rebate_bps` / `redeem_company_rebate`) is neither drawn down nor credited for waived payouts.
- **It is not retroactive.** Fees already sent to the treasury before the waiver are not refunded.
- **It is permanent.** No function removes a waiver. To charge fees again you would need a new engagement.
- **It is idempotent.** Waiving an engagement that is already waived changes no state, but it emits the event again and refreshes the entry's TTL.
- **It is not blocked by the global pause.** The function only checks admin authority, so it works while the contract is paused. It works on an engagement in any status.

Storage: `DataKey::FeeWaived(engagement_id)` → `true`, persistent, TTL extended to `6_300_000` ledgers on each call.

Event: `("platform_fee_waived", engagement_id)` with data `(admin,)`.

```rust
// Admin waives the fee; later confirmations pay the recruiter the full gross share.
client.waive_platform_fee(&admin, &engagement_id);
assert!(client.is_fee_waived(&engagement_id));
```

### Per-company fee override (#539)

The admin can give one company a negotiated base rate that applies to every engagement it owns, on every payout path (`confirm_milestone`, `batch_confirm_milestones`, `force_confirm_milestone`, and every dispute resolution).

| Function                                            | Caller | Description                                                                          | Panics                                                    |
| --------------------------------------------------- | ------ | ------------------------------------------------------------------------------------ | --------------------------------------------------------- |
| `set_company_platform_fee(admin, company, bps)`     | Admin  | Set the company's base rate. Same 500 bps cap as `set_platform_fee`.                 | `ContractPaused`, `NoAdmin`, `unauthorized`, `FeeTooHigh` |
| `remove_company_platform_fee(admin, company)`       | Admin  | Remove the override; the company falls back to the token / tier / global resolution. | `ContractPaused`, `NoAdmin`, `unauthorized`               |
| `get_company_platform_fee(company)` → `Option<u32>` | Anyone | Return the override, if any.                                                         | —                                                         |

Base-rate precedence, highest first:

1. Engagement [fee waiver](#fee-waiver) — the fee is `0`.
2. Company override.
3. Per-token override (`set_token_platform_fee`) run through the fee tiers (live, or the [snapshot](#snapshot-mode-505)). As before, a matching tier replaces the token base.
4. Global `PlatformFee.bps` run through the fee tiers.

The company override also replaces a tier snapshot. The referral discount, the fee floor and the rebate still apply on top. The override follows the engagement's current `company`, so after `transfer_company` the new company's override applies.

Events: `("company_platform_fee_set",)` with `(company, bps)`; `("company_platform_fee_removed",)` with `company`.

### Multiple treasuries (#540)

By default every fee goes to `PlatformFee.treasury`. The admin can instead split fees across several weighted treasuries, for example an operations wallet, an insurance fund and a grants pool.

| Function                                       | Caller | Description                                                                                                                                                              | Panics                                                                                                                                                               |
| ---------------------------------------------- | ------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `set_fee_treasuries(admin, treasuries)`        | Admin  | Replace the list with `Vec<(Address, u32)>` of `(treasury, weight_bps)`. At most 10 entries, no zero weights, no duplicate addresses, weights summing to exactly 10 000. | `ContractPaused`, `NoAdmin`, `unauthorized`, `EmptyTreasuryList`, `TooManyTreasuries`, `InvalidTreasuryWeight`, `DuplicateTreasury`, `TreasuryWeightsMustSumTo10000` |
| `clear_fee_treasuries(admin)`                  | Admin  | Remove the list; fees go to `PlatformFee.treasury` again.                                                                                                                | `ContractPaused`, `NoAdmin`, `unauthorized`                                                                                                                          |
| `get_fee_treasuries()` → `Vec<(Address, u32)>` | Anyone | Return the list; empty when unset.                                                                                                                                       | —                                                                                                                                                                    |

The amount owed to the treasury (after any fee rebate credit from `set_fee_rebate_bps`) is split like this:

```text
share_i (i ≥ 1) = amount × weight_i ÷ 10_000        (rounded down)
share_0         = amount − Σ share_i                (the first treasury gets the dust)
```

So the shares always add up to the full fee. While a list is set, `PlatformFee.treasury` receives nothing unless it is in the list, and `get_platform_fee()` still returns it unchanged.

Events: one `("platform_fee_collected", engagement_id)` per treasury, in list order, with `(milestone_index, share, treasury)`. `share` is what that treasury received. With no list set, the single event still reports `(milestone_index, fee_amount, treasury)` as before. `set_fee_treasuries` emits `("fee_treasuries_set",)` with the list; `clear_fee_treasuries` emits `("fee_treasuries_cleared",)`.

### Platform fee floor (#478)

The admin can enforce a minimum absolute fee per payout, ensuring that even small or low-percentage fees meet a configured threshold. The floor raises the basis-point-derived fee amount without ever exceeding the payout itself.

| Function                                | Caller | Description                                                             | Panics                                                         |
| --------------------------------------- | ------ | ----------------------------------------------------------------------- | -------------------------------------------------------------- |
| `set_platform_fee_floor(admin, amount)` | Admin  | Set the minimum platform fee in raw token units (stroops). Must be ≥ 0. | `ContractPaused`, `NoAdmin`, `unauthorized`, `InvalidFeeFloor` |
| `get_platform_fee_floor()` → `i128`     | Anyone | Return the current floor; `0` when unset.                               | —                                                              |

Behaviour:

- **Applies after basis-point calculation.** The contract computes `fee = payment × bps ÷ 10_000`, then raises it to the floor: `actual_fee = max(fee, floor)`.
- **Never exceeds the payout.** The final fee is capped at `payment`, so `actual_fee = min(max(fee, floor), payment)`.
- **Waived engagements still pay zero.** The floor does not override a [fee waiver](#fee-waiver); waived engagements remain at `0` regardless of the floor setting.
- **Works with all fee variations.** The floor applies on top of company overrides, per-token overrides, fee tiers, tier snapshots, and referral discounts. It affects the absolute fee amount after the basis-point rate is resolved.
- **Single global floor.** The same floor applies to every engagement and every token. Per-token or per-engagement floors are not supported.

Typical use cases:

- Ensuring a minimum revenue per transaction to cover operational costs.
- Preventing dust fees on engagements with small `total_amount` or low-percentage milestones.

Storage: `DataKey2::PlatformFeeFloor` → `i128`, persistent.

Event: `("platform_fee_floor_set",)` with data `floor_amount`.

```rust
// Admin sets a floor of 5 million stroops (0.5 XLM for a 7-decimal token)
client.set_platform_fee_floor(&admin, &5_000_000);
assert_eq!(client.get_platform_fee_floor(), 5_000_000);

// A 1% fee on a 300 XLM payout would be 3 XLM, but the floor raises it to 5 XLM
// if 3 XLM < floor. The floor never lowers a fee that is already higher.
```

### Per-token platform fee override (#479)

The admin can configure a base platform-fee rate that applies to a specific token, replacing the global `PlatformFee.bps` for engagements using that token. This allows differentiated pricing across currencies without requiring per-company overrides.

| Function                                        | Caller | Description                                                                           | Panics                                                    |
| ----------------------------------------------- | ------ | ------------------------------------------------------------------------------------- | --------------------------------------------------------- |
| `set_token_platform_fee(admin, token, bps)`     | Admin  | Set the base fee for `token` in basis points. Same 500 bps cap as `set_platform_fee`. | `ContractPaused`, `NoAdmin`, `unauthorized`, `FeeTooHigh` |
| `remove_token_platform_fee(admin, token)`       | Admin  | Remove the override; the token falls back to the global rate and fee tiers.           | `ContractPaused`, `NoAdmin`, `unauthorized`               |
| `get_token_platform_fee(token)` → `Option<u32>` | Anyone | Return the override for `token`, if any.                                              | —                                                         |

Base-rate precedence (highest to lowest):

1. Engagement [fee waiver](#fee-waiver) — the fee is `0`.
2. [Per-company fee override](#per-company-fee-override-539) — bypasses everything below, including per-token overrides and fee tiers.
3. **Per-token override** — replaces the global `bps` and is then run through the [fee tiers](#fee-tiers-250) (live or [snapshotted](#snapshot-mode-505)) if configured. A matching tier adjusts the token's base `bps`.
4. Global `PlatformFee.bps` — run through the fee tiers (if set) or used directly.

After the base rate is resolved, the [referral discount](#referral-discount-251), [fee floor](#platform-fee-floor-478), and [fee rebate](#fee-rebate-475) still apply in that order.

Typical use cases:

- Charging a higher fee for volatile or less-liquid tokens to cover swap costs.
- Offering a promotional rate for a new token to encourage adoption.
- Differentiating fees between fiat-pegged stablecoins and native blockchain assets.

Storage: `DataKey2::TokenPlatformFee(token)` → `u32`, persistent.

Events: `("token_platform_fee_set",)` with `(token, bps)`; `("token_platform_fee_removed",)` with `token`.

```rust
// Admin sets a 2% fee for USDC, while the global rate remains 1%
let usdc = Address::from_string(&env, "USDC_CONTRACT_ADDRESS");
client.set_token_platform_fee(&admin, &usdc, &200);  // 200 bps = 2%
assert_eq!(client.get_token_platform_fee(&usdc), Some(200));

// Engagements using USDC now pay 2% unless overridden by a company-specific rate
// or a matching fee tier. Engagements using other tokens still pay the global 1%.

// Admin removes the override; USDC falls back to the global rate
client.remove_token_platform_fee(&admin, &usdc);
assert_eq!(client.get_token_platform_fee(&usdc), None);
```

### Scheduled Platform Fee Changes (#541)

A platform-fee change can be scheduled so that it takes effect only after a
delay. Parties funding an engagement can see the new rate before it is charged.
The delay is set in ledgers by the admin. It defaults to `0`, which keeps
`set_platform_fee` immediate.

| Function                                                  | Caller               | Purpose                                                                                                                                                                                             | Panics                                                    |
| --------------------------------------------------------- | -------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------- |
| `schedule_platform_fee(caller, bps, treasury)`            | Fee manager or admin | Store a pending change that applies at `effective_after_ledger = current ledger + delay`. Replaces any pending change. Not subject to the config-cosigner gate.                                      | `ContractPaused`, `NoAdmin`, `unauthorized`, `FeeTooHigh` |
| `apply_scheduled_fee()`                                   | Anyone               | Write the pending change to `PlatformFee` once the current ledger is at or after `effective_after_ledger`. No signer. Works while paused.                                                            | `NoScheduledFee`, `FeeChangeDelayNotElapsed`              |
| `cancel_scheduled_fee(caller)`                            | Fee manager or admin | Discard the pending change. The current fee stays in effect. Works while paused.                                                                                                                     | `NoAdmin`, `unauthorized`, `NoScheduledFee`               |
| `set_fee_change_delay(admin, ledgers)`                    | Admin                | Set the delay in ledgers. `0` keeps `set_platform_fee` immediate. Does not move the `effective_after_ledger` of a pending change. Works while paused.                                               | `NoAdmin`, `unauthorized`                                 |
| `get_scheduled_fee()` → `Option<(u32, Address, u32)>`     | Anyone               | Return `(bps, treasury, effective_after_ledger)` of the pending change, or `None`.                                                                                                                  | —                                                         |
| `get_fee_change_delay()` → `u32`                          | Anyone               | Return the delay in ledgers (`0` by default).                                                                                                                                                       | —                                                         |

#### Timelock and who applies it

- **While the delay is non-zero, `set_platform_fee` schedules.** It returns
  successfully, but the fee does not change until `apply_scheduled_fee` runs.
  Read `get_scheduled_fee` to see what is pending. If `set_platform_fee` is
  also a sensitive function, the config cosigner must still approve it first
  (see [Per-Function Pause and Sensitive Functions](#per-function-pause-and-sensitive-functions)).
  A co-signed change is scheduled the same way.
- **The deadline is fixed when the change is scheduled.** `effective_after_ledger`
  is the ledger at scheduling plus the delay at that moment. Changing the delay
  later does not move it. Scheduling again overwrites the pending change and
  restarts the countdown.
- **Anyone may apply it.** `apply_scheduled_fee` takes no signer and succeeds
  once the ledger has reached `effective_after_ledger`, like `execute_upgrade`.
  A keeper or either party can run it. It is not blocked by the global pause.
- **An immediate set does not clear a pending change.** With delay `0`,
  `set_platform_fee` applies at once but leaves any pending change in place. A
  later `apply_scheduled_fee` would then overwrite that fee. To make the
  immediate change final, call `cancel_scheduled_fee` first.
- **Cancelling keeps the current fee.** `cancel_scheduled_fee` only removes the
  pending change.

Events:

- `("fee_change_scheduled",)` with `(bps, treasury, effective_after_ledger)`.
- `("fee_change_applied",)` with `(bps, treasury)`, followed by `("platform_fee_set",)`.
- `("fee_change_cancelled",)` with `(bps, treasury)`.
- `("fee_change_delay_set",)` with `ledgers`.

#### Which engagements use the old or new fee

- **Live engagements use the fee in force at each payout.** The fee is not
  locked when an engagement is funded. Payouts made before `apply_scheduled_fee`
  use the old fee. Payouts made after it use the new fee, including on
  engagements that were already funded.
- **Snapshot engagements keep their creation-time rate.** An engagement created
  with `snapshot_fee_tier = true` keeps the rate it resolved at creation, so a
  scheduled global change does not reach it. A company override still replaces
  the snapshot (see [Per-company fee override](#per-company-fee-override-539)).

#### Interaction with tiers and overrides

- **Only the base rate changes.** A scheduled change replaces the global
  `PlatformFee.bps` and nothing else. It does not change tiers, per-token
  overrides or per-company overrides. An engagement in a token with a
  per-token override, or whose company has an override, is not affected by a
  scheduled global change.
- **Tiers are not re-checked.** `set_fee_tiers` enforces that each tier `bps` is
  at most the base fee, but `apply_scheduled_fee` does not re-check tiers
  against the new base. A tier can therefore end up above the base, and the
  tier rate is used as is. The 500 bps cap is checked only when the change is
  scheduled.
- **Waivers and discounts still apply.** A [fee waiver](#fee-waiver) still
  zeroes the fee. The [referral discount](#referral-discount), the
  [fee floor](#platform-fee-floor-478) and the fee rebate (`set_fee_rebate_bps`)
  still apply on top of the resolved rate.

```rust
client.set_fee_change_delay(&admin, &17_280);             // about 1 day of ledgers
client.schedule_platform_fee(&admin, &150, &treasury);
let (_bps, _treasury, effective_after) = client.get_scheduled_fee().unwrap();

// Once env.ledger().sequence() >= effective_after, anyone may apply it:
client.apply_scheduled_fee();
assert_eq!(client.get_platform_fee(), (150, treasury));
```

### `DataKey`

Contract storage is keyed by three `#[contracttype]` enums, all defined in
`contracts/hiresettle/src/enums.rs`. Soroban caps a contract-type union at 50
variants, so `DataKey` holds the original keys, admin-tunable scalars are
nested under `DataKey::Config(ConfigKey)`, and newer features use `DataKey2`.

"Instance" keys live in the contract instance entry and share its TTL.
"Persistent" keys are separate ledger entries, each with its own TTL.

#### `DataKey` (43 variants)

| Variant                                                 | Storage                | Holds                                                                                       |
| ------------------------------------------------------- | ---------------------- | ------------------------------------------------------------------------------------------- |
| `Engagement(engagement_id)`                             | Persistent             | Full `Engagement` record                                                                    |
| `Admin`                                                 | Instance               | Current admin address                                                                       |
| `PendingArbiter(engagement_id)`                         | Persistent             | Pending arbiter succession nomination                                                       |
| `PlatformFee`                                           | Persistent             | Base platform fee: bps and treasury                                                         |
| `Paused`                                                | Persistent             | Global pause flag                                                                           |
| `PendingAdmin`                                          | Persistent             | Nominated admin successor                                                                   |
| `ProposedRecruiterTransfer(engagement_id)`              | Persistent             | Proposed new recruiter awaiting company acceptance (#44)                                    |
| `LastProofAt(engagement_id, milestone_index)`           | Persistent             | Ledger of the last proof submission, for the resubmission cooldown                          |
| `ArbiterVotes(engagement_id, milestone_index)`          | Persistent             | Running arbiter vote tally for a dispute                                                    |
| `EngagementCount`                                       | Instance               | Total engagements ever created (#34)                                                        |
| `CompanyEngagements(company)`                           | Persistent             | Company's engagement IDs, in creation order (#35)                                           |
| `RecruiterEngagements(recruiter)`                       | Persistent             | Recruiter's engagement IDs, in creation order (#36)                                         |
| `AllowedTokens`                                         | Persistent             | Token allowlist (#26)                                                                       |
| `AllowlistEnabled`                                      | Persistent             | Whether the token allowlist is enforced (#26)                                               |
| `DisputeReason(engagement_id, milestone_index)`         | Persistent             | Dispute reason string (#50)                                                                 |
| `ReplacementReason(engagement_id, replacement_index)`   | Persistent             | Reason code for a replacement request, indexed from 0 (#51)                                 |
| `ReplacementCount(engagement_id)`                       | Persistent             | Replacements requested so far; the next `replacement_index` (#51)                           |
| `Version`                                               | Persistent             | Contract version label (#16)                                                                |
| `PendingUpgrade`                                        | Instance               | Pending WASM upgrade proposal (#69)                                                         |
| `AdminRenounced`                                        | Instance               | Set once the admin role has been permanently renounced (#59)                                |
| `CompanyActiveCount(company)`                           | Persistent             | Company's currently active (non-terminal) engagements                                       |
| `CompanyCosigner(company)`                              | Persistent             | Cosigner allowed to act for the company (#254)                                              |
| `RecruiterCosigner(recruiter)`                          | Persistent             | Cosigner allowed to act for the recruiter (#257)                                            |
| `FeeTiers`                                              | Persistent             | `Vec<FeeTier>` size-based fee brackets (#250)                                               |
| `SuperArbiter`                                          | Instance               | Super-arbiter address for escalated disputes (#246)                                         |
| `DisputeRaisedAt(engagement_id, milestone_index)`       | Persistent             | Ledger the dispute was raised, for the dispute window (#246)                                |
| `EscalatedDispute(engagement_id, milestone_index)`      | Persistent             | Whether the dispute was escalated to the super-arbiter (#246)                               |
| `TagEngagements(tag)`                                   | Persistent             | Engagement IDs carrying a tag (#248, #249)                                                  |
| `DueSoonNotified(engagement_id, milestone_index)`       | —                      | Declared for the once-only `milestone_due_soon` event (#241); not currently read or written |
| `EngagementPaused(engagement_id)`                       | Persistent             | Per-engagement quarantine flag, independent of `Paused` (#239)                              |
| `EngagementPauseReason(engagement_id)`                  | Persistent             | Last reason given to `pause_engagement`; kept after unpause (#327)                          |
| `AllEngagements`                                        | Persistent             | Every engagement ID ever created; backs `get_engagement_ids_by_status` (#237)               |
| `Referrers`                                             | Persistent             | Recognised referrer addresses (#251)                                                        |
| `Config(ConfigKey)`                                     | Instance or persistent | One admin-tunable scalar; see [`ConfigKey`](#configkey-20-variants)                         |
| `EscalatedAt(engagement_id, milestone_index)`           | Persistent             | Ledger of escalation, for the super-arbiter response deadline (#318)                        |
| `SuperArbiterResolutionCount`                           | Instance               | Disputes concluded through super-arbiter escalation (#317)                                  |
| `FeeWaived(engagement_id)`                              | Persistent             | Platform fee waived for this engagement (#335)                                              |
| `MilestonePendingSince(engagement_id, milestone_index)` | Persistent             | Ledger a placement milestone last re-entered `Pending`; absent means since creation (#465)  |
| `NoShowForfeited(engagement_id)`                        | Persistent             | Shares forfeited by `trigger_no_show` and not yet refunded (#465)                           |
| `StreamedPayout(engagement_id, milestone_index)`        | Persistent             | Vesting record for a streamed milestone payout (#466)                                       |
| `ArbiterPool`                                           | Persistent             | Admin-curated pool for random arbiter panels (#467)                                         |
| `ArbiterStats(arbiter)`                                 | Persistent             | Arbiter dispute-response and vote-accuracy history (#468, #772)                             |
| `EscalatedMajority(engagement_id, milestone_index)`     | Persistent             | Panel majority side at escalation, used to score escalated votes (#772)                     |
| `Ext(ExtKey)`                                           | —                      | Reserved nested key space; `ExtKey` is declared but not currently used                      |

#### `ConfigKey` (20 variants)

Each variant is stored as `DataKey::Config(ConfigKey::…)`.

| Variant                      | Storage    | Holds                                                                                               |
| ---------------------------- | ---------- | --------------------------------------------------------------------------------------------------- |
| `ProofCooldown`              | Instance   | Ledgers between proof resubmissions (default 2 880)                                                 |
| `LedgersPerDay`              | Instance   | Ledgers-per-day constant (#41)                                                                      |
| `ConfirmWindow`              | Instance   | Confirm window in ledgers (default 86 400)                                                          |
| `DisputeWindow`              | Instance   | Dispute window in ledgers (default 51 840)                                                          |
| `MinEngagementAmount`        | Persistent | Minimum engagement amount in raw token units (#17)                                                  |
| `UpgradeLockDuration`        | Instance   | Upgrade time-lock in ledgers (default 17 280, #69)                                                  |
| `MaxProofHashLength`         | Instance   | Max proof hash length in characters (default 200, #68)                                              |
| `ArbiterFee`                 | Instance   | Arbiter fee in bps, max 200 (#52)                                                                   |
| `MaxActivePerCompany`        | Instance   | Max simultaneous active engagements per company (default 50)                                        |
| `MaxReplacements`            | Instance   | Max replacements per engagement (default 3, #31)                                                    |
| `ReferralDiscountBps`        | Persistent | Referral discount in bps (#251)                                                                     |
| `SuperArbiterResponseWindow` | Instance   | Super-arbiter deadline before auto-resolving for the recruiter (#318)                               |
| `TokenMinAmounts`            | Persistent | `Map<Address, i128>` of per-token minimum amounts (#366)                                            |
| `NoShowDeadline`             | Instance   | Recruiter no-show deadline in ledgers; `0` disables it (#465)                                       |
| `SwapAdapter`                | Instance   | Trusted swap adapter for payout-token conversion (#458)                                             |
| `ProofCooldownDiscount`      | Instance   | Rating-based proof cooldown discount curve (#470)                                                   |
| `BondForfeitBps`             | Instance   | Share of a recruiter bond forfeited on unresolved rejections (default 10 000, #459)                 |
| `AmendmentTTL`               | Instance   | Amendment proposal TTL in ledgers (default 17 280)                                                  |
| `FeeRebateBps`               | Persistent | Share of each platform fee credited as a company rebate (#475)                                      |
| `EmergencyVoteWindow`        | Persistent | Emergency pause vote window in ledgers (#474)                                                       |
| `ArbiterVoteDeadline`        | Instance   | Ledgers after a dispute is raised before non-voting arbiters can be recused; `0` disables it (#560) |

#### `DataKey2` (25 variants)

All `DataKey2` entries are persistent.

| Variant                                                | Holds                                                                                                                           |
| ------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------- |
| `ArbiterSplitVotes(engagement_id, milestone_index)`    | Split-vote tally for a dispute (#462)                                                                                           |
| `SplitVotingEnabled(engagement_id)`                    | Whether split voting is on (#462)                                                                                               |
| `SplitWithheld(engagement_id)`                         | Share withheld by split-vote resolutions, pending refund (#462)                                                                 |
| `ArbiterVoteDelegate(engagement_id, arbiter)`          | Vote delegate for an arbiter slot (#463)                                                                                        |
| `RecruiterPayoutToken(recruiter)`                      | Recruiter's preferred payout token (#458)                                                                                       |
| `DisputeWindowProposal(engagement_id)`                 | Pending dispute-window override proposal (#469)                                                                                 |
| `DisputeWindowOverride(engagement_id)`                 | Accepted dispute-window override in ledgers (#469)                                                                              |
| `EngagementRated(engagement_id)`                       | Set once the company has rated the recruiter (#470)                                                                             |
| `RecruiterRating(recruiter)`                           | Aggregated star ratings (#470)                                                                                                  |
| `RecruiterBond(engagement_id)`                         | Recruiter collateral bond (#459)                                                                                                |
| `Bundle(bundle_id)`                                    | Shared arbiter panel for a bundle (#464)                                                                                        |
| `BundleEngagements(bundle_id)`                         | Engagement IDs in a bundle, in creation order (#464)                                                                            |
| `RecruiterVerified(recruiter)`                         | Admin-set verification badge; absent means `false` (#476)                                                                       |
| `SplitAmendmentProposal(engagement_id)`                | Pending co-recruiter split amendment (#471)                                                                                     |
| `SplitAmendmentLog(engagement_id)`                     | Accepted co-recruiter split amendments (#471)                                                                                   |
| `RecusedArbiters(engagement_id, milestone_index)`      | Arbiters who recused from a dispute (#477)                                                                                      |
| `CompanyBalance(company, token)`                       | Pooled escrow balance (#472)                                                                                                    |
| `PoolFunded(engagement_id)`                            | Whether the engagement was funded from the pool (#472)                                                                          |
| `ConfigCosigner`                                       | Second signer for sensitive admin setters (#473)                                                                                |
| `SensitiveFunctions`                                   | Setter function IDs that need the config cosigner (#473)                                                                        |
| `PendingConfigChange(change_id)`                       | Pending cosigner-gated config change (#473)                                                                                     |
| `NextConfigChangeId`                                   | Counter for pending config change IDs (#473)                                                                                    |
| `EmergencySigners`                                     | Emergency M-of-N signer set and threshold (#474)                                                                                |
| `EmergencyVotes(engagement_id)`                        | Emergency pause vote tally; empty string means a global pause (#474)                                                            |
| `CompanyRebate(company, token)`                        | Redeemable fee rebate balance (#475)                                                                                            |
| `ReplacementRecord(engagement_id, replacement_index)`  | Who requested a replacement and at which ledger (#501)                                                                          |
| `DisputeHistory(engagement_id)`                        | Every dispute raised, kept after resolution; last 50 (#501)                                                                     |
| `StatusHistory(engagement_id)`                         | Every engagement status transition; last 50 (#501)                                                                              |
| `FeeTierSnapshot(engagement_id)`                       | Fee bps frozen at creation for `snapshot_fee_tier` engagements (#505)                                                           |
| `CoRecruiterBond(engagement_id)`                       | Co-recruiter collateral bond (#506)                                                                                             |
| `RecruiterClaimable(recipient, token)`                 | Payouts credited by `pull_payouts` engagements, not yet claimed (#547)                                                          |
| `PullPayouts(engagement_id)`                           | Whether the engagement credits payouts instead of pushing them (#547)                                                           |
| `FeeTreasuries`                                        | Weighted fee treasuries `Vec<(Address, u32)>` (#540)                                                                            |
| `CompanyPlatformFee(company)`                          | Per-company base platform-fee override (#539)                                                                                   |
| `VoteDeadlineEnforced(engagement_id, milestone_index)` | Set when `enforce_vote_deadline` left a dispute undecided, so it can be escalated without waiting out the dispute window (#560) |

---

## Amendments

Either the company or the recruiter may propose a change to a milestone's `payment_percent`. Amendments are scoped to a single milestone per proposal and require explicit acceptance from the counterparty before taking effect.

### Propose → Accept / Reject Flow

1. **Propose** — `propose_amendment(proposer, engagement_id, milestone_index, new_payment_percent)`
   - Caller must be the engagement's `company` or `recruiter`; must sign the transaction.
   - `new_payment_percent` is validated to be within 0–100 (inclusive).
   - A new proposal overwrites any existing pending proposal for the same milestone (only one pending per milestone at a time).
   - Emits an `amendment_proposed` event.
   - The pending state is stored as an [`AmendmentProposal`](#amendmentproposal) struct under `DataKey::AmendmentProposal(engagement_id, milestone_index)`.

2. **Accept** — `accept_amendment(acceptor, engagement_id, milestone_index)`
   - Caller must be the _other_ party (the one who did **not** propose). A proposer cannot accept their own proposal.
   - The milestone's `payment_percent` is updated to the proposed value immediately.
   - An [`AmendmentEntry`](#amendmententry) is appended to the milestone's amendment log (see below) recording the old/new percentages, the proposer, and the acceptance ledger.
   - The pending proposal is cleared from storage.
   - Emits an `amendment_accepted` event.

3. **Reject** — `reject_amendment(rejector, engagement_id, milestone_index)`
   - Caller must be the _other_ party (the one who did **not** propose). A proposer cannot reject their own proposal.
   - The pending proposal is cleared from storage without any change to the milestone.
   - Emits an `amendment_rejected` event with reason `declined`.

### TTL and Expiry

The contract exposes several admin-configurable time-based constants (TTLs, windows, and durations). The table below lists every such constant, its default value, and the setter/getter pair used to manage it. All values are denominated in **ledgers** (≈ 5 s each) unless otherwise noted.

| Constant                        | Default (ledgers) | Approx. Duration | Setter                                           | Getter                                         |
| ------------------------------- | ----------------- | ---------------- | ------------------------------------------------ | ---------------------------------------------- |
| `storage_ttl_extend_to`         | 1,036,800         | ~60 days         | `set_storage_ttl_extend_to(admin, ledgers)`      | `get_storage_ttl_extend_to()`                  |
| `confirm_window`                | 86,400            | ~5 days          | `set_confirm_window(admin, ledgers)`             | `get_confirm_window()`                         |
| `dispute_window`                | 51,840            | ~3 days          | `set_dispute_window(admin, ledgers)`             | `get_dispute_window()`                         |
| `amendment_ttl`                 | 17,280            | ~1 day           | `set_amendment_ttl(admin, ledgers)`              | `get_amendment_ttl()`                          |
| `extension_ttl`                 | 17,280            | ~1 day           | `set_extension_ttl(admin, ledgers)`              | `get_extension_ttl()`                          |
| `upgrade_lock_duration`         | 17,280            | ~1 day           | `set_upgrade_lock_duration(admin, ledgers)`      | `get_upgrade_lock_duration()`                  |
| `inactivity_timeout`            | 1,036,800         | ~60 days         | `set_inactivity_timeout_ledgers(admin, ledgers)` | `get_inactivity_timeout_ledgers()`             |
| `due_soon_window`               | 17,280            | ~1 day           | `set_due_soon_window(admin, ledgers)`            | `get_due_soon_window()`                        |
| `proof_cooldown`                | 2,880             | ~4 hours         | `set_proof_cooldown(admin, ledgers)`             | `get_config_snapshot().proof_cooldown_ledgers` |
| `super_arbiter_response_window` | 51,840            | ~3 days          | `set_super_arbiter_deadline(admin, ledgers)`     | `get_super_arbiter_deadline()`                 |
| `ledgers_per_day`               | 17,280            | 1 day            | `set_ledgers_per_day(admin, value)`              | `get_ledgers_per_day()`                        |

> **Tip:** `get_config_snapshot()` returns **all** of the above values in a single read-only call, so off-chain indexers do not need ~11 separate round-trips to reconstruct the current configuration.

Every proposal carries an expiry ledger computed as `proposed_at_ledger + amendment_ttl` (see [`AmendmentProposal.expires_at_ledger`](#amendmentproposal)).

- The default TTL is **17,280 ledgers** (≈ 1 day at 5 s/ledger).
- Admin can change the default globally via `set_amendment_ttl(ledgers)`; the current value is queried with `get_amendment_ttl()`.
- If the current ledger exceeds `expires_at_ledger`, the proposal is considered _expired_:
  - Calling `accept_amendment` on an expired proposal clears it, emits an `amendment_rejected` event with reason `expired`, and panics with `amendment_expired`.
  - `get_pending_amendment` automatically treats expired proposals as non-existent and returns `None`.
- Expired proposals do **not** auto-clean from storage on ledger tick; they are lazily cleared on the next `accept_amendment`, `reject_amendment`, or overwritten by the next `propose_amendment` for the same milestone.

### Withdrawing a Proposal

`accept_amendment` and `reject_amendment` are restricted to the counterparty.
The original proposer can instead clear their own pending proposal immediately:

```rust
withdraw_amendment_proposal(proposer, engagement_id, milestone_index)
```

The function applies these checks in order:

1. `proposer` must authorize the transaction.
2. A proposal must exist for the specified `engagement_id` and
   `milestone_index`; otherwise it panics with `no pending amendment proposal`.
3. `proposer` must match the proposal's recorded proposer; otherwise it panics
   with `unauthorized`.

It does not perform a separate engagement lookup, so merely being the
engagement's company or recruiter is not sufficient. On success, the proposal
is removed and an `amendment_withdrawn` event is emitted with
`(milestone_index, proposer, new_payment_percent)`. The milestone's amendment
log is unchanged because the proposal was never applied. An
expired-but-uncleared proposal can also be withdrawn to remove its stored entry.
After withdrawal, `get_pending_amendment` returns `None` and a fresh proposal can
be made for the same milestone.

### What an Amendment Can Change

Only one field is mutable via the amendment system:

| Field                       | Type  | Description                                                                                 |
| --------------------------- | ----- | ------------------------------------------------------------------------------------------- |
| `milestone.payment_percent` | `u32` | Percentage of `total_amount` released when the milestone confirms. Must be 0–100 inclusive. |

An amendment does **not** change the total escrow, milestone status, proof hash, retention time-gates, arbiter configuration, or any other engagement field. Percentage-sum validation across all milestones is not re-enforced at amendment time; integrators are expected to ensure the combined set across all milestones still sums to 100 after applying accepted amendments.

### Amendment History (Log)

Each time an amendment is accepted, an [`AmendmentEntry`](#amendmententry) is appended to the per-milestone log:

- Accessible via `get_amendment_log(engagement_id, milestone_index)` which returns entries in chronological order (oldest first).
- The log is **FIFO-capped at 20 entries per milestone** — once the cap is reached, the oldest entry is evicted on the next accepted amendment.
- The pending proposal itself is not part of the log until it is accepted; use `get_pending_amendment` to inspect a live proposal.

---

### Amendment Re-proposal Cooldown

The admin can require a wait before a proposer may re-propose an amendment after their own proposal was rejected (issue #496). This cooldown applies to **co-recruiter split amendments** (`propose_split_amendment` / `reject_split_amendment`). Rejecting a milestone amendment with `reject_amendment` does not start a cooldown.

- `set_amendment_reprop_cooldown(admin, ledgers)` (Admin) sets the cooldown in ledgers. Default `0` means no cooldown. Emits `amendment_reprop_cooldown_set` with `ledgers`.
- `get_amendment_reprop_cooldown()` → `u32` (anyone) returns the current value.
- **When it is measured from:** `reject_split_amendment` records the ledger at which the rejection happened, keyed by engagement and proposer. The proposer may call `propose_split_amendment` again only once `rejected_at_ledger + cooldown` has been reached. Earlier attempts panic with `AmendmentCooldownActive`.
- Example: with a cooldown of `1_000`, a rejection at ledger `5_000` allows re-proposal from ledger `6_000`.
- **Scope:** only the rejected proposer is blocked, on that engagement. The counterparty and other engagements are not affected. Expired proposals do not record a rejection.
- The cooldown is read when the new proposal is made. Raising it later also applies to rejections recorded earlier.

## Contract Upgrades

The admin replaces the contract WASM in a time-locked, two-step flow. The admin can cancel a pending proposal before it is executed.

1. **Propose** — `propose_upgrade(admin, new_wasm_hash, audit_report_hash)` (Admin; `audit_report_hash` is `Option<String>`).
   - Sets `execute_after_ledger = current ledger + upgrade_lock_duration` (default 17,280 ledgers, about one day; see `set_upgrade_lock_duration`).
   - A new proposal replaces any pending one and clears its emergency-signer veto votes.
   - Emits `upgrade_proposed` with `(new_wasm_hash, execute_after_ledger, audit_report_hash)`.
2. **Execute** — `execute_upgrade()` is permissionless once the ledger reaches `execute_after_ledger`. Panics with `no pending upgrade` or `UpgradeLockNotElapsed`.

### Cancelling a Pending Upgrade

`cancel_upgrade(admin)` (Admin) drops the pending proposal and its veto votes before it is executed.

- Requires the current admin to authorise the call. Panics with `NoAdmin` if the admin has renounced, `unauthorized` for any other caller, and `no pending upgrade` if nothing is pending.
- There is no time check, so it works before or after `execute_after_ledger`, as long as the proposal has not been executed or vetoed.
- Not blocked by pause.
- Emits `upgrade_cancelled` with `(new_wasm_hash, audit_report_hash)` of the cancelled proposal. Use `get_pending_upgrade()` to confirm what is pending before cancelling.

## Milestone Extension Requests

A retention milestone unlocks automatically once `valid_after_ledger` passes. A **milestone extension request** lets the recruiter ask the company for more time before that deadline arrives, without touching `payment_percent` the way an [amendment](#amendments) does.

### Extension Propose → Accept / Reject Flow

1. **Propose** — `propose_milestone_extension(recruiter, engagement_id, milestone_index, additional_ledgers)`
   - Caller must be the engagement's `recruiter` (or its registered [cosigner](#cosigners)); must sign the transaction. Unlike amendments, this is **one-directional** — only the recruiter may propose.
   - The engagement must be `Active`, and the target milestone must be a `Retention` milestone currently `Locked`. Placement milestones, and milestones that have progressed past `Locked`, cannot be extended.
   - `additional_ledgers` must be greater than zero.
   - Panics with `MilestoneExtensionLimitReached` once the milestone has already been granted the admin-configured maximum number of extensions (default 3, via `get_max_milestone_extensions()`).
   - A new proposal overwrites any existing pending proposal for the same milestone (only one pending per milestone at a time).
   - Emits a `milestone_extension_proposed` event.
   - The pending state is stored as a `MilestoneExtensionProposal` struct under `DataKey::MilestoneExtensionProposal(engagement_id, milestone_index)`.

2. **Accept** — `accept_milestone_extension(company, engagement_id, milestone_index)`
   - Caller must be the engagement's `company` (or its cosigner).
   - `additional_ledgers` is added to the milestone's `valid_after_ledger` immediately, pushing its unlock deadline further out.
   - Clears any `milestone_due_soon` notification flag for the milestone, since the deadline it referred to has moved — the new deadline can be announced again in its own right.
   - Increments the per-milestone granted-extension count used by the cap above and by `get_milestone_extension_count`.
   - Emits a `milestone_extension_accepted` event.

3. **Reject** — `reject_milestone_extension(company, engagement_id, milestone_index)`
   - Caller must be the engagement's `company` (or its cosigner).
   - The pending proposal is cleared from storage without any change to the milestone.
   - Emits a `milestone_extension_rejected` event with reason `declined`.

Use `get_pending_milestone_extension(engagement_id, milestone_index)` → `Option<MilestoneExtensionProposal>` to inspect a live proposal — mirrors `get_pending_amendment`.

### Extension TTL and Expiry

Each proposal carries an expiry ledger computed as `proposed_at_ledger + extension_ttl` (see the `extension_ttl` row in the [Amendments TTL table](#ttl-and-expiry) — default **17,280 ledgers**, ≈ 1 day).

- Admin can change the default globally via `set_extension_ttl(admin, ledgers)`; the current value is queried with `get_extension_ttl()`.
- If the current ledger exceeds `expires_at_ledger`, the proposal is considered _expired_:
  - Calling `accept_milestone_extension` on an expired proposal clears it, emits a `milestone_extension_rejected` event with reason `expired`, and panics with `milestone_extension_expired`.
  - `get_pending_milestone_extension` automatically treats expired proposals as non-existent and returns `None`.
- Expired proposals are lazily cleared — either by a later `accept_milestone_extension` call on them, or overwritten by the next `propose_milestone_extension` for the same milestone.

### How This Differs From a Milestone Amendment

|                     | Amendment                                    | Milestone Extension                                                         |
| ------------------- | -------------------------------------------- | --------------------------------------------------------------------------- |
| Changes             | `payment_percent`                            | `valid_after_ledger` (unlock deadline)                                      |
| Applies to          | Any milestone                                | `Retention` milestones only, while `Locked`                                 |
| Who may propose     | Company **or** recruiter                     | Recruiter only                                                              |
| Who accepts/rejects | The other party                              | Company only                                                                |
| Repeat limit        | None (20-entry history log, no proposal cap) | Capped at `get_max_milestone_extensions()` grants per milestone (default 3) |
| TTL constant        | `amendment_ttl`                              | `extension_ttl`                                                             |

---

## Engagement Timeline

`get_engagement_timeline(engagement_id, page, page_size)` returns one page of everything that happened on an engagement, oldest first, as `TimelineEntry { kind, milestone_index, actor, ledger, source_index }` (#501). It is merged at read time from the per-kind histories, so it always agrees with them:

| `kind`         | Source                                                          | `milestone_index`  | `actor`                                 |
| -------------- | --------------------------------------------------------------- | ------------------ | --------------------------------------- |
| `Amendment`    | `get_split_amendment_log`                                       | `None`             | Proposer                                |
| `Replacement`  | `get_replacement_record` / `get_replacement_reason`             | `None`             | Company                                 |
| `Extension`    | Reserved; milestone extensions are not recorded in this version | —                  | —                                       |
| `Dispute`      | `get_dispute_history`                                           | Disputed milestone | Company or its co-signer                |
| `StatusChange` | `get_status_history`                                            | `None`             | Caller; `None` for permissionless calls |

Entries are sorted by ledger. Entries on the same ledger follow the `kind` order above; for example, a replacement comes before the status change it causes. `source_index` is the entry's position in its source, or the `replacement_index` for replacements. Paging follows the other list queries: `page` is 0-indexed, and a `page_size` of 0, a page past the end, or an engagement with no history returns an empty vec.

The dispute, status and split-amendment histories keep their most recent entries only (50, 50 and 20), and replacements requested before replacement records existed have no ledger, so neither appears in the timeline.

---

## Collateral Bonds

### Recruiter bond (#459)

`EngagementConfig::recruiter_bond_amount` escrows a bond from the recruiter at creation. When the engagement reaches `Completed`, `Cancelled` or `Expired`, the bond is settled once. If some milestone had a dispute resolve against its proof and was never confirmed or resolved afterwards, `get_bond_forfeit_bps` of the bond (default 100 %) goes to the company. Otherwise the whole bond returns to the recruiter. Query it with `get_recruiter_bond`.

### Co-recruiter bond (#506)

`EngagementConfig::co_recruiter_bond_amount` escrows a separate bond from the `co_recruiter` at creation. It is ignored when there is no co-recruiter. It uses the same trigger as the recruiter bond, tracked on its own record, and is settled independently. The co-recruiter shares in payouts, so it shares the liability in proportion to its payout share:

```text
co_forfeit = co_bond × bond_forfeit_bps × (10_000 − recruiter_split_bps) ÷ 10_000²
```

`recruiter_split_bps` is read at settlement. The rest returns to the co-recruiter, and the recruiter bond's own forfeiture does not change. Query it with `get_co_recruiter_bond(engagement_id)` → `Option<(amount, forfeited)>`.

---

## Pooled Company Escrow Balances (#472)

By default, `create_engagement` moves tokens with a fresh transfer from the company every time: fund the escrow, create the engagement, repeat for the next one. A company that runs many engagements in the same token can instead pre-fund a per-token balance once and draw new engagements from it without a transfer on each creation.

| Function                                           | Caller  | Description                                                                                                                 |
| --------------------------------------------------- | ------- | ---------------------------------------------------------------------------------------------------------------------------- |
| `deposit_company_balance(company, token, amount)`  | Company | Transfer `amount` of `token` from the company into its pooled balance. `amount` must be positive.                          |
| `withdraw_company_balance(company, token, amount)` | Company | Transfer `amount` back out of the pooled balance to the company. Panics `InsufficientCompanyBalance` if the pool is short. |
| `get_company_balance(company, token)` → `i128`     | Anyone  | The company's current pooled balance for `token`.                                                                          |

Setting `EngagementConfig::fund_from_pool = true` makes `create_engagement` (and `create_engagement_random_panel`) debit `total_amount` from the company's pooled balance instead of transferring fresh tokens, and marks the engagement as pool-funded. From then on, every movement of unreleased escrow back to the company for that engagement — a counter-offer's amount decrease, an amendment, a cancellation, an expiry, or a withdrawn offer — credits the pool instead of transferring tokens out, and a counter-offer's amount increase debits the pool instead of pulling a fresh transfer in. A non-pool-funded engagement always uses direct transfers on both sides, exactly as before this feature existed.

Because pool funds sit in the contract's balance before they back any engagement, they are tracked separately from escrow: `get_token_pooled_balance(token)` (issue #578) reports the running total pooled across all companies for `token`, one of the six buckets covered in [Book-keeping Invariants](#book-keeping-invariants-and-stray-tokens-671-672). Pool balances are not part of any engagement's escrow and are excluded from `get_token_tvl`.

Panics: `amount must be greater than zero` (deposit/withdraw of a non-positive amount); `InsufficientCompanyBalance` (withdrawal, or any pool debit — including `create_engagement` with `fund_from_pool = true`, or a counter-offer increase — that exceeds the current pooled balance; the pool and escrow are left unchanged).

Events: `("company_balance_deposited", company)` with `(token, amount)`; `("company_balance_withdrawn", company)` with `(token, amount)`.

---

## Pull Payouts (#547)

By default every payout is pushed to the recruiter and co-recruiter inside the confirming transaction. If a recipient cannot receive the token, for example because it has no trustline or its balance is frozen, the whole confirmation reverts and the company cannot confirm.

Setting `EngagementConfig::pull_payouts = true` at creation switches the engagement to a claim model. Every amount that would be transferred to the recruiter side is instead credited to `RecruiterClaimable(recipient, token)`. That covers milestone payouts on every confirmation and dispute path, streamed-payout claims and bond refunds. A confirmation then never fails because of the recipient's account.

| Function                                          | Caller                                | Description                                                                                                                                                                                                                                                                    |
| ------------------------------------------------- | ------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `claim_payouts(recruiter, token)` → `i128`        | Recruiter or co-recruiter (must sign) | Transfer everything credited in `token` across all engagements, and return the amount. Returns `0` without transferring when nothing is owed. Fails with `ContractPaused` while paused. If the account still cannot receive, the claim reverts and the balance stays credited. |
| `get_claimable_payout(recruiter, token)` → `i128` | Anyone                                | Amount credited and not yet claimed.                                                                                                                                                                                                                                           |
| `is_pull_payouts_enabled(engagement_id)` → `bool` | Anyone                                | Whether the engagement credits instead of pushing.                                                                                                                                                                                                                             |

Notes:

- Credits are in the engagement's escrow token. The [payout token preference](#which-write-function-do-i-call) (`set_recruiter_payout_token`) is not applied to credited amounts.
- Fees, arbiter fees and refunds to the company are still transferred immediately.
- The flag is set once at creation and stored under `DataKey2::PullPayouts(engagement_id)`. It does not change the `Engagement` record.

Events: `("payout_credited", recipient)` with `(engagement_id, token, amount)`; `("payouts_claimed", recruiter)` with `(token, amount)`.

## Recruiter Payout Tokens and the Swap Adapter (#458)

A recruiter can ask for their net milestone payouts to be delivered in a token other than the engagement's escrow token. The preference is stored per recruiter address and applies across all of their engagements. It only takes effect when the admin has registered a swap adapter. Without an adapter the preference is stored and ignored, and every payout is paid in the escrow token.

| Function                                               | Caller                       | Description                                                                                                                                                                                  |
| ------------------------------------------------------ | ---------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `set_recruiter_payout_token(recruiter, token)`         | Recruiter (must sign)        | Store the preferred payout token, replacing any previous one. The token is not checked against the allowlist. Emits `payout_token_set`.                                                     |
| `clear_recruiter_payout_token(recruiter)`              | Recruiter (must sign)        | Remove the preference and reset the slippage tolerance to the default (`DEFAULT_MAX_SLIPPAGE_BPS`, 100 = 1 %). Emits `payout_token_cleared`.                                                 |
| `get_recruiter_payout_token(recruiter)` → `Option<Address>` | Anyone                  | The stored preference, or `None`.                                                                                                                                                             |
| `set_recruiter_payout_slippage(recruiter, max_slippage_bps)` | Recruiter (must sign)  | Maximum slippage the recruiter accepts on a swap, in basis points. Leaves the token preference untouched. `10_000` accepts any output. Panics `InvalidSlippageBps` above `10_000`. Emits `payout_slippage_set`. |
| `get_recruiter_payout_slippage(recruiter)` → `u32`     | Anyone                       | The slippage tolerance, or `100` if never set.                                                                                                                                              |
| `set_swap_adapter(admin, adapter)`                     | Admin                        | Register the trusted swap adapter, replacing any existing one. Emits `swap_adapter_set`. Panics `NoAdmin` if the admin role is renounced, and `unauthorized` if the caller is not the admin.   |
| `clear_swap_adapter(admin)`                            | Admin                        | Remove the adapter. Payouts fall back to the escrow token. Emits `swap_adapter_cleared`. Same panics as `set_swap_adapter`.                                                                    |
| `get_swap_adapter()` → `Option<Address>`               | Anyone                       | The configured adapter, or `None`.                                                                                                                                                           |

The preference and slippage setters work while the contract is paused. The admin setters also work while paused.

### Adapter interface

The contract calls an adapter through this trait. Any contract that exposes these two functions with these exact names and types can be used:

```rust
#[contractclient(name = "SwapAdapterClient")]
pub trait SwapAdapter {
    fn quote(env: Env, from_token: Address, to_token: Address, amount_in: i128) -> i128;

    fn swap(
        env: Env,
        payer: Address,
        from_token: Address,
        to_token: Address,
        amount_in: i128,
        min_out: i128,
        recipient: Address,
    ) -> i128;
}
```

- `quote` returns the expected output of `to_token` for `amount_in` of `from_token`. The contract only swaps when the quote is greater than zero.
- `swap` must pull exactly `amount_in` of `from_token` from `payer`. The contract pre-authorizes that single `transfer(payer, adapter, amount_in)` and nothing else. It must deliver the `to_token` output to `recipient` and return the amount delivered. It must panic if it cannot deliver at least `min_out`.

A minimal adapter exposes the same two entry points:

```rust
#[contract]
pub struct MySwapAdapter;

#[contractimpl]
impl MySwapAdapter {
    pub fn quote(env: Env, from_token: Address, to_token: Address, amount_in: i128) -> i128 {
        // Expected output for amount_in, in to_token units.
        todo!()
    }

    pub fn swap(
        env: Env,
        payer: Address,
        from_token: Address,
        to_token: Address,
        amount_in: i128,
        min_out: i128,
        recipient: Address,
    ) -> i128 {
        // Pull amount_in of from_token from payer, send the to_token output
        // to recipient, and panic if the output is below min_out.
        todo!()
    }
}
```

### Payout flow

The swap is attempted only when all of the following hold: the recipient has a payout token preference, an adapter is configured, the preference differs from the escrow token, and the payout amount is greater than zero. Otherwise the escrow token is sent to the recipient's payout destination.

1. The contract calls `quote`. If the call fails or returns zero or less, the payout falls back to the escrow token and `payout_swap_fallback` is emitted with a `min_out` of `0`.
2. `min_out = quote × (10_000 − max_slippage_bps) ÷ 10_000`, rounded down. `max_slippage_bps` is the recipient's tolerance from `set_recruiter_payout_slippage`.
3. The contract authorizes exactly one `transfer(contract, adapter, amount)` on the escrow token and calls `swap` through a `try_` invocation.
4. If `swap` panics, the authorized pull is rolled back and the payout falls back to the escrow token. `payout_swap_fallback` is emitted with the computed `min_out`.
5. If `swap` returns successfully with an amount below `min_out`, the whole call panics with `SwapOutputBelowMinimum`. The confirmation or claim that triggered the payout reverts. This is the one case where a misbehaving adapter blocks the payout rather than falling back.
6. On success, the swapped tokens go to the recipient's payout destination (`set_recruiter_payout_address`, #548).

| Situation                                                       | Result                                                                                       |
| --------------------------------------------------------------- | -------------------------------------------------------------------------------------------- |
| No preference, no adapter, or preference equals escrow token   | Escrow token paid to the payout destination. No swap events.                                 |
| Quote fails or is zero, or the adapter panics in `swap`         | Escrow token paid. `payout_swap_fallback` emitted.                                           |
| `swap` returns an amount below `min_out`                        | The triggering call panics with `SwapOutputBelowMinimum`.                                    |
| Swap succeeds                                                   | Preferred token paid to the payout destination. `payout_swapped` emitted.                    |
| Engagement has `pull_payouts = true`                            | Credits stay in the escrow token. The preference is not applied (see [Pull Payouts](#pull-payouts-547)). |
| Dispute resolutions (`release_dispute_payout`, `super_arbiter_resolve`, `resolve_escalation_timeout`) | The preference is not applied. Escrow token paid to the payout destination. |

The preference is applied on the confirmation paths (`confirm_milestone`, `confirm_milestone_with_note`, `batch_confirm_milestones`, `force_confirm_milestone`, `accept_partial_confirmation`) and on streamed claims (`claim_streamed_payout`).

Events: `("payout_swapped", recipient)` with `(escrow_token, to_token, amount, amount_out)`; `("payout_swap_fallback", recipient)` with `(escrow_token, to_token, amount, min_out)`.

### Trust assumptions

The swap adapter is set by the admin and is fully trusted. The contract does not check the balance the adapter actually delivers. It checks only the amount that `swap` returns against `min_out`. The adapter receives the escrow tokens for the swap before the output is known, so a malicious or buggy adapter can keep the pulled amount and still report success. Register only an adapter you have reviewed. Use `clear_swap_adapter` to stop all new swaps.

## Streamed Milestone Payouts (#466)

By default a confirmed milestone pays the recruiter side in one transfer. Setting `EngagementConfig::stream_duration_ledgers = Some(n)` at creation vests each confirmed milestone's net payout linearly over `n` ledgers instead. `None` keeps the lump-sum payout. The value is copied onto the engagement at creation and cannot be changed afterwards. `Some(0)` panics at `create_engagement` with `InvalidStreamDuration`.

### When streaming starts

Vesting starts on the confirmation ledger, and the recruiter pulls the vested amount with `claim_streamed_payout`.

- The platform fee is collected immediately at confirmation. The net amount (the milestone payment minus the platform fee) is held in the contract and vests from that ledger.
- Streaming applies on `confirm_milestone`, `confirm_milestone_with_note` and `accept_partial_confirmation`.
- `batch_confirm_milestones` and `force_confirm_milestone` do not stream. They pay the net amount as a lump sum even when `stream_duration_ledgers` is set. Dispute resolutions also pay lump sums.
- If a milestone is re-confirmed after a replacement while an earlier stream still has unclaimed balance, that balance is folded into the new stream. The new stream starts at the new confirmation ledger.

### Vesting formula

```
vested  = total × min(elapsed, duration) ÷ duration      (rounded down)
elapsed = current_ledger − start_ledger
```

Once `elapsed >= duration`, `vested == total` exactly, so rounding dust is never lost. For example, a stream with `total = 1_000_000` and `duration = 1_000` has `250_000` vested at 250 ledgers and the full `1_000_000` at 1 000 ledgers.

### Claiming

| Function                                                  | Caller                    | Description                                                                                                                                                                    |
| --------------------------------------------------------- | ------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `claim_streamed_payout(recruiter, engagement_id, milestone_index)` → `i128` | Anyone may submit; `recruiter` must be the engagement's recruiter | Transfers the currently vested, unclaimed amount and returns it. Returns `0` without panicking when nothing new has vested. Panics `unauthorized` if `recruiter` is not the engagement's recruiter, and `NoStreamedPayout` if the milestone has no stream. Fails with `ContractPaused`, `EngagementPaused` or a milestone hold. |
| `get_streamed_payout_status(engagement_id, milestone_index)` → `(i128, i128)` | Anyone | Returns `(claimed, total)`, or `(0, 0)` when the milestone has no stream. It does not return the vested amount or the start ledger. |

- No signature is required to claim, but funds only go to the recruiter side. The payment goes through the same path as a lump-sum payout, so the co-recruiter split, the payout destination and the payout token preference all apply at claim time, using the values in effect when the claim runs.
- With `pull_payouts = true` the claimed amount is credited to `RecruiterClaimable` instead of transferred, as described in [Pull Payouts](#pull-payouts-547).
- No query returns the stream's `start_ledger`. To compute the vested amount off-chain, take the ledger in which the milestone was confirmed from the `milestone_confirmed` event.

Event: `("streamed_payout_claimed", engagement_id)` with `(milestone_index, amount, claimed_total)`, emitted only when `amount > 0`.

## Retainer Milestones (#674)

A retainer milestone pays the recruiter a fixed instalment on a repeating schedule, as in a retained search. Each instalment unlocks on its own once enough ledgers pass. The recruiter does not submit proof and the company does not confirm. A retainer is a milestone kind, `MilestoneKind::Retainer(interval_ledgers)`. It sits in the engagement's `milestones` list next to `Placement` and `Retention` milestones and is paid from the same escrow.

### Creating a retainer milestone

Add a milestone with `kind: Retainer(interval_ledgers)` to the `milestones` argument of `create_engagement`. The contract sets the starting state itself:

| `Milestone` field                                     | Meaning for a retainer                                                                                                                                                                       |
| ----------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `kind`                                                | `Retainer(interval_ledgers)`: the number of ledgers between unlocks. It must be greater than `0`, or creation panics with `InvalidRetainerInterval`.                                          |
| `payment_percent`                                     | The size of each instalment. Every claim pays `total_amount × payment_percent / 100` gross. Like every milestone, it counts toward the 100% total.                                          |
| `valid_after_ledger`                                  | Set by the contract: the ledger at which the next instalment unlocks. At creation it is `creation_ledger + interval_ledgers`, so the first instalment is **not** claimable straight away. Pass `0`. |
| `status`                                              | `Pending` for the retainer's whole life. A claim does not change it. It becomes `Confirmed` only when the company cancels with zero notice. Pass `"Pending"`.                                 |
| `proof_hash`, `proof_submitted_at`, `replacement_paid_out` | Not used. Pass `""`, `0`, `0`.                                                                                                                                                        |
| `prerequisites`                                       | Validated at creation like any milestone's, but `claim_retainer_instalment` does not check them.                                                                                             |

A retainer milestone takes no entry in `retention_days`. That list only covers `Retention` milestones.

```rust
// Monthly retainer: 30 days × 17_280 ledgers/day = 518_400 ledgers.
let milestones = vec![
    &env,
    Milestone {
        name: String::from_str(&env, "Monthly retainer"),
        payment_percent: 10,
        kind: MilestoneKind::Retainer(518_400),
        valid_after_ledger: 0,
        proof_hash: String::from_str(&env, ""),
        status: MilestoneStatus::Pending,
        proof_submitted_at: 0,
        replacement_paid_out: 0,
        prerequisites: vec![&env],
    },
    Milestone {
        name: String::from_str(&env, "Candidate placed"),
        payment_percent: 90,
        kind: MilestoneKind::Placement,
        valid_after_ledger: 0,
        proof_hash: String::from_str(&env, ""),
        status: MilestoneStatus::Pending,
        proof_submitted_at: 0,
        replacement_paid_out: 0,
        prerequisites: vec![&env],
    },
];

client.create_engagement(
    &String::from_str(&env, "ENG-RETAINER-001"),
    &company,
    &recruiter,
    &arbiter_setup,
    &token,
    &1_000_000_000,
    &String::from_str(&env, "VP Engineering (retained)"),
    &milestones,
    &vec![&env],          // retention_days: no Retention milestones
    &config,
);
```

With `stellar contract invoke`, the milestone's `kind` is written `{"Retainer":518400}`.

### Interval semantics

- **First unlock**: `creation_ledger + interval_ledgers`.
- **Later unlocks are counted from the claim, not from the previous unlock.** A successful claim sets `valid_after_ledger = claim_ledger + interval_ledgers`. If the recruiter claims late, the whole schedule moves back by the delay.
- **Missed intervals do not pile up.** One claim pays exactly one instalment, however many intervals have passed. Claiming again before the new `valid_after_ledger` panics with `RetainerNotUnlocked`.
- **There is no fixed number of instalments.** An unbounded retainer keeps unlocking until the company cancels it. `claim_retainer_instalment` does not limit the instalments to the milestone's share of escrow: every claim pays the full instalment out of the engagement's escrow and adds it to `released_amount`. Plan the funding to match, and cancel the retainer when the search ends.

### `claim_retainer_instalment`

```rust
pub fn claim_retainer_instalment(env: Env, engagement_id: String, milestone_index: u32) -> i128
```

Pays one unlocked instalment. The call needs no signature, so the recruiter, a keeper or anyone else can trigger it. The money always goes to the recruiter side, never to the caller.

- Gross is `total_amount × payment_percent / 100`. The engagement's platform fee is taken from the gross, the same way as on any other payout ([Platform fee](#platformfee)).
- The net is split between the recruiter side exactly like a milestone payout: co-recruiter split or `recruiter_splits`, payout-token preference, and `pull_payouts` crediting all apply. The candidate referrer is **not** paid on a retainer instalment.
- After the payout, `valid_after_ledger` moves to `now + interval_ledgers` and the milestone stays `Pending`.
- Returns the net amount paid to the recruiter side.

```rust
// Once the unlock ledger has passed:
let net: i128 = client.claim_retainer_instalment(
    &String::from_str(&env, "ENG-RETAINER-001"),
    &0, // milestone_index of the retainer
);
```

**Panics**, in the order they are checked:

| Message                    | When                                                                                                                                                                  |
| -------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ContractPaused`           | The whole contract is paused.                                                                                                                                         |
| `EngagementPaused`         | The engagement is quarantined with `pause_engagement` (see [Pause behaviour](#pause-behaviour)).                                                                      |
| `MilestoneOnHold`          | The admin put this milestone on hold with `hold_milestone`.                                                                                                           |
| `engagement not found`     | No engagement has this ID.                                                                                                                                            |
| `engagement is not active` | The engagement is not `Active`.                                                                                                                                       |
| `invalid milestone index`  | `milestone_index` is out of bounds.                                                                                                                                   |
| `not a retainer milestone` | The milestone is not a `Retainer`.                                                                                                                                    |
| `RetainerAlreadyClaimed`   | The milestone is no longer `Pending`. In practice this means the company cancelled with `notice_ledgers = 0`, which set it to `Confirmed`.                            |
| `RetainerCancelled`        | The company cancelled future instalments with `notice_ledgers > 0`. Claims are refused from the cancellation onwards, including during the notice period.              |
| `RetainerNotUnlocked`      | The current ledger is before `valid_after_ledger`. That is before the first interval has passed, or a second claim inside the same interval.                          |

**Event:** `("retainer_instalment_claimed", engagement_id)` with `(milestone_index, gross, net)`.

### `cancel_retainer_future`

```rust
pub fn cancel_retainer_future(
    env: Env,
    company: Address,
    engagement_id: String,
    milestone_index: u32,
    notice_ledgers: u32,
)
```

The company stops all future instalments of a retainer milestone. `company` must sign and must be the engagement's company itself. Cosigners and team members cannot call it.

- The contract records `cancel_at = now + notice_ledgers` under `DataKey4::RetainerCancelled(engagement_id, milestone_index)` and sets the milestone's `valid_after_ledger` to `cancel_at`.
- **`notice_ledgers = 0`**: the milestone becomes `Confirmed` straight away. Later claims panic with `RetainerAlreadyClaimed`.
- **`notice_ledgers > 0`**: the milestone stays `Pending`, but every later claim panics with `RetainerCancelled`. The notice period does **not** give the recruiter further instalments. Nothing moves the milestone to `Confirmed` when the notice ends, so it stays `Pending`. The engagement therefore cannot reach `Completed` through this milestone. Cancel with `0` if the engagement should be able to complete.
- Instalments already paid are not affected. Cancelling refunds no escrow. Unreleased escrow is returned through the normal cancellation or expiry paths.
- The call does not check the engagement's status or pause state. Calling it again overwrites `cancel_at`.

```rust
// Stop the retainer with two weeks' notice (14 × 17_280 ledgers).
client.cancel_retainer_future(
    &company,
    &String::from_str(&env, "ENG-RETAINER-001"),
    &0,
    &241_920,
);
```

**Panics:** `engagement not found`; `unauthorized` (`company` is not the engagement's company); `invalid milestone index`; `not a retainer milestone`.

**Event:** `("retainer_cancelled", engagement_id)` with `(milestone_index, cancel_at)`.

### Pause behaviour

- **Per-engagement pause.** `pause_engagement` records the pause ledger for every `Pending` retainer milestone. While the engagement is paused, claims panic with `EngagementPaused`. `unpause_engagement` adds the length of the pause to each retainer's `valid_after_ledger`. Time spent paused therefore never counts toward an unlock, and the recruiter gets back exactly the part of the interval that was left when the pause began.
- **Repeated pauses.** Calling `pause_engagement` on an engagement that is already paused overwrites the recorded pause ledger. On unpause, only the time since the **last** `pause_engagement` call is added.
- **Global pause.** `pause` blocks claims with `ContractPaused` but does **not** move retainer clocks. An instalment that unlocked during a global pause can be claimed as soon as the contract is unpaused, still one instalment per claim.
- **Milestone hold.** `hold_milestone` blocks claims with `MilestoneOnHold` and does not move the clock either.

### Other interactions

- **Disputes.** A retainer milestone cannot be disputed. `raise_dispute` and the recruiter dispute path panic with `RetainerNotDisputable`.
- **Replacements.** `request_replacement` leaves retainer milestones unchanged.
- **Price changes.** The instalment amount can be changed by mutual consent with `propose_retainer_change` and `accept_retainer_change` (#800).

### Queries

| Function                                                                    | Returns                                                                                                                                                          |
| --------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `get_milestone(engagement_id, milestone_index)` → `Milestone`               | `valid_after_ledger` is the ledger at which the next instalment unlocks.                                                                                         |
| `get_retainer_progress(engagement_id, milestone_index)` → `RetainerProgress` | `claimed`: instalments claimed so far. `total`: `None` for an unbounded retainer. `released`: gross paid by those instalments. Panics with `invalid milestone index` or `not a retainer milestone`. |

---

## Retention Milestone Proof Deadline (#555)

The no-show penalty (#465) only covers `Placement` milestones. A `Retention` milestone that is unlocked but never proved locks escrow until the engagement-level inactivity timeout. The retention proof deadline lets the admin configure a shorter window and lets anyone sweep expired milestones.

### Configuration

| Function | Caller | Description | Panics |
| -------- | ------ | ----------- | ------ |
| `set_retention_proof_deadline(admin, ledgers)` | Admin | Set how many ledgers after a `Retention` milestone becomes unlockable it may remain unproved before anyone can expire it. `0` disables the feature (the default). | `ContractPaused`, `NoAdmin`, `unauthorized` |
| `get_retention_proof_deadline()` → `u32` | Anyone | Return the configured deadline in ledgers; `0` when disabled. | — |

### `expire_retention_milestone`

```rust
pub fn expire_retention_milestone(env: Env, engagement_id: String, milestone_index: u32)
```

Permissionless. Anyone may call once a `Retention` milestone has been in a provable state (`Pending`) for longer than `get_retention_proof_deadline()` without a proof being submitted.

**What it does:**
- Refunds that milestone's proportional share of `total_amount` to the company (or to the company's pool for pool-funded engagements).
- Marks the milestone `Resolved`.
- Leaves all other milestones and the engagement's `Active` status unchanged.

**Panics:**

| Message | Condition |
| ------- | --------- |
| `"ContractPaused"` | The contract is globally paused. |
| `"EngagementPaused"` | The engagement is quarantined. |
| `"MilestoneOnHold"` | The milestone is under a compliance hold. |
| `"engagement is not active"` | The engagement is not `Active`. |
| `"invalid milestone index"` | `milestone_index` is out of bounds. |
| `"not a retention milestone"` | The milestone is not of kind `Retention`. |
| `"RetentionProofDeadlineDisabled"` | `get_retention_proof_deadline()` is `0`. |
| `"RetentionProofDeadlineNotReached"` | The milestone has not been unlockable for the full deadline yet. |
| `"milestone proof already submitted"` | Proof is already under review or disputed; the deadline does not apply. |

**Event:** `("retention_milestone_expired", engagement_id)` with `(milestone_index, refund)`.

---

## Arbiter Dispute Inbox (#568)

Arbiters have no on-chain index of which disputes need their vote. The dispute inbox maintains a per-arbiter index updated at every dispute lifecycle event.

### How the index is maintained

| Lifecycle event | Effect on the arbiter's index |
| --------------- | ----------------------------- |
| `raise_dispute` / `batch_raise_dispute` | Each panel arbiter for that milestone gets an `(engagement_id, milestone_index)` entry added. |
| `cast_arbiter_vote` / `reveal_vote` | The voting arbiter's entry for that dispute is removed. |
| `recuse_arbiter` / `enforce_vote_deadline` (forced recusal) | The recused arbiter's entry is removed. |
| Dispute resolves (any path) | Remaining entries for that dispute are removed from every panel arbiter's index. |
| `nominate_arbiter_successor` / `claim_arbiter` | Pending entries move from the old arbiter to the new one. |
| `admin_add_arbiter` | The new arbiter is added to the index for every open dispute on that engagement. |
| `admin_remove_arbiter` | The removed arbiter's entries for that engagement are cleared. |
| `request_replacement` | All entries for that engagement are cleared and rebuilt from the new dispute set. |

### Queries

| Function | Arguments | Returns | Description |
| -------- | --------- | ------- | ----------- |
| `get_pending_votes(arbiter, page, page_size)` | `arbiter: Address`, `page: u32`, `page_size: u32` | `Vec<(String, u32)>` | Paginated list of `(engagement_id, milestone_index)` pairs where `arbiter` has not yet voted. `page` is 0-indexed. An empty page signals the end. |
| `get_pending_vote_count(arbiter)` | `arbiter: Address` | `u32` | Total open disputes waiting for `arbiter`'s vote. |
| `get_pending_votes_as_delegate(delegate, page, page_size)` | `delegate: Address`, `page: u32`, `page_size: u32` | `Vec<(String, u32)>` | Same as `get_pending_votes` but for all arbiters whose active vote delegate is `delegate`. |

All three queries are permissionless and read-only.

---

## Recency-Weighted Recruiter Rating (#596)

`RatingSummary` is a lifetime average. The recency-weighted rating maintains an exponentially decayed score alongside the lifetime average so recent performance influences the proof cooldown discount more than stale feedback.

### Configuration

| Function | Caller | Description | Panics |
| -------- | ------ | ----------- | ------ |
| `set_weighted_rating_half_life(admin, half_life_ledgers)` | Admin | Set the half-life for exponential decay in ledgers. `0` disables decay (default). Emits `weighted_hl_set`. | `NoAdmin`, `unauthorized` |
| `get_weighted_rating_half_life()` → `u32` | Anyone | Return the configured half-life; `0` when disabled. | — |
| `set_cooldown_uses_recent_rating(admin, use_recent)` | Admin | `false` (default) uses lifetime average for proof cooldown discount. `true` uses the recency-weighted rating. Emits `cooldown_recent_set`. | `NoAdmin`, `unauthorized` |
| `get_cooldown_uses_recent_rating()` → `bool` | Anyone | Whether the recency-weighted rating drives the cooldown discount. | — |

### Query

`get_recruiter_recent_rating(recruiter)` → `Option<u32>` — the recruiter's current recency-weighted rating as stars × 100, decayed to the current ledger. `None` when unrated or when all historical weight has decayed to zero. The lifetime `get_recruiter_rating` is unchanged.

---

## Recruiter Verification Expiry (#597)

`set_recruiter_verified(true)` is permanent until manually revoked. The expiry variant lets the admin grant a time-bounded badge that lapses automatically.

| Function | Caller | Description | Panics |
| -------- | ------ | ----------- | ------ |
| `set_recruiter_verified_until(admin, recruiter, until_ledger)` | Admin | Grant a verification badge expiring at `until_ledger` (must be in the future). Emits `("recruiter_verified_until_set",)` with `(recruiter, until_ledger)`. | `NoAdmin`, `unauthorized`, `VerificationExpiryMustBeFuture` |
| `get_recruiter_verification_expiry(recruiter)` → `Option<u32>` | Anyone | Return the expiry ledger, or `None` for a permanent badge or unverified recruiter. | — |
| `is_recruiter_verified(recruiter)` → `bool` | Anyone | Returns `false` once `current_ledger >= until_ledger`. Permanent badges (`set_recruiter_verified(true)`) are unaffected. | — |

---

## Recruiter Active-Engagement Caps (#482)

Two caps limit how many engagements a recruiter can hold at once. A recruiter can set a cap for themselves, and the admin can set one for every recruiter. The contract enforces the tighter of the two, adjusted for the recruiter's stake.

| Function                                           | Caller                    | Description                                                                                                                                                                                  |
| -------------------------------------------------- | ------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `set_recruiter_active_cap(recruiter, cap)`         | Recruiter (must sign)     | Self-imposed cap. `0` removes it. Emits `recruiter_active_cap_set`.                                                                                                                          |
| `get_recruiter_active_cap(recruiter)` → `Option<u32>` | Anyone                 | The self-imposed cap, or `None` when unset.                                                                                                                                                  |
| `set_max_active_per_recruiter(admin, count)`       | Admin                     | Contract-wide cap for every recruiter. `0` means unlimited. Emits `max_active_per_recruiter_set`. Panics `NoAdmin` if the admin role is renounced, and `unauthorized` if the caller is not the admin. |
| `get_max_active_per_recruiter()` → `u32`           | Anyone                    | The contract-wide cap, or `0` when unlimited.                                                                                                                                                |
| `get_recruiter_effective_cap(recruiter)` → `u32`   | Anyone                    | The cap in force for this recruiter now, including the stake bonus. `0` when unlimited.                                                                                                      |

### Which cap wins

- A side is unlimited when its value is `0` or unset. If both sides are unlimited there is no cap. If only one side is set, that one applies. If both are set, the lower one applies.
- The stake bonus raises only the admin-wide cap. It is added to `set_max_active_per_recruiter` when that cap is non-zero. The bonus comes from the recruiter's stake tier (`stake_recruiter`, `get_recruiter_stake_bonus`), and it never raises the self-imposed cap.

In short: `effective cap = min(self-imposed cap, admin cap + stake bonus)`, with the zero rules above.

### What counts toward the cap

- Engagements the recruiter is bound to in `Active` or `Offered` status count toward the cap. An `Offered` engagement holds a slot. Accepting it moves it to `Active`, which still counts. Withdrawing the offer frees the slot.
- The count is computed on each check by scanning the recruiter's engagement index. No counter is stored.
- A slot is freed as soon as an engagement leaves `Active` and `Offered`. That includes `Completed`, `Cancelled`, `Expired`, `ReplacementRequested` and `ExitRequested`.

### Enforcement

- `create_engagement` and `create_engagement_random_panel` reject a new engagement with `RecruiterActiveLimitReached` when the recruiter's count is already at the effective cap.
- The company-wide cap (`set_max_active_per_company`) is checked first. If the company is at its limit, the call panics with `CompanyActiveLimitReached` before the recruiter cap is read.
- Lowering a cap does not close existing engagements. It only blocks new ones.
- `unstake_recruiter` panics with `UnstakeBelowActiveCount` when the unstake would lower the effective cap below the recruiter's current count.

## Recruiter Acceptance (#569)

`create_engagement` normally locks escrow and makes the engagement `Active` straight away, without the recruiter agreeing to the terms. Setting `EngagementConfig::require_recruiter_acceptance = true` creates it in the `Offered` status instead. The escrow (and any bonds) are still locked at creation.

| Function                                      | Caller                      | Description                                                                                                                            | Panics                                                                       |
| --------------------------------------------- | --------------------------- | -------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------- |
| `accept_engagement(recruiter, engagement_id)` | Recruiter or their cosigner | `Offered` → `Active`. Placement milestones' no-show clocks start at acceptance. Retention unlock ledgers stay as computed at creation. | `ContractPaused`, `EngagementPaused`, `EngagementNotOffered`, `unauthorized` |
| `withdraw_offer(company, engagement_id)`      | Company or its cosigner     | `Offered` → `Cancelled`. Refunds the full escrow (to the pool for pool-funded engagements), returns any bonds, and frees the cap slot. | `ContractPaused`, `EngagementPaused`, `EngagementNotOffered`, `unauthorized` |

While `Offered`:

- No milestone action is accepted: `submit_proof`, confirmations, disputes, `top_up_escrow`, `cancel_engagement` and the rest fail with `engagement is not active`.
- The engagement counts against the per-company cap (`set_max_active_per_company`) and the recruiter caps (`set_recruiter_active_cap`, `set_max_active_per_recruiter`).
- Status queries list it under `Offered`, never under `Active` (`get_engagement_ids_by_status`, `get_engagement_count_by_status`, summaries).
- An offer the recruiter never accepts can be closed by `expire_engagement` once the inactivity timeout passes, with a full refund.

Events: `("engagement_offered", engagement_id)` with `(company, recruiter, total_amount)` after `engagement_created`; `("engagement_accepted", engagement_id)` with `recruiter`; `("offer_withdrawn", engagement_id)` with the refund. Acceptance and withdrawal also emit `status_changed` and are recorded in `get_status_history`.

### Counter-offers (#676)

While an engagement is `Offered`, the recruiter can propose different terms instead of accepting or ignoring the offer.

| Function                                                                    | Caller                                                                | Description                                                                                                                                                                                                                                                                                                                                                                                                               | Panics                                                                                                                                                                                                         |
| --------------------------------------------------------------------------- | --------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `counter_offer(recruiter, engagement_id, total_amount, milestone_percents, retention_days)` | Recruiter or their cosigner (any eligible recruiter on an open offer) | Propose a new `total_amount` and a new `payment_percent` per milestone, by index. `retention_days` (optional, one per Retention milestone) proposes new retention windows; on acceptance they restart from the acceptance ledger. Only one counter-offer can be pending per engagement.                                                                                                                                                                                                                                                                                   | `EngagementNotOffered`, `unauthorized`, `RecruiterNotEligible`, `CounterOfferPending`, `AmountBelowMinimum`, `CounterOfferMilestoneMismatch`, `milestone percentages must sum to 100`, `CounterOfferUnchanged` |
| `accept_counter_offer(company, engagement_id)`                              | Company or its cosigner                                               | Apply the counter and make the engagement `Active`, in one call. The escrow difference moves at the same time: an increase is pulled from the caller (from the company pool if the engagement is pool-funded), and a decrease is returned to the company (to its pool if pool-funded). If the pool can't cover an increase, nothing changes. With `snapshot_fee_tier`, the fee tier is re-resolved against the new total. | `EngagementNotOffered`, `unauthorized`, `NoCounterOffer`, `InsufficientCompanyBalance`                                                                                                                         |
| `reject_counter_offer(company, engagement_id)`                              | Company or its cosigner                                               | Discard the counter. The offer stays `Offered` on its original terms.                                                                                                                                                                                                                                                                                                                                                     | `EngagementNotOffered`, `unauthorized`, `NoCounterOffer`                                                                                                                                                       |
| `withdraw_counter_offer(recruiter, engagement_id)`                          | The countering recruiter or its cosigner                              | Discard your own counter so you can make a different one.                                                                                                                                                                                                                                                                                                                                                                 | `NoCounterOffer`, `unauthorized`                                                                                                                                                                               |
| `get_counter_offer(engagement_id)` → `Option<CounterOffer>`                 | Anyone                                                                | The pending counter, if any.                                                                                                                                                                                                                                                                                                                                                                                              | —                                                                                                                                                                                                              |

`accept_engagement`, `withdraw_offer` and `expire_engagement` all discard a pending counter. Accepting a counter makes the engagement active because the recruiter has already agreed to those terms by proposing them.

Events: `counter_offer_proposed` with `(recruiter, total_amount, milestone_percents)`; `counter_offer_accepted` with `(company, old_total, new_total)`, followed by `engagement_accepted`; `counter_offer_rejected` with `(company, recruiter)`; `counter_offer_withdrawn` with `recruiter`.

### Open offers (#677)

`create_open_engagement(engagement_id, company, eligible_recruiters, arbiter_setup, token, total_amount, job_title, milestones, retention_days, config)` takes the same arguments as `create_engagement`, except that `eligible_recruiters` (1–20 distinct addresses) replaces `recruiter`. The engagement is always created `Offered`. The first eligible recruiter, or the cosigner of one, to call `accept_engagement` becomes its recruiter. An eligible recruiter can also send a `counter_offer`, and if the company accepts it, that recruiter becomes the recruiter.

This is a separate entry point rather than an optional `recruiter` on `create_engagement`. That's because `recruiter` is a required argument of the existing ABI, and `create_engagement` already uses Soroban's 10-argument limit.

- Until someone claims the offer, `Engagement::recruiter` holds the contract's own address as a placeholder. The engagement does not appear in any recruiter's index. Use `get_eligible_recruiters(engagement_id)` and `is_open_offer(engagement_id)` to see who can claim it.
- The company's active-engagement slot is taken at creation, the same as for any `Offered` engagement. A recruiter's caps (`set_recruiter_active_cap`, `set_max_active_per_recruiter`) are checked when it accepts, and a recruiter at its cap can't claim the offer. Role collisions with the company and the arbiter panel are checked again at that point.
- `withdraw_offer` and `expire_engagement` work as they do for any other offer.
- `recruiter_bond_amount` is rejected (`OpenOfferBondUnsupported`), because there is no recruiter to post the bond at creation. Co-recruiter bonds still work.

Panics: `NoEligibleRecruiters`, `TooManyEligibleRecruiters`, `DuplicateEligibleRecruiter`, `CompanyRecruiterCollision`, `RecruiterArbiterCollision`, `OpenOfferBondUnsupported`, plus everything `create_engagement` can raise. `accept_engagement` adds `RecruiterNotEligible` and `RecruiterActiveLimitReached`.

Events: `open_offer_created` with `(company, eligible_recruiters, total_amount)`; `open_offer_claimed` with the bound recruiter, emitted before `engagement_accepted`.

## Placement Oracles (#667)

A placement oracle is a trusted off-chain integration, such as an HRIS or payroll system, that can confirm a `Placement` milestone in place of the company. The admin keeps a registry of oracles. A company opts into one or more of them for each engagement when it creates the engagement. Oracle confirmation is an extra path. The company keeps its own manual confirm and dispute rights.

### Registry

| Function                                                 | Caller | Description                                                                                                                                                                                                                                                         |
| -------------------------------------------------------- | ------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `add_placement_oracle(admin, oracle)`                    | Admin  | Registers `oracle`. Registering an oracle that is already registered changes nothing, including its pending votes. Once an oracle minimum stake is configured (#788), the oracle must meet it. Panics: `NoAdmin`, `unauthorized`, `OracleStakeRequired`. Emits `("placement_oracle_added",)` with `oracle`. |
| `remove_placement_oracle(admin, oracle)`                 | Admin  | Removes `oracle` with immediate effect, including on engagements that already named it. It can no longer confirm anywhere, and its pending votes stop counting. Registering it again gives it a new registration generation, so it must vote again. Those engagements keep the manual confirmation path. Panics: `NoAdmin`, `unauthorized`. Emits `("placement_oracle_removed",)` with `oracle`. |
| `is_placement_oracle(oracle)` → `bool`                   | Anyone | Whether `oracle` is in the registry right now.                                                                                                                                                                                                                      |
| `get_engagement_oracles(engagement_id)` → `Option<(Vec<Address>, u32)>` | Anyone | The oracles and quorum the engagement opted into, or `None` for a manual-only engagement.                                                                                                                                                |
| `get_engagements_by_oracle(oracle, page, page_size)` → `Vec<String>` | Anyone | A page of the engagement IDs that named `oracle` at creation (#793).                                                                                                                                                                       |

### Opting in: `EngagementConfig`

Two `EngagementConfig` fields control oracle confirmation. Both are fixed at creation:

| Field                                 | Meaning                                                                                                                                                                         |
| ------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `placement_oracles: Vec<Address>`     | Oracles allowed to confirm this engagement's `Placement` milestones. Each must be registered at creation, listed only once, and must not be the recruiter or co-recruiter. At most 8 (`MAX_PLACEMENT_ORACLES`). Pass an empty list for manual-only confirmation. |
| `oracle_quorum: u32`                  | How many distinct oracle votes confirm a milestone. It must be `0` when `placement_oracles` is empty, and otherwise between `1` and `placement_oracles.len()`. With `1`, the first vote confirms. |

> The single `placement_oracle: Option<Address>` field described in issue #667 was replaced by `placement_oracles` and `oracle_quorum` in #787. A one-oracle setup is `placement_oracles: [oracle]`, `oracle_quorum: 1`.

`create_engagement` panics with these messages when the oracle settings are invalid:

| Message                    | Condition                                                         |
| -------------------------- | ----------------------------------------------------------------- |
| `OracleNotRegistered`      | A listed oracle is not in the registry.                           |
| `OracleRecruiterCollision` | A listed oracle is the recruiter or the co-recruiter.             |
| `DuplicatePlacementOracle` | An oracle is listed more than once.                               |
| `TooManyPlacementOracles`  | More than `MAX_PLACEMENT_ORACLES` (8) oracles.                    |
| `InvalidOracleQuorum`      | `oracle_quorum` does not fit the list as described above.         |

```rust
// Admin, once:
client.add_placement_oracle(&admin, &hris_oracle);

// Company, at creation: one oracle, which confirms on the first vote.
let config = EngagementConfig {
    placement_oracles: vec![&env, hris_oracle.clone()],
    oracle_quorum: 1,
    ..base_config // all other fields as usual
};
client.create_engagement(
    &engagement_id, &company, &recruiter, &arbiter_setup, &token,
    &total_amount, &job_title, &milestones, &retention_days, &config,
);
```

### `oracle_confirm_milestone`

```rust
pub fn oracle_confirm_milestone(env: Env, oracle: Address, engagement_id: String, milestone_index: u32)
```

One of the engagement's oracles votes to confirm a `Placement` milestone whose proof has been submitted. `oracle` must sign.

- The vote is recorded against the proof currently under review, identified by `proof_submitted_at`. If the recruiter submits a new proof, earlier votes no longer count.
- Votes count only from oracles still registered under the same registration they had when they voted.
- Below the quorum, the vote is stored and the call returns without paying out.
- When the vote reaches `oracle_quorum`, the milestone's votes are cleared and the milestone is confirmed on the same path as `confirm_milestone`, with the same payout, fees, receipt and engagement completion. The oracle that completes the quorum is recorded as the confirmer.
- The company can still call `confirm_milestone` or `raise_dispute` on the same milestone. Whichever lands first wins. A company confirmation leaves any recorded oracle votes unused, and a dispute moves the milestone out of `ProofSubmitted`, so later oracle votes fail.
- Pausing `FN_CONFIRM_MILESTONE` with `set_function_paused` pauses this function together with `confirm_milestone`.

```rust
client.oracle_confirm_milestone(&hris_oracle, &engagement_id, &0);
```

**Panics:**

| Message                             | When                                                                                                           |
| ----------------------------------- | -------------------------------------------------------------------------------------------------------------- |
| `ContractPaused`                    | The contract is paused.                                                                                        |
| `FunctionPaused`                    | `FN_CONFIRM_MILESTONE` is paused.                                                                              |
| `EngagementPaused`                  | The engagement is quarantined.                                                                                 |
| `MilestoneOnHold`                   | The milestone is on hold.                                                                                      |
| `engagement not found`              | No engagement has this ID.                                                                                     |
| `engagement is not active`          | The engagement is not `Active`.                                                                                |
| `unauthorized`                      | The engagement has no oracles, or `oracle` is not one of them.                                                 |
| `OracleNotRegistered`               | `oracle` is listed on the engagement but has since been removed from the registry.                            |
| `invalid milestone index`           | `milestone_index` is out of bounds.                                                                            |
| `OracleNotPlacementMilestone`       | The milestone is not a `Placement` milestone (`Retention`, `Retainer` and `Shortlist` milestones are refused). |
| `milestone proof not yet submitted` | The milestone is not `ProofSubmitted`.                                                                         |
| `PreviousMilestoneNotComplete`      | A prerequisite milestone is not done. This is checked only when the quorum is reached.                          |

**Events** when the quorum is reached: the usual `confirm_milestone` events, with the completing oracle as the actor in the status-change event and as the confirmer in `milestone_payout`, plus `("milestone_confirmed_by_oracle", engagement_id)` with `(milestone_index, oracle)`. Indexers can use this event to tell oracle confirmations apart from company confirmations. A vote below the quorum emits no event.

---

## Book-keeping Invariants and Stray Tokens (#671, #672)

Every token the contract holds is in one of six tracked buckets, and each bucket keeps a running total per token: engagement escrow (`get_token_tvl`), pooled company balances, pull-payout credits, unsettled bonds, redeemable fee rebates, and unclaimed streamed payouts. Each engagement also tracks its own escrow balance and a cumulative `refunded` amount. `refunded` covers money returned to the company on cancellation, expiry, a withdrawn offer, or a no-show forfeit, none of which is added to `released_amount`. `get_escrow_balance` now returns `total_amount - released_amount - refunded`, so a cancelled engagement reports `0`.

| Function                                                     | Caller                                | Description                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| ------------------------------------------------------------ | ------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `check_escrow_invariants(engagement_id)` → `InvariantReport` | Anyone; read-only, works while paused | Compares the engagement's tracked escrow with `total_amount - released - refunded`. Also checks that the amounts are in range, the percentages sum to 100, the milestone states match the engagement status, and that a terminal engagement has no escrow left (a `Completed` engagement may keep at most one unit of rounding dust per milestone). `ok` is true only if every check passes.                                                                                                                     |
| `check_token_invariants(token)` → `TokenInvariantReport`     | Anyone; read-only, works while paused | Sums the per-engagement escrow, bonds and streams over the token's engagements and compares each sum with its running total. Then compares the total of all tracked buckets with the token balance the contract actually holds. `surplus > 0` means stray tokens and does not fail the check. `surplus < 0` is a shortfall and does. The query walks every engagement in the token, so run it in simulation.                                                                                                     |
| `get_stray_token_balance(token)` → `i128`                    | Anyone                                | Amount `recover_stray_tokens` would transfer right now.                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| `recover_stray_tokens(admin, token, to)` → `i128`            | Admin                                 | Transfers `contract balance − tracked total` to `to`. Tracked funds can't be withdrawn this way. When a config cosigner is set and fn id `7` (`FN_RECOVER_STRAY_TOKENS`) is in `set_sensitive_functions`, the call only opens a pending config change and returns `0`. The transfer then happens on `accept_config_change`, using the stray amount at that moment. Panics: `ContractPaused`, `unauthorized`, `InvalidRecipient`, `NoStrayTokens`. Emits `("stray_tokens_recovered", token)` with `(to, amount)`. |

The running totals only count balances created after they were introduced. On a contract upgraded from an earlier version, don't call `recover_stray_tokens` until `check_token_invariants` reports `totals_consistent`.

---

## Arbiter Rating After Dispute Resolution (#567)

After a dispute resolves, the company and the recruiter can each rate the arbiters who voted on it. These ratings feed a quality signal distinct from the response-time metrics already tracked in `ArbiterStats`, and can optionally influence the random panel draw through `get_arbiter_selection_weight`.

### `rate_arbiter`

```rust
pub fn rate_arbiter(
    env: Env,
    rater: Address,
    engagement_id: String,
    milestone_index: u32,
    arbiter: Address,
    stars: u32,
)
```

**Caller:** `rater` must be the engagement's `company` or `recruiter` (or their registered co-signer). `rater` must sign the transaction.

**Preconditions:**
- The milestone must be in `Confirmed` or `Resolved` status (dispute must have resolved).
- `arbiter` must have cast a vote on that dispute (arbiters who did not vote cannot be rated).
- Each party may rate each arbiter at most once per dispute. A second attempt panics with `AlreadyRatedArbiter`.
- `stars` must be 1–5; anything else panics with `InvalidRating`.

**What it does:**
- Increments the arbiter's `RatingSummary` (`rating_count` and `total_stars`).
- Records that `rater` has rated `arbiter` for this dispute so duplicates are rejected.

**Panics:**

| Message | Condition |
| ------- | --------- |
| `"ContractPaused"` | The contract is globally paused. |
| `"unauthorized"` | `rater` is not the company or recruiter of this engagement (nor a co-signer). |
| `"engagement not found"` | No engagement has this ID. |
| `"invalid milestone index"` | `milestone_index` is out of bounds. |
| `"DisputeNotResolved"` | The milestone is not `Confirmed` or `Resolved`. |
| `"ArbiterDidNotVote"` | `arbiter` is not on the engagement's panel or did not cast a vote on this dispute. |
| `"AlreadyRatedArbiter"` | This party already rated this arbiter for this dispute. |
| `"InvalidRating"` | `stars` is not in the range 1–5. |

**Event:** `("arbiter_rated", engagement_id)` with `(milestone_index, rater, arbiter, stars)`.

### `get_arbiter_rating`

```rust
pub fn get_arbiter_rating(env: Env, arbiter: Address) -> RatingSummary
```

Returns the arbiter's aggregated rating across all disputes. `RatingSummary` has two fields: `rating_count: u32` and `total_stars: u32`. An arbiter that has never been rated returns a zeroed summary rather than panicking. Compute the average as `total_stars / rating_count` after checking `rating_count > 0`.

### Blending into selection weight (admin flag)

The admin can enable an optional blend so that an arbiter's quality rating influences their probability of being drawn for a random panel (see [Arbiter Pool & Randomized Panels](#arbiter-pool--randomized-panels-467-468-562)):

| Function | Caller | Description | Panics |
| -------- | ------ | ----------- | ------ |
| `set_arbiter_rating_blend_enabled(admin, enabled)` | Admin | When `true`, `get_arbiter_selection_weight` factors in the arbiter's `RatingSummary` alongside the response-time score. Default `false`. Emits `arbiter_rating_blend_set`. | `NoAdmin`, `unauthorized` |
| `get_arbiter_rating_blend_enabled()` → `bool` | Anyone | Whether blending is active. | — |

With blending off (the default), `get_arbiter_selection_weight` is unchanged. With it on, arbiters with no rating history retain the neutral weight of `50`.

---

## Feedback Ratings

Once an engagement reaches `Completed`, each side may rate the other once:

- `submit_recruiter_rating(company, engagement_id, rating)` — the company rates
  the recruiter (issue #242).
- `submit_company_rating(recruiter, engagement_id, rating)` — the recruiter
  rates the company (issue #243).

`rating` must be 1–5; anything else panics with `InvalidRating`. Ratings are
folded into a running tally keyed by the rated party's **address**, not the
engagement, so reputation accumulates across every engagement that address
completes. Query with `get_recruiter_rating(recruiter)` /
`get_company_rating(company)` (issue #244).

Each engagement contributes at most one rating per side — a second submission
panics with `AlreadyRated`, so neither party can inflate or bury a counterparty's
score by rating a single job repeatedly. The two sides are independent: both may
rate each other for the same engagement. Use `is_recruiter_rated` /
`is_company_rated` to hide a rating prompt instead of surfacing the failure.

Ratings are credited to whoever holds the role at completion time. If the
recruiter role was transferred mid-engagement via
[`accept_recruiter_transfer`](#recruiter-transfer), the incoming address receives
the rating — matching where the milestone payouts went.

## Rating-Based Proof Cooldown Discount (#470)

Proof resubmissions on a milestone are rate-limited by a cooldown. The base cooldown is `ProofCooldown`, set with `set_proof_cooldown` and defaulting to `2_880` ledgers (about four hours). The first submission on a milestone is always allowed. A later submission panics with `ResubmitTooSoon` until the ledger of the previous submission on that milestone (`LastProofAt`) plus the effective cooldown has passed. This applies to `submit_proof` and `submit_proof_root`.

A recruiter with a good rating can get a shorter cooldown. The admin sets the curve, and the contract applies it per recruiter.

| Function                                                                                 | Caller | Description                                                                                                                                                                 |
| ---------------------------------------------------------------------------------------- | ------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `set_cooldown_rating_discount(admin, discount_per_star_ledgers, min_cooldown_ledgers)`    | Admin  | Set the discount curve. Setting `discount_per_star_ledgers` to `0` disables the discount. Emits `cooldown_discount_set`. The name is shorter than the issue's `set_proof_cooldown_rating_discount` to fit Soroban's 32-character function name limit. |
| `get_cooldown_rating_discount()` → `ProofCooldownDiscount`                              | Anyone | Returns `{ discount_per_star_ledgers, min_cooldown_ledgers }`. Both are `0` when unset.                                                                                     |
| `set_cooldown_uses_recent_rating(admin, use_recent)`                                     | Admin  | `false` (the default) uses the recruiter's lifetime average rating. `true` uses the recency-weighted rating instead. Emits `cooldown_recent_set`.                           |
| `get_cooldown_uses_recent_rating()` → `bool`                                             | Anyone | Whether the recency-weighted rating is used.                                                                                                                                |
| `get_effective_proof_cooldown(recruiter)` → `u32`                                        | Anyone | The cooldown in ledgers that applies to this recruiter right now. Read-only.                                                                                                |

`ProofCooldownDiscount` has two fields:

- `discount_per_star_ledgers` (`u32`): ledgers removed from the base cooldown for each average star.
- `min_cooldown_ledgers` (`u32`): the floor the discounted cooldown cannot go below.

### How the effective cooldown is derived

1. If `discount_per_star_ledgers` is `0`, or the recruiter has no rating, the result is the base cooldown.
2. Otherwise compute the average stars × 100:
   - Lifetime mode: `stars_x100 = total_stars × 100 ÷ rating_count`, rounded down.
   - Recency mode: `stars_x100` is the recency-weighted average, in the same units.
3. `discount = stars_x100 × discount_per_star_ledgers ÷ 100`, rounded down.
4. `effective = max(base − discount, min_cooldown_ledgers)`, saturating at zero, then capped at `base`.

The floor is applied after the discount. If `min_cooldown_ledgers` is above the base cooldown, the result is still the base, so the discount can never lengthen the cooldown.

### Worked example

Assume the base cooldown is `2_880` ledgers, `discount_per_star_ledgers = 100` and `min_cooldown_ledgers = 2_000`, with lifetime mode:

| Recruiter                        | `stars_x100` | `discount` | `base − discount` | Effective cooldown |
| -------------------------------- | ------------ | ---------- | ----------------- | ------------------ |
| Unrated                          | —            | —          | —                 | `2_880`            |
| 3-star average                   | `300`        | `300`      | `2_580`           | `2_580`            |
| 5-star average                   | `500`        | `500`      | `2_380`           | `2_380`            |

If the admin instead sets `discount_per_star_ledgers = 300`, the same 5-star recruiter gets `500 × 300 ÷ 100 = 1_500`. That gives `2_880 − 1_500 = 1_380`, which is below the floor, so the effective cooldown is `2_000`.

## Verification Badges and Attesters (#476, #660, #661)

Recruiters and companies can carry a **verification badge**. It is read-only metadata: no lifecycle flow is gated on it. The admin can issue badges, and so can **attesters**: addresses the admin registers, such as KYC providers or partner job boards, that may issue and clear badges within a scope without holding the admin key. Every badge records who issued it.

### `AttesterScope` and `VerificationRecord`

```rust
pub enum AttesterScope {
    Recruiter, // may set or clear recruiter badges only
    Company,   // may set or clear company badges only
    Both,      // may set or clear both
}

pub struct VerificationRecord {
    pub issuer: Address,        // the admin or attester that issued the current badge
    pub issued_at_ledger: u32,  // ledger at which it was issued
}
```

### Attester registry (admin)

| Function                                          | Description                                                                                                                                                                                                                       |
| ------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `add_attester(admin, attester, scope)`            | Registers `attester` with `scope`. Calling it again for a registered attester replaces the scope. Emits `("attester_added",)` with `(attester, scope)`.                                                                          |
| `remove_attester(admin, attester)`                | Unregisters `attester`. It can no longer issue or clear badges. **Badges it already issued stay valid.** Clear them one by one or call `revoke_attester_badges`. Emits `("attester_removed",)` with `attester`.                  |
| `revoke_attester_badges(admin, attester)` → `u32` | Clears every recruiter and company badge still issued by `attester`, and returns how many it cleared. Works whether or not `attester` is still registered. Badges that another issuer has re-issued since are left alone. Emits `("attester_badges_revoked",)` with `(attester, revoked_count)`. |
| `get_attester_scope(attester)` → `Option<AttesterScope>` | Anyone. The attester's scope, or `None` if it is not registered.                                                                                                                                                          |

All three admin functions panic with `NoAdmin` after the admin role is renounced, and with `unauthorized` when `admin` is not the admin.

### Issuing badges

| Function                                                     | Caller                                    | Description                                                                                                                                                       |
| ------------------------------------------------------------ | ----------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `attest_recruiter(attester, recruiter, verified)`            | Attester with `Recruiter` or `Both` scope | Sets (`true`) or clears (`false`) a recruiter's badge. Emits `("recruiter_attested", attester)` with `(recruiter, verified)`.                                       |
| `attest_company(attester, company, verified)`                | Attester with `Company` or `Both` scope   | Sets or clears a company's badge. Emits `("company_attested", attester)` with `(company, verified)`.                                                               |
| `set_recruiter_verified(admin, recruiter, verified)`         | Admin                                     | Sets or clears a recruiter's badge, recording the admin as issuer. Emits `("recruiter_verified_set",)` with `(recruiter, verified)`.                               |
| `set_company_verified(admin, company, verified, expires_at_ledger)` | Admin                              | Sets or clears a company's badge, recording the admin as issuer. `expires_at_ledger = 0` means the badge never expires. Emits `("company_verification_changed", company)` with `(verified, expires_at_ledger)`. |

Panics:

- `attest_recruiter` / `attest_company`: `AttesterNotAuthorized` when the caller is not registered, or its scope does not cover the subject (a `Company` attester calling `attest_recruiter`, for example).
- `set_company_verified`: `VerificationExpiryMustBeFuture` when `verified` is `true` and `expires_at_ledger` is non-zero but not after the current ledger. Also `NoAdmin` and `unauthorized`.
- `set_recruiter_verified`: `NoAdmin`, `unauthorized`.

Rules that apply to every issuer:

- **Issuing replaces the record.** Setting a badge that already exists overwrites `VerificationRecord` with the new issuer and ledger. The badge then belongs to the new issuer, so `revoke_attester_badges` on the earlier issuer no longer touches it.
- **Clearing works on any badge, whoever issued it.** An attester in scope can clear a badge the admin or another attester issued. Clearing a company badge also removes any admin expiry.

```rust
// Admin registers a KYC provider for company checks only.
client.add_attester(&admin, &kyc_provider, &AttesterScope::Company);

// The provider verifies a company.
client.attest_company(&kyc_provider, &company, &true);
assert!(client.is_company_verified(&company));
assert_eq!(client.get_company_verification(&company).unwrap().issuer, kyc_provider);

// Later: the admin drops the provider and withdraws everything it issued.
client.remove_attester(&admin, &kyc_provider);
let revoked: u32 = client.revoke_attester_badges(&admin, &kyc_provider);
```

### Reading badges

| Function                                                            | Returns                                                                                                                   |
| ------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------- |
| `is_recruiter_verified(recruiter)` → `bool`                         | Whether the recruiter has a badge. Recruiter badges never expire.                                                         |
| `is_company_verified(company)` → `bool`                             | Whether the company has a valid badge. See the rules below.                                                               |
| `get_recruiter_verification(recruiter)` → `Option<VerificationRecord>` | Who issued the current recruiter badge, and when. `None` if unverified, or if verified before issuer records existed. |
| `get_company_verification(company)` → `Option<VerificationRecord>`  | Who issued the current company badge, and when. `None` if unverified.                                                     |

### How admin and attester company badges combine

Company badges are the only ones that can expire, and only when the admin sets them. `is_company_verified` decides as follows:

1. **If the admin has set a badge with `set_company_verified(.., true, expires_at_ledger)`**, the admin's expiry decides: `true` when `expires_at_ledger == 0` or the current ledger is before `expires_at_ledger`, otherwise `false`.
2. **Otherwise**, `true` when there is any issuer record, which in practice means a badge from an attester. **Attester badges never expire.**

Consequences:

- An admin badge that has expired makes `is_company_verified` return `false` even if an attester verifies the company later. The admin's expiry flag stays in place until someone clears the badge, and `attest_company(.., true)` does not remove it. In this state `get_company_verification` still returns the attester as issuer. To make an attester badge count again, clear the badge first (`set_company_verified(.., false, 0)` or `attest_company(.., false)`), then re-issue it.
- An expired admin badge is not removed automatically. `get_company_verification` keeps returning the admin's record until the badge is cleared or re-issued. Use `is_company_verified`, not the record, to decide whether a company is verified.
- Clearing a company badge from any path (`set_company_verified(.., false, _)`, `attest_company(.., false)` or `revoke_attester_badges`) removes the issuer record and the admin expiry together. The company is then unverified until a badge is issued again.

---

## Token Allowlist

The contract supports an optional allowlist to restrict which tokens can be used for escrow.

### Configuration

- **Toggle Allowlist**: The allowlist is toggled on or off using `set_token_allowlist_enabled(admin, enabled)`.
- **Add Token**: New tokens are added to the allowlist with `add_allowed_token(admin, token_address)`.
- **Remove Token**: Tokens are removed with `remove_allowed_token(admin, token_address)`.

### Engagement Creation

When the token allowlist is enabled, `create_engagement` will panic with `TokenNotAllowed` if the `token` passed is not in the allowed tokens list. If the allowlist is disabled, any valid SAC token is accepted.

## Cosigners

A company or recruiter may register a **cosigner** — a secondary address that is
equally authorized to perform that party's actions (e.g. confirming milestones,
submitting proof, approving amendments). This lets a primary signer delegate
operations to a bot, vault, or backup key without sharing the primary key.

Registration is one-way per party and only the primary address may set its own
cosigner:

- `set_company_cosigner(company, cosigner)` — delegates company-side actions.
- `set_recruiter_cosigner(recruiter, cosigner)` — delegates recruiter-side actions.

The registered cosigner (or `None` if none was set) can be read back with:

- `get_company_cosigner(company)` → `Option<Address>`
- `get_recruiter_cosigner(recruiter)` → `Option<Address>`

Once registered, the contract's `is_authorized_company` / `is_authorized_recruiter`
checks accept **either** the primary signer **or** the cosigner. A cosigned action
is therefore still a single on-chain call — it just uses the cosigner as the
authenticated caller instead of the primary.

### Single-signer vs. cosigned flow

```mermaid
sequenceDiagram
    participant P as Primary (company/recruiter)
    participant C as Cosigner
    participant S as Contract

    Note over P,S: Normal single-signer call
    P->>S: action (e.g. confirm_milestone)
    S->>S: require_auth(P) + is_authorized?(caller == P)
    S-->>P: success

    Note over P,C,S: Cosigned call (after set_*_cosigner)
    P->>S: set_company_cosigner(P, C)
    S-->>S: store cosigner = C

    C->>S: action (same function, authenticated as C)
    S->>S: require_auth(C) + is_authorized?(caller == P OR caller == C)
    S-->>C: success
```

In both cases the function signature is identical; only the authenticated caller
changes. Integrators adding a cosigner do not need new entry points — they simply
route the existing call through the cosigner's key.

## Candidate Ownership and Duplicate Detection

Two independent mechanisms stop one candidate from being introduced to the same company twice. They use different commitment types, so keep them apart:

| Mechanism | Stored under | Commitment type | Window setter (admin) | Panic |
|-----------|--------------|-----------------|-----------------------|-------|
| Ownership (#675) | `DataKey4::CandidateOwner(company, commitment)` | `String` | `set_candidate_ownership_window` | `CandidateOwned` |
| Duplicate detection (#573) | `DataKey3::CandidatePlacement(company, commitment)` | `BytesN<32>` | `set_candidate_duplicate_window` | `DuplicateCandidate` |

Both windows default to `0`, which disables the check. The company hashes the candidate identity off-chain; no plaintext identifier is stored on-chain.

### Ownership window

The first recruiter to register a `(company, commitment)` pair owns that introduction for the configured window.

```bash
# Admin: ownership lasts 17280 ledgers (about one day at ~5 s per ledger)
stellar contract invoke --id <CONTRACT_ID> --source admin --network testnet \
  -- set_candidate_ownership_window --admin <ADMIN_ADDRESS> --ledgers 17280

# Recruiter who runs the engagement registers the commitment
stellar contract invoke --id <CONTRACT_ID> --source recruiter --network testnet \
  -- register_candidate_commitment \
  --recruiter <RECRUITER_ADDRESS> \
  --engagement_id "ENG-TEST-001" \
  --commitment "candidate-commitment-hash"
```

- `set_candidate_ownership_window(admin, ledgers: u32)` (`candidate_ownership.rs`) is admin-only. It emits `candidate_ownership_window_set`. `get_candidate_ownership_window() -> u32` returns the value, default `0`.
- `register_candidate_commitment(recruiter, engagement_id: String, commitment: String)` (`candidate_ownership.rs`) requires the recruiter's auth and panics `"unauthorized"` unless `recruiter` is the recruiter of `engagement_id`. While the window is open and another recruiter owns the pair, it panics `"CandidateOwned"`. Once the window has elapsed, registering again transfers ownership to the new recruiter. The current owner re-registering refreshes `registered_at_ledger`. When the window is `0`, nothing is recorded and no panic is raised.
- `get_candidate_owner(company: Address, commitment: String) -> Option<CandidateOwner>` returns `None` when the window is `0`, when the window has elapsed, when ownership was cleared, or when nothing was registered.
- `CandidateOwner` (`types.rs`) has three fields: `recruiter: Address`, `engagement_id: String`, and `registered_at_ledger: u32`. Ownership expires at `registered_at_ledger + window`.

**Cancellation clears ownership.** `clear_candidate_ownership` (`candidate_ownership.rs`) removes the owner record only when its `engagement_id` matches the engagement being ended. It runs from `cancel_engagement_internal` (reached by `cancel_engagement` and `cancel_engagement_with_reason`), `accept_cancellation`, `withdraw_offer`, `close_engagement_at_end` and `emergency_exit`. The engagement's commitment is looked up through `CandidateCommitmentIndex`, which is written only while the ownership window is above `0`.

### Duplicate-candidate window

`submit_proof_with_candidate(recruiter, engagement_id, milestone_index, proof_hash, candidate_commitment: BytesN<32>)` (`milestones.rs`) submits a Placement proof and records the candidate hash against the company.

```bash
stellar contract invoke --id <CONTRACT_ID> --source recruiter --network testnet \
  -- submit_proof_with_candidate \
  --recruiter <RECRUITER_ADDRESS> \
  --engagement_id "ENG-TEST-001" \
  --milestone_index 0 \
  --proof_hash "ipfs://placement-proof" \
  --candidate_commitment "<64_HEX_CHARS_SHA256>"
```

- The milestone at `milestone_index` must be of kind `Placement`, or the call panics `"CandidateCommitmentRequiresPlacement"`. An empty `proof_hash` panics `"InvalidProofHash"`. A `proof_hash` longer than the configured maximum panics `"ProofHashTooLong"`.
- When the window is above `0` and the same company last placed this commitment at ledger `placed_at` with `current_ledger - placed_at <= window`, the call panics `"DuplicateCandidate"`. The check runs before the proof is stored.
- On success the contract stores `CandidateCommitment(engagement_id, milestone_index)` and `CandidatePlacement(company, candidate_commitment) = (engagement_id, current_ledger)`. A later accepted placement overwrites the earlier record.
- `set_candidate_duplicate_window(admin, window_ledgers: u32)` (`milestones.rs`) is admin-only and emits `candidate_duplicate_window_set`. `set_duplicate_candidate_window` is an alias with the same arguments. `0` disables the check while commitments are still recorded.
- `get_candidate_duplicate_window() -> u32` and its alias `get_duplicate_candidate_window() -> u32` return the window, default `0`.
- `get_candidate_placement(company: Address, commitment: BytesN<32>) -> Option<(String, u32)>` (`queries.rs`) returns the `(engagement_id, ledger)` pair stored by the last placement.

`CandidatePlacement` is a `DataKey3` variant that holds a `(String, u32)` tuple. It is not a struct.

---

## Escrow Safety Limits

Five admin-controlled limits bound how much value can enter, sit in, or leave escrow. They are checked in the same places the funds move: engagement creation and top-up (amount caps), `adjust_escrow` in `helpers.rs` (TVL cap and outflow breaker), and the token allowlist (token lifecycle). All setters are admin-only and panic `"unauthorized"` for any other caller.

| Limit | Setter | Getter | Enforced when |
|-------|--------|--------|---------------|
| Max engagement amount | `set_max_amount` / `set_token_max_amount` | `get_max_amount` / `get_token_max_amount` / `get_effective_max_amount` | `create_engagement`, `top_up_escrow` |
| Per-token TVL cap | `set_token_tvl_cap` | `get_token_tvl_cap`, `get_token_tvl` | Any funding that raises a token's TVL |
| Per-token outflow limit | `set_token_outflow_limit` | `get_token_outflow_limit`, `get_circuit_breaker_state` | Any transfer out of escrow |
| Token lifecycle | `deprecate_token`, `add_allowed_token`, `remove_allowed_token` | `get_token_status` | Engagement creation and top-up |

### Maximum engagement amount

- `set_max_amount(admin, amount: i128)` (`admin.rs`) sets the admin-wide maximum in the token's smallest unit. `0` means unlimited. A positive value below the admin-wide minimum (`get_min_amount`) panics `"InvalidMaxAmount"`.
- `set_token_max_amount(admin, token, amount: i128)` (`admin.rs`) sets a per-token override. A value `<= 0`, or one below the token's effective minimum (`get_effective_min_amount`), panics `"InvalidMaxAmount"`.
- `remove_token_max_amount(admin, token)` removes the override so the token falls back to the admin-wide value.
- `get_token_max_amount(token) -> Option<i128>` returns the override, or `None`.
- `get_effective_max_amount(token) -> i128` (`queries.rs`) returns the override if one exists, otherwise `get_max_amount()`. This is the ceiling that is enforced. `0` means unlimited.

Both `create_engagement` and `top_up_escrow(company, engagement_id, amount: i128)` (`engagement.rs`) panic `"AmountAboveMaximum"` when the amount exceeds a non-zero effective maximum.

```bash
# Admin: cap this token at 10,000 whole units (7 decimals) for this token only
stellar contract invoke --id <CONTRACT_ID> --source admin --network testnet \
  -- set_token_max_amount --admin <ADMIN_ADDRESS> \
  --token <TOKEN_ADDRESS> --amount 100000000000
```

### TVL cap

`set_token_tvl_cap(admin, token, cap: i128)` (`admin.rs`) sets the most escrow the contract may hold for `token`. A `cap <= 0` panics `"InvalidTvlCap"`.

- `adjust_escrow` (`helpers.rs`) checks every positive delta. If `get_token_tvl(token) + delta` would be greater than the cap, the call panics `"TokenTvlCapExceeded"`. Payouts and refunds, which are negative deltas, are never blocked by the cap.
- `get_token_tvl_cap(token) -> Option<i128>` returns the cap, and `get_token_tvl(token) -> i128` returns the running total.
- No function removes a cap. A cap is replaced by calling `set_token_tvl_cap` again with a new value.

### Outflow circuit breaker

`set_token_outflow_limit(admin, token, limit: i128)` (`admin.rs`) sets the rolling outflow limit in stroops for `token`. A `limit <= 0` panics `"InvalidOutflowLimit"`. If the setter is cosigner-gated, the call is deferred to the proposal and accept flow and returns without writing.

How the breaker works (`enforce_outflow_limit` in `helpers.rs`):

1. Every negative `adjust_escrow` delta, meaning every transfer out of escrow, is measured. A limit of `0` disables the breaker.
2. The window is `DEFAULT_CIRCUIT_BREAKER_WINDOW_LEDGERS` = 17,280 ledgers. It is a fixed constant and cannot be configured.
3. When a new outflow arrives at or after `window_start_ledger + 17280`, the window opens at the current ledger and `window_outflow` resets to `0`.
4. If `window_outflow + amount` would exceed the limit, the breaker trips. It sets `tripped = true`, emits `circuit_breaker_tripped` with `(limit, projected)`, and panics `"CircuitBreaker"`.
5. After the breaker has tripped, every later outflow for that token panics `"CircuitBreaker"`.

**Reset behaviour.** The rolling window resets its counter on a new outflow after the 17,280-ledger window has passed. The `tripped` flag does not reset. No function in the contract clears it, so a token that has tripped stays blocked for outflows until the contract's storage is changed by other means. The breaker does not pause the token or the contract. It only blocks outflows for that token.

`get_circuit_breaker_state(token) -> CircuitBreakerState` (`queries.rs`) returns the stored state. If none has been written, it returns `window_start_ledger` set to the current ledger, `window_outflow: 0` and `tripped: false`. `CircuitBreakerState` (`types.rs`) has three fields: `window_start_ledger: u32`, `window_outflow: i128` and `tripped: bool`.

### Token lifecycle and top-up grace period

`TokenStatus` (`enums.rs`) has three variants. `get_token_status(token)` returns the stored value, and a token with no stored status reads as `Allowed`.

| Variant | Meaning |
|---------|---------|
| `Allowed` | Accepts new engagements and top-ups |
| `Deprecated(sunset_ledger: u32)` | New engagements are blocked immediately. Top-ups are blocked once the ledger is after `sunset_ledger`. |
| `Removed` | Set by `remove_allowed_token`. New engagements and top-ups panic `"TokenNotAllowed"`. |

- `deprecate_token(admin, token, sunset_ledger: u32)` (`admin.rs`) sets `Deprecated(sunset_ledger)` and emits `token_deprecated`. Any engagement creation with that token panics `"TokenDeprecated"`.
- Top-ups are still accepted while the ledger is at or before `sunset_ledger`. After that they panic `"TokenDeprecated"`.
- The status is checked only by engagement creation and top-up. Existing engagements keep settling normally.
- `add_allowed_token(admin, token)` sets the status back to `Allowed`. `remove_allowed_token(admin, token)` sets it to `Removed`.

```bash
# Admin: stop new engagements in this token now; top-ups stop after ledger 60000000
stellar contract invoke --id <CONTRACT_ID> --source admin --network testnet \
  -- deprecate_token --admin <ADMIN_ADDRESS> \
  --token <TOKEN_ADDRESS> --sunset_ledger 60000000
```

---

## Commit-Reveal Voting and the Dispute Evidence Window

A dispute runs through a fixed sequence of phases, measured in ledgers from the ledger where `raise_dispute` stored `DisputeRaisedAt`. Let `E` be `get_evidence_window()` and `C` be `get_commit_phase_ledgers()`:

```mermaid
flowchart LR
    R["raise_dispute<br/>ledger = raised_at"] --> EV["Evidence window<br/>attach_dispute_evidence<br/>while ledger < raised_at + E"]
    EV --> CM["Commit phase<br/>commit_vote<br/>ledger in [raised_at + E, raised_at + C]"]
    CM --> RV["Reveal phase<br/>reveal_vote<br/>ledger > raised_at + C and >= raised_at + E"]
    RV --> RS["Resolution<br/>a reveal brings one side to quorum"]
```

Commit and reveal both panic `"EvidenceWindowOpen"` until the evidence window has closed. If `E > C`, the commit phase is empty, and `commit_vote` can never succeed. Keep `E <= C`. The default for `E` is `0`, which means arbiters can vote immediately. The default for `C` is 60 ledgers.

If a mediator was set with a mediation period, commit and reveal also panic `"MediationInProgress"` until that period ends (see `get_engagement_mediation`).

### Enabling commit-reveal voting

Commit-reveal is a global switch. It is off by default, and `is_commit_reveal_voting_enabled() -> bool` reads it.

- `set_commit_reveal_voting(admin, enabled: bool)` (`disputes.rs`) sets the switch and emits `commit_reveal_voting_set`.
- While it is on, `cast_arbiter_vote` panics `"CommitRevealRequired"` and `cast_arbiter_split_vote` panics `"CommitRevealSplitUnsupported"`. Binary votes must go through `commit_vote` and `reveal_vote`.
- `set_commit_phase_ledgers(admin, ledgers: u32)` (`disputes.rs`) sets the length of the commit phase. A value of `0` panics `"InvalidCommitPhaseLedgers"`, because an instant commit phase cannot hide votes. `get_commit_phase_ledgers() -> u32` returns the value, default `60`.

```bash
stellar contract invoke --id <CONTRACT_ID> --source admin --network testnet \
  -- set_commit_reveal_voting --admin <ADMIN_ADDRESS> --enabled true

stellar contract invoke --id <CONTRACT_ID> --source admin --network testnet \
  -- set_commit_phase_ledgers --admin <ADMIN_ADDRESS> --ledgers 120
```

### Commit and reveal

`hash_vote_commitment(vote: bool, salt: BytesN<32>) -> BytesN<32>` (`disputes.rs`) computes `sha256(vote_byte || salt)`, where `vote_byte` is `0x01` for `true` and `0x00` for `false`. The arbiter keeps `salt` secret until the reveal.

```bash
stellar contract invoke --id <CONTRACT_ID> --network testnet \
  -- hash_vote_commitment --vote true --salt "<32_BYTE_HEX_SALT>"
```

**`commit_vote(arbiter, engagement_id, milestone_index: u32, commitment: BytesN<32>)`** (`disputes.rs`) stores the hash and reveals nothing. It requires the arbiter's auth and panics as follows:

- `"CommitRevealDisabled"`: the switch is off.
- `"unauthorized"`: the caller is neither an arbiter nor an arbiter's delegate.
- `"engagement is not active"`, or `"milestone is not in disputed status"`.
- `"EvidenceWindowOpen"`: the evidence window has not closed.
- `"ArbiterRecused"`, or `"MixedVoteModes"` when a split vote already exists for this dispute.
- `"no dispute in progress"`: no `DisputeRaisedAt` is recorded.
- `"CommitPhaseClosed"`: the ledger is after `raised_at + C`.
- `"AlreadyCommitted"`: this arbiter has already committed for this milestone.

**`reveal_vote(arbiter, engagement_id, milestone_index: u32, vote: bool, salt: BytesN<32>, rationale_hash: Option<String>)`** (`disputes.rs`) opens the commitment and counts the vote. Reveals are accepted only after the commit phase has closed. It panics as follows:

- `"CommitRevealDisabled"`, `"engagement is not active"`, `"milestone is not in disputed status"`, `"EvidenceWindowOpen"`, `"ArbiterRecused"` and `"no dispute in progress"`, as in `commit_vote`.
- `"RevealPhaseNotOpen"`: the ledger is at or before `raised_at + C`.
- `"NoVoteCommitted"`: the arbiter never committed.
- `"AlreadyRevealed"`: this commitment has already been revealed.
- `"InvalidVoteReveal"`: the recomputed `sha256(vote || salt)` does not match the stored commitment.
- `"duplicate vote"`: the arbiter already has a counted vote for this milestone.

A successful reveal adds the vote to the tally. `rationale_hash` is stored with the vote. If it is `None`, an empty string is stored. When the approve weight reaches quorum, the recruiter is paid and the dispute resolves. When the reject weight passes `total_weight - quorum`, the dispute resolves in the company's favour. Commitments that are never revealed count as no vote.

```bash
# Commit phase
stellar contract invoke --id <CONTRACT_ID> --source arbiter --network testnet \
  -- commit_vote --arbiter <ARBITER_ADDRESS> --engagement_id "ENG-TEST-001" \
  --milestone_index 0 --commitment "<32_BYTE_HEX_COMMITMENT>"

# Reveal phase, after the commit phase has closed
stellar contract invoke --id <CONTRACT_ID> --source arbiter --network testnet \
  -- reveal_vote --arbiter <ARBITER_ADDRESS> --engagement_id "ENG-TEST-001" \
  --milestone_index 0 --vote true --salt "<32_BYTE_HEX_SALT>"
```

### Dispute evidence window

Before the arbiters vote, both sides can attach evidence hashes such as an IPFS CID.

- `set_evidence_window(admin, ledgers: u32)` (`disputes.rs`) sets `E`. It emits `evidence_window_set`. `get_evidence_window() -> u32` returns the value, default `0`.
- `attach_dispute_evidence(party, engagement_id, milestone_index: u32, evidence_hash: String)` (`disputes.rs`) is allowed while the ledger is below `raised_at + E`. The party must be the company, a registered disputer, or the recruiter. The company side (including a registered disputer) writes `company_hash`. The recruiter side writes `recruiter_hash`. Each side keeps one hash per dispute, and a later call replaces the earlier one. Other callers panic `"unauthorized"`. An empty hash panics `"InvalidEvidenceHash"`. A hash longer than the maximum proof-hash length panics `"EvidenceHashTooLong"`. Attaching after the window panics `"EvidenceWindowClosed"`. Attaching to a milestone that is not disputed panics `"milestone is not in disputed status"`.
- `attach_candidate_evidence(candidate, engagement_id, milestone_index: u32, evidence_hash: String)` (`disputes.rs`) is the candidate's slot. Only the candidate configured on the engagement can call it. Otherwise it panics `"NoCandidateConfigured"` (no candidate set) or `"unauthorized"` (wrong caller). It follows the same window and hash rules.
- `get_dispute_evidence(engagement_id, milestone_index: u32) -> Option<DisputeEvidence>` (`disputes.rs`) returns the stored hashes. `DisputeEvidence` (`types.rs`) has three fields: `company_hash: Option<String>`, `recruiter_hash: Option<String>` and `candidate_hash: Option<String>`.

```bash
stellar contract invoke --id <CONTRACT_ID> --source company --network testnet \
  -- attach_dispute_evidence --party <COMPANY_ADDRESS> --engagement_id "ENG-TEST-001" \
  --milestone_index 0 --evidence_hash "ipfs://<CID>"
```

---

## Public Function Reference

### Which write function do I call?

Use this to find the state-changing call for a task. It is the write-side
counterpart of [Which query do I call?](#which-query-do-i-call). The caller
column names the address that must sign. Wherever a company or recruiter
signs, that party's registered cosigner may sign instead (see
[Cosigners](#cosigners)). Engagement, dispute and payout calls fail with
`ContractPaused` while the contract is paused. Most admin configuration
setters, the cosigner setters and the payout-token setters still work while
paused. Engagement-scoped calls also fail with `EngagementPaused` while that
engagement is quarantined.

#### Company

| I want to…                                                    | Call                                                   |
| ------------------------------------------------------------- | ------------------------------------------------------ |
| Open an engagement and fund escrow                            | `create_engagement`                                    |
| Withdraw an offer the recruiter has not accepted              | `withdraw_offer`                                       |
| Open an engagement with arbiters drawn from the admin pool    | `create_engagement_random_panel`                       |
| Register an arbiter panel to share across several engagements | `create_engagement_bundle`                             |
| Add funds to an engagement's escrow                           | `top_up_escrow`                                        |
| Pre-fund a pooled balance, or withdraw from it                | `deposit_company_balance` / `withdraw_company_balance` |
| Accept a milestone's proof and pay the recruiter              | `confirm_milestone`                                    |
| Accept several milestones in one transaction                  | `batch_confirm_milestones`                             |
| Dispute a milestone's proof                                   | `raise_dispute`                                        |
| Ask the recruiter for a replacement candidate                 | `request_replacement`                                  |
| Approve a recruiter's proposed handover to a new address      | `accept_recruiter_transfer`                            |
| Hand the company role on an engagement to another address     | `transfer_company`                                     |
| Rate the recruiter on a completed engagement                  | `rate_recruiter`                                       |
| Rate an arbiter's quality after a resolved dispute | `rate_arbiter` ([details](#arbiter-rating-after-dispute-resolution-567)) |
| Redeem accrued fee rebates                                    | `redeem_company_rebate`                                |
| Release only part of a submitted milestone | `propose_partial_confirmation`, then the recruiter calls `accept_partial_confirmation` or `reject_partial_confirmation` |
| Add or remove a team member who can confirm or dispute | `add_company_member` / `remove_company_member` |
| Let a second key act for the company                          | `set_company_cosigner`                                 |
| Stop future retainer instalments (optionally with notice)     | `cancel_retainer_future` ([details](#cancel_retainer_future))  |

#### Recruiter

| I want to…                                              | Call                                                                              |
| ------------------------------------------------------- | --------------------------------------------------------------------------------- |
| Accept an engagement offered to me                      | `accept_engagement`                                                               |
| Submit proof that a milestone is done                   | `submit_proof`                                                                    |
| Withdraw payouts credited by `pull_payouts` engagements | `claim_payouts`                                                                   |
| Submit several evidence items as one proof              | `submit_proof_root` (Merkle root)                                                 |
| Withdraw the vested part of a streamed milestone payout | `claim_streamed_payout` ([details](#streamed-milestone-payouts-466))              |
| Get paid in a different token                           | `set_recruiter_payout_token` / `clear_recruiter_payout_token` ([details](#recruiter-payout-tokens-and-the-swap-adapter-458)) |
| Hand the engagement to another recruiter address        | `propose_recruiter_transfer` (then the company calls `accept_recruiter_transfer`) |
| Let a second key act for the recruiter                  | `set_recruiter_cosigner`                                                          |
| Rate an arbiter's quality after a resolved dispute | `rate_arbiter` ([details](#arbiter-rating-after-dispute-resolution-567)) |
| Limit how many engagements I hold at once               | `set_recruiter_active_cap` ([details](#recruiter-active-engagement-caps-482))     |

#### Company or recruiter

| I want to…                                                            | Call                                                                                                                               |
| --------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------- |
| Cancel the engagement and refund unreleased escrow                    | `cancel_engagement` (both must sign)                                                                                               |
| Cancel with a negotiated split of the unreleased escrow | `propose_cancellation`, then the other side calls `accept_cancellation` |
| Settle an open dispute without arbiters | `propose_dispute_settlement`, then the other side calls `accept_dispute_settlement` |
| Change the co-recruiter fee split                                     | `propose_split_amendment`, then the other party calls `accept_split_amendment` or `reject_split_amendment`                         |
| Change this engagement's dispute window                               | `propose_dispute_window_override`, then the other party calls `accept_dispute_window_override` or `reject_dispute_window_override` |
| Force-confirm a milestone the company ignored past the confirm window | `force_confirm_milestone`                                                                                                          |
| Exit a paused engagement once the quarantine has lasted past the escape delay | `emergency_exit` ([details](#emergency_exit)) |

#### Arbiters

| I want to…                                             | Call                                                                   | Caller                |
| ------------------------------------------------------ | ---------------------------------------------------------------------- | --------------------- |
| Vote on a disputed milestone                           | `cast_arbiter_vote`                                                    | Arbiter               |
| Vote a percentage split (when split voting is enabled) | `cast_arbiter_split_vote`                                              | Arbiter               |
| Let another address vote for my slot                   | `set_arbiter_vote_delegate`                                            | Arbiter               |
| Step aside from one dispute                            | `recuse_arbiter`                                                       | Arbiter               |
| Hand my seat to a successor                            | `nominate_arbiter_successor`, then the successor calls `claim_arbiter` | Arbiter, then nominee |
| Declare a conflict of interest on an engagement        | `declare_conflict_of_interest` ([details](#conflict-of-interest-declarations--pool-suspension-711)) | Arbiter |
| Decide an escalated dispute                            | `super_arbiter_resolve`                                                | Super-arbiter         |

#### Emergency signers

| I want to…                                               | Call                                                                                  | Caller                             |
| -------------------------------------------------------- | ------------------------------------------------------------------------------------- | ---------------------------------- |
| Propose replacing an emergency signer                    | `propose_signer_rotation`, then other signers call `vote_signer_rotation`             | Emergency signer                   |
| Vote on a pending emergency signer rotation              | `vote_signer_rotation`                                                                | Emergency signer                   |
| Replace my own emergency signer address                  | `rotate_emergency_signer` ([limitation](#current-limitation-of-self-rotation))                  | Emergency signer (self)            |

#### Anyone (permissionless)

These calls take no signer. They only succeed once their on-chain condition
holds, so a keeper or either party can run them.

| I want to…                                                                             | Call                         |
| -------------------------------------------------------------------------------------- | ---------------------------- |
| Move a retention milestone from `Locked` to `Pending` after its unlock ledger          | `unlock_milestone`           |
| Pay an unlocked retainer instalment to the recruiter side                              | `claim_retainer_instalment` ([details](#claim_retainer_instalment)) |
| Recuse arbiters who missed the vote deadline, and settle the dispute on the votes cast | `enforce_vote_deadline`      |
| Send a stalled dispute to the super-arbiter                                            | `escalate_dispute`           |
| Settle an escalated dispute the super-arbiter did not decide in time                   | `resolve_escalation_timeout` |
| Forfeit a placement milestone the recruiter never proved in time                       | `trigger_no_show`            |
| Close an inactive engagement and refund the company                                    | `expire_engagement`          |
| Close an engagement once its hard deadline passes, paying `ProofSubmitted` milestones and refunding the rest | `close_engagement_at_end` ([details](#close_engagement_at_end)) |
| Apply a scheduled platform-fee change once its delay has passed | `apply_scheduled_fee` ([details](#scheduled-platform-fee-changes-541)) |
| Apply a time-locked contract upgrade                                                   | `execute_upgrade`            |
| Clear an emergency signer rotation vote after its window has passed                    | `expire_signer_rotation`     |

#### Admin

| I want to…                                    | Call                                                                                                                                                                                                             |
| --------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Initialise the contract                       | `init`                                                                                                                                                                                                           |
| Hand over the admin role                      | `nominate_admin`, then the nominee calls `claim_admin`                                                                                                                                                           |
| Halt, or resume, every state-changing call    | `pause` / `unpause`                                                                                                                                                                                              |
| Freeze, or unfreeze, a single engagement      | `pause_engagement` / `unpause_engagement`                                                                                                                                                                        |
| Delegate pause / unpause to another address   | `set_pauser` ([details](#role-based-admin-pauser-fee-manager-arbiter-pool-manager))                                                                                                                              |
| Delegate fee changes to another address       | `set_fee_manager` ([details](#role-based-admin-pauser-fee-manager-arbiter-pool-manager))                                                                                                                        |
| Delegate arbiter pool management to another address | `set_arbiter_pool_manager` ([details](#role-based-admin-pauser-fee-manager-arbiter-pool-manager)); no entry point uses it yet                                                                 |
| Set up the emergency M-of-N pause             | `set_emergency_signers`, `set_emergency_vote_window`; signers then vote with `cast_emergency_pause_vote`                                                                                                         |
| Configure (or disable) the paused-engagement escape delay                     | `set_pause_escape_ledgers` ([details](#hard-end-dates-and-the-paused-engagement-escape-hatch))                                                                                                                   |
| Require a second signer on sensitive setters  | `set_config_cosigner`, `set_sensitive_functions` ([details](#per-function-pause-and-sensitive-functions)); the cosigner approves each change with `accept_config_change`                                                                                                  |
| Pause, or resume, one state-changing entry point | `set_function_paused` ([details](#per-function-pause-and-sensitive-functions))                                                                                                                                  |
| Set platform fees                             | `set_platform_fee`, `set_fee_tiers`, `remove_fee_tier`, `waive_platform_fee`, `set_fee_rebate_bps`, `set_token_platform_fee`, `set_company_platform_fee` / `remove_company_platform_fee`                         |
| Schedule a platform-fee change that applies after a delay | `schedule_platform_fee` / `cancel_scheduled_fee` (fee manager or admin); `set_fee_change_delay` (admin) ([details](#scheduled-platform-fee-changes-541)) |
| Split fees across several treasuries          | `set_fee_treasuries` / `clear_fee_treasuries`                                                                                                                                                                    |
| Manage referrals                              | `add_referrer`, `remove_referrer`, `set_referral_discount_bps`                                                                                                                                                   |
| Control which tokens and amounts are accepted | `add_allowed_token`, `remove_allowed_token`, `set_token_allowlist_enabled`, `set_min_amount`, `set_token_min_amount`, `remove_token_min_amount`                                                                  |
| Tune timing windows                           | `set_confirm_window`, `set_dispute_window`, `set_proof_cooldown`, [`set_cooldown_rating_discount`](#rating-based-proof-cooldown-discount-470), `set_no_show_deadline_ledgers`, `set_amendment_ttl`, `set_super_arbiter_deadline`, `set_arbiter_vote_deadline` |
| Tune limits                                   | `set_max_active_per_company`, `set_max_replacements`, `set_max_active_per_recruiter` ([details](#recruiter-active-engagement-caps-482)) |
| Configure arbitration                         | `set_super_arbiter`, `set_arbiter_fee`, `set_split_voting_enabled`, `add_arbiter_pool_member`, `remove_arbiter_pool_member`, `set_bond_forfeit_bps`                                                              |
| Enable arbiter quality-rating blend into selection weight | `set_arbiter_rating_blend_enabled` ([details](#arbiter-rating-after-dispute-resolution-567)) |
| Grow or shrink one engagement's arbiter panel | `admin_add_arbiter` / `admin_remove_arbiter`                                                                                                                                                                     |
| Clear a conflict declaration made in error    | `clear_conflict_declaration` ([details](#conflict-of-interest-declarations--pool-suspension-711))                                                                                                                 |
| Keep a pool member out of new random draws    | `suspend_arbiter_pool_member` / `unsuspend_arbiter_pool_member` ([details](#conflict-of-interest-declarations--pool-suspension-711))                                                                             |
| Configure payout-token swaps                  | `set_swap_adapter` / `clear_swap_adapter` ([details](#recruiter-payout-tokens-and-the-swap-adapter-458))                                                                                                         |
| Register or remove a placement oracle         | `add_placement_oracle` / `remove_placement_oracle` ([details](#placement-oracles-667)) |
| Register, re-scope or remove an attester; withdraw its badges | `add_attester` / `remove_attester` / `revoke_attester_badges` ([details](#verification-badges-and-attesters-476-660-661)) |
| Mark a company as verified (optionally expiring) | `set_company_verified` ([details](#how-admin-and-attester-company-badges-combine)) |
| Mark a recruiter as verified                  | `set_recruiter_verified`                                                                                                                                                                                         |
| Grant a time-bounded recruiter verification | `set_recruiter_verified_until` ([details](#recruiter-verification-expiry-597)) |
| Set how long an unlocked retention milestone may go unproved | `set_retention_proof_deadline` ([details](#retention-milestone-proof-deadline-555)) |
| Configure the recency-rating half-life | `set_weighted_rating_half_life` ([details](#recency-weighted-recruiter-rating-596)) |
| Upgrade the contract                          | `set_upgrade_lock_duration`, `propose_upgrade`, then anyone calls `execute_upgrade`                                                                                                                              |
| Cancel a pending contract upgrade             | `cancel_upgrade` ([details](#cancelling-a-pending-upgrade))                                                                                                                                                     |
| Limit re-proposal of a rejected split amendment | `set_amendment_reprop_cooldown` ([details](#amendment-re-proposal-cooldown))                                                                                                                                  |
| Label the deployed version                    | `set_version`                                                                                                                                                                                                    |

### Admin & Configuration

Functions that manage contract-wide settings, admin succession, and operational state. All state-changing admin functions require the caller to authenticate as the current admin via `require_auth()`.

| Function                                            | Caller  | Purpose                                                                                                                                                                       | Panics                                                                                                                                                                                    |
| --------------------------------------------------- | ------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `set_platform_fee(admin, bps, treasury)`            | Admin   | Set platform fee in basis points (max 500 = 5%) and recipient treasury.                                                                                                       | `ContractPaused`, `NoAdmin`, `unauthorized`, `FeeTooHigh`                                                                                                                                 |
| `get_platform_fee()` → `(u32, Address)`             | Anyone  | Return current **base** `(bps, treasury)`; defaults to `(0, admin)`. Does not resolve fee tiers.                                                                              | —                                                                                                                                                                                         |
| `set_fee_tiers(admin, tiers)`                       | Admin   | Replace the fee-tier list (max 10, strictly ascending `threshold`, each `bps` ≤ base platform fee). Empty vec clears tiers.                                                   | `ContractPaused`, `NoAdmin`, `unauthorized`, `too many fee tiers`, `tier bps exceeds base platform fee`, `tier threshold must be positive`, `tiers must be sorted by ascending threshold` |
| `waive_platform_fee(admin, engagement_id)`          | Admin   | Permanently zero the platform fee for future payouts on one engagement. Overrides base fee, tiers and referral discount. Not blocked by pause. See [Fee waiver](#fee-waiver). | `NoAdmin`, `unauthorized`, `engagement not found`                                                                                                                                         |
| `is_fee_waived(engagement_id)` → `bool`             | Anyone  | Return `true` if the engagement's platform fee is waived. Unknown IDs return `false`.                                                                                         | —                                                                                                                                                                                         |
| `get_fee_tiers()` → `Vec<FeeTier>`                  | Anyone  | Return configured tiers; empty vec means flat base fee.                                                                                                                       | —                                                                                                                                                                                         |
| `set_company_platform_fee(admin, company, bps)`     | Admin   | Override the base fee rate for one company (max 500). See [Per-company fee override](#per-company-fee-override-539).                                                          | `ContractPaused`, `NoAdmin`, `unauthorized`, `FeeTooHigh`                                                                                                                                 |
| `remove_company_platform_fee(admin, company)`       | Admin   | Remove a company's override.                                                                                                                                                  | `ContractPaused`, `NoAdmin`, `unauthorized`                                                                                                                                               |
| `get_company_platform_fee(company)` → `Option<u32>` | Anyone  | Return a company's override, if any.                                                                                                                                          | —                                                                                                                                                                                         |
| `set_fee_treasuries(admin, treasuries)`             | Admin   | Split fees across weighted treasuries. See [Multiple treasuries](#multiple-treasuries-540).                                                                                   | `ContractPaused`, `NoAdmin`, `unauthorized`, `EmptyTreasuryList`, `TooManyTreasuries`, `InvalidTreasuryWeight`, `DuplicateTreasury`, `TreasuryWeightsMustSumTo10000`                      |
| `clear_fee_treasuries(admin)`                       | Admin   | Go back to the single `PlatformFee.treasury`.                                                                                                                                 | `ContractPaused`, `NoAdmin`, `unauthorized`                                                                                                                                               |
| `get_fee_treasuries()` → `Vec<(Address, u32)>`      | Anyone  | Return the weighted treasuries; empty when unset.                                                                                                                             | —                                                                                                                                                                                         |
| `set_version(admin, version)`                       | Admin   | Set a version label (max 32 chars); does not check upgrade or storage compatibility.                                                                                          | `NoAdmin`, `unauthorized`, `VersionTooLong`                                                                                                                                               |
| `set_min_amount(admin, amount)`                     | Admin   | Set minimum engagement amount in raw token units.                                                                                                                             | `NoAdmin`, `unauthorized`                                                                                                                                                                 |
| `pause(admin)`                                      | Admin   | Pause all state-changing operations.                                                                                                                                          | `NoAdmin`, `unauthorized`                                                                                                                                                                 |
| `unpause(admin)`                                    | Admin   | Resume state-changing operations.                                                                                                                                             | `NoAdmin`, `unauthorized`                                                                                                                                                                 |
| `is_paused()` → `bool`                              | Anyone  | Return `true` if contract is currently paused.                                                                                                                                | —                                                                                                                                                                                         |
| `pause_engagement(admin, engagement_id)`            | Admin   | Quarantine a single engagement, blocking its state-changing operations without halting the contract. Works even when globally paused.                                         | `NoAdmin`, `unauthorized`, `engagement not found`                                                                                                                                         |
| `unpause_engagement(admin, engagement_id)`          | Admin   | Lift the quarantine on a single engagement.                                                                                                                                   | `NoAdmin`, `unauthorized`, `engagement not found`                                                                                                                                         |
| `is_engagement_paused(engagement_id)` → `bool`      | Anyone  | Return `true` if this specific engagement is quarantined. Unknown IDs return `false`.                                                                                         | —                                                                                                                                                                                         |
| `set_due_soon_window(admin, ledgers)`               | Admin   | Set how many ledgers before a retention deadline a milestone counts as "due soon" (default 17 280 ≈ 1 day).                                                                   | `NoAdmin`, `unauthorized`, `InvalidDueSoonWindow`                                                                                                                                         |
| `nominate_admin(current_admin, new_admin)`          | Admin   | Nominate an admin successor. The nominee must call `claim_admin` to finalize.                                                                                                 | `ContractPaused`, `NoAdmin`, `unauthorized`                                                                                                                                               |
| `claim_admin(nominee)`                              | Nominee | Claim admin rights after nomination.                                                                                                                                          | `ContractPaused`, `no pending admin nomination`, `unauthorized`                                                                                                                           |
| `get_pending_admin()` → `Option<Address>`           | Anyone  | Return the pending admin nominee, if any.                                                                                                                                     | —                                                                                                                                                                                         |
| `set_proof_cooldown(admin, ledgers)`                | Admin   | Set minimum ledger gap between proof resubmissions on the same milestone. Works even when paused.                                                                             | `contract not initialised`, `unauthorized`                                                                                                                                                |
| `cancel_upgrade(admin)`                             | Admin   | Drop the pending upgrade proposal and its veto votes before execution. Works before or after the time-lock. Not blocked by pause. Emits `upgrade_cancelled`. See [Contract Upgrades](#contract-upgrades). | `NoAdmin`, `unauthorized`, `StorageSchemaOutdated`, `no pending upgrade` |
| `set_amendment_reprop_cooldown(admin, ledgers)`     | Admin   | Set the ledgers a proposer must wait after a rejected split amendment before re-proposing. Default `0`. See [Amendment Re-proposal Cooldown](#amendment-re-proposal-cooldown). | `NoAdmin`, `unauthorized`, `admin not initialized` |
| `get_amendment_reprop_cooldown()` → `u32`           | Anyone  | Return the split-amendment re-proposal cooldown in ledgers.                                                                                                                  | —                 |

Additional admin functions (documented elsewhere): `init`, `renounce_admin`, `set_ledgers_per_day`, `set_max_retention_days`, `set_max_milestones`, `set_inactivity_timeout_ledgers`, `set_storage_ttl_extend_to`, `set_confirm_window`, `set_dispute_window`, `set_max_proof_hash_length`, `set_arbiter_fee`, `set_amendment_ttl`, `set_upgrade_lock_duration`, `propose_upgrade`, `add_allowed_token`, `remove_allowed_token`, `set_token_allowlist_enabled`.

### Role-Based Admin (Pauser, Fee Manager, Arbiter Pool Manager)

The admin can delegate three narrow powers to separate addresses, so those
operations do not need the admin key. Each role holds one optional address.
Roles are stored apart from the admin address, and only the main admin can set
or clear them. A role holder cannot change roles or pass them on.

| Role                 | Setter / getter                                                                 | Role holder may call                                                                                          |
| -------------------- | ------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------- |
| Pauser               | `set_pauser` / `get_pauser`                                                     | `pause`, `unpause`, `pause_engagement`, `unpause_engagement`                                                  |
| Fee manager          | `set_fee_manager` / `get_fee_manager`                                           | `set_platform_fee`, `schedule_platform_fee`, `cancel_scheduled_fee`                                           |
| Arbiter pool manager | `set_arbiter_pool_manager` / `get_arbiter_pool_manager`                         | Nothing yet. No entry point checks this role (see [note below](#role-based-admin-pauser-fee-manager-arbiter-pool-manager)). |

Every other admin function stays admin-only. Examples: `set_function_paused`,
`set_fee_tiers`, `waive_platform_fee`, `set_fee_treasuries`,
`add_arbiter_pool_member`, `remove_arbiter_pool_member`,
`unsuspend_arbiter_pool_member`.

#### Role setters and getters

| Function                                                    | Caller  | Purpose                                                                                                                                                                                  | Panics                       |
| ----------------------------------------------------------- | ------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------- |
| `set_pauser(admin, pauser: Option<Address>)`                | Admin   | Set the pauser, or pass `None` to clear it. Emits `pauser_set` with the address, or `pauser_cleared`. Works while paused.                                                               | `NoAdmin`, `unauthorized`    |
| `get_pauser()` → `Option<Address>`                          | Anyone  | Return the dedicated pauser, or `None` if the admin is the only authority.                                                                                                              | —                            |
| `set_fee_manager(admin, fee_manager: Option<Address>)`      | Admin   | Set the fee manager, or pass `None` to clear it. Emits `fee_manager_set` with the address, or `fee_manager_cleared`. Works while paused.                                                | `NoAdmin`, `unauthorized`    |
| `get_fee_manager()` → `Option<Address>`                     | Anyone  | Return the dedicated fee manager, or `None` if the admin is the only authority.                                                                                                          | —                            |
| `set_arbiter_pool_manager(admin, manager: Option<Address>)` | Admin   | Set the arbiter pool manager, or pass `None` to clear it. Emits `arbiter_pool_manager_set` with the address, or `arbiter_pool_manager_cleared`. Works while paused.                     | `NoAdmin`, `unauthorized`    |
| `get_arbiter_pool_manager()` → `Option<Address>`            | Anyone  | Return the dedicated arbiter pool manager, or `None` if none is set.                                                                                                                    | —                            |

#### Role-gated functions

| Role                 | Function                                                  | Caller                 | Panics                                                                                          |
| -------------------- | --------------------------------------------------------- | ---------------------- | ----------------------------------------------------------------------------------------------- |
| Pauser               | `pause(caller)`                                           | Pauser or admin        | `NoAdmin`, `unauthorized`                                                                       |
| Pauser               | `unpause(caller)`                                         | Pauser or admin        | `NoAdmin`, `unauthorized`                                                                       |
| Pauser               | `pause_engagement(caller, engagement_id, reason)`         | Pauser or admin        | `NoAdmin`, `unauthorized`, `engagement not found`, `EmptyPauseReason`, `PauseReasonTooLong`      |
| Pauser               | `unpause_engagement(caller, engagement_id)`               | Pauser or admin        | `NoAdmin`, `unauthorized`, `engagement not found`                                               |
| Fee manager          | `set_platform_fee(caller, bps, treasury)`                 | Fee manager or admin   | `ContractPaused`, `NoAdmin`, `unauthorized`, `FeeTooHigh`                                       |
| Fee manager          | `schedule_platform_fee(caller, bps, treasury)`            | Fee manager or admin   | `ContractPaused`, `NoAdmin`, `unauthorized`, `FeeTooHigh`                                       |
| Fee manager          | `cancel_scheduled_fee(caller)`                            | Fee manager or admin   | `NoAdmin`, `unauthorized`, `NoScheduledFee`                                                     |

#### How the roles behave

- **The admin keeps access.** A role adds an authorized signer. The main admin
  can still call every role-gated function, whether or not a role is set.
- **Callers must sign.** The role check runs after `require_auth()`. An unsigned
  call fails at the host level, not with `unauthorized`.
- **Setting a role replaces it.** Each role holds one address. Setting a new
  one removes the previous holder's access immediately.
- **`None` clears a role.** After clearing, only the main admin passes the role
  check.
- **Global pause.** The three setters, `pause`, `unpause`, `pause_engagement`,
  `unpause_engagement`, `cancel_scheduled_fee`, `apply_scheduled_fee` and
  `set_fee_change_delay` still work while the contract is paused. `set_platform_fee` and `schedule_platform_fee` fail with
  `ContractPaused`.
- **Admin transfer.** Roles are stored separately from the admin address.
  `nominate_admin` and `claim_admin` do not change them, so existing role
  holders keep their access after a handover. The new admin can replace or clear
  them. The previous admin loses the ability to change roles when `claim_admin`
  completes. See [Admin & Configuration](#admin--configuration).
- **`renounce_admin` is not in the current source.** The README mentions it in
  several places, but no such function exists in `contracts/hiresettle`, and
  nothing sets the `AdminRenounced` flag. The `NoAdmin` branch in the role
  guards is therefore unreachable today. If the admin were renounced, a
  dedicated pauser or fee manager would keep working, while the admin and all
  other callers would get `NoAdmin`.
- **The arbiter pool manager has no effect yet.** No entry point calls the
  arbiter-pool-manager guard. Pool membership functions still require the admin.
  Setting this role stores the address and emits its events, but grants no
  authority.

### Versioning & Backwards Compatibility

`set_version` stores a version string for identification; it is only a label. It
does not validate the WASM, check compatibility, or migrate contract state. An
`execute_upgrade` replaces the contract code but does not automatically transform
existing stored records. New WASM must continue to read records written by prior
versions, including `Engagement` and `Milestone` values. Treat changes to their
stored representation or field types as potentially incompatible, and provide
and verify an explicit migration before deploying such a change. Deployment and
upgrade procedures will be documented in `DEPLOYMENT.md` when that guide exists.

### Engagement Lifecycle

`create_engagement`, `accept_engagement`, `withdraw_offer`, `unlock_milestone`, `notify_milestone_due_soon`, `submit_proof`, `submit_proof_root`, `confirm_milestone`, `batch_confirm_milestones`, `force_confirm_milestone`, `raise_dispute`, `cast_arbiter_vote`, `request_replacement`, `cancel_engagement`, `top_up_escrow`, `request_early_exit`, `accept_early_exit`, `reject_early_exit`, `expire_engagement`, `propose_recruiter_transfer`, `accept_recruiter_transfer`, `claim_payouts`

### Multi-Item Proof (Merkle Root)

`submit_proof` records one proof hash per milestone. When a milestone is backed
by several documents, the recruiter can instead call
`submit_proof_root(recruiter, engagement_id, milestone_index, merkle_root, leaf_count)` with
the root of a Merkle tree built off-chain over those documents (issue #486).
`leaf_count` is the number of documents the tree commits to; a `Shortlist`
milestone (issue #754) panics with `ShortlistTooFewCandidates` unless it is at
least the milestone's required count.

- **Tree format.** Each leaf is the 32-byte `sha256` of one evidence item. Each
  parent is `sha256(min(a, b) || max(a, b))`: the two children are sorted
  before hashing, so a proof is just the list of sibling hashes, with no
  left/right flags. A one-item set has the leaf itself as its root.
- **Same lifecycle.** `submit_proof_root` goes through the same checks,
  resubmission cooldown and `Pending → ProofSubmitted` transition as
  `submit_proof`. The milestone's `proof_hash` becomes `"merkle:"` followed by
  the root in hex, so confirmation, disputes and replacements work unchanged.
- **Verification.** `verify_proof_inclusion(engagement_id, milestone_index, leaf, proof)`
  is permissionless and read-only. It returns `true` only if `leaf` plus the
  sibling path `proof` (at most 32 hashes) recomputes the milestone's committed
  root. `get_proof_merkle_root` returns that root.
- **Replacement.** A root stops counting as soon as the milestone's proof
  changes. That happens on a plain `submit_proof` resubmission, a rejected
  dispute or a replacement request. After that, both queries return
  `None` / `false`.

### Recruiter Transfer

The recruiter role on an engagement can be handed to a new address through a
two-step **propose → accept** flow, so the outgoing recruiter cannot unilaterally
redirect future payouts and the company must consent to the replacement.

1. **Propose** — the current recruiter (or the recruiter's registered cosigner)
   calls `propose_recruiter_transfer(recruiter, engagement_id, new_recruiter)`.
   This records `new_recruiter` as a _pending_ transfer but leaves
   `engagement.recruiter` unchanged: until the proposal is accepted, all payouts
   and ratings still follow the original recruiter.
2. **Accept** — the engagement's company (or the company's registered cosigner)
   calls `accept_recruiter_transfer(company, engagement_id)`. Only then does the
   pending address become the engagement's recruiter.

Both steps require the engagement to be `Active` or `ReplacementRequested`, and
both respect the contract-wide pause and the per-engagement quarantine guards
(see [Per-Engagement Pause](#per-engagement-pause-quarantine)).

On acceptance the contract changes the engagement as follows:

- Sets `engagement.recruiter` to the proposed address, so all future milestone
  payouts and completion-time [feedback ratings](#feedback-ratings) are credited
  to the new recruiter.
- Updates `engagement.last_activity_ledger` to the current ledger sequence.
- Removes the pending `ProposedRecruiterTransfer(engagement_id)` record.
- Emits `("recruiter_transferred", engagement_id)` with
  `(old_recruiter, new_recruiter)`.

Because the proposal is stored per engagement, only one transfer can be pending
at a time; a later `propose_recruiter_transfer` call overwrites the pending
address before it is accepted (no proposal event is emitted until acceptance).
See the [role-transfer error entries](#role-transfer--cosigner) for the failure
modes.

| Function                                                              | Caller                                     | Purpose                                                                                                     | Panics                                                                                                            |
| --------------------------------------------------------------------- | ------------------------------------------ | ----------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------- |
| `propose_recruiter_transfer(recruiter, engagement_id, new_recruiter)` | Current recruiter (or recruiter co-signer) | Record `new_recruiter` as the pending recruiter for the engagement. Does not change payouts until accepted. | `ContractPaused`, `EngagementPaused`, `unauthorized`, `engagement is not active`                                  |
| `accept_recruiter_transfer(company, engagement_id)`                   | Company (or company co-signer)             | Promote the pending recruiter to `engagement.recruiter` and emit `recruiter_transferred`.                   | `ContractPaused`, `EngagementPaused`, `unauthorized`, `engagement is not active`, `no pending recruiter transfer` |

### Per-Engagement Pause (Quarantine)

Beyond the contract-wide `pause` / `unpause`, an admin can freeze a **single**
engagement with `pause_engagement(admin, engagement_id)`. This lets an admin
quarantine one problematic engagement without halting every other engagement in
the contract.

While an engagement is quarantined, every lifecycle call for that ID is rejected
with `EngagementPaused`: milestone unlock, proof submission, confirmation
(including `batch_confirm_milestones` and `force_confirm_milestone`), disputes
and arbiter voting, escalation, replacements, amendments, milestone extensions,
role transfers, escrow top-ups, early exit, cancellation, and expiry.

Deliberately still permitted:

- **Read-only queries** — quarantine must not blind indexers or the parties to
  the engagement's own state.
- **`admin_replace_arbiter`** — an engagement is frequently quarantined _because_
  its arbiter panel is the problem, so the admin keeps the tool to fix it.
- **`pause_engagement` / `unpause_engagement`** themselves, so the admin can
  always lift the freeze — including while the contract is globally paused,
  which is exactly when triage is needed.

The two pause mechanisms are orthogonal and both must pass for a call to
proceed: an engagement can be quarantined while the contract runs normally, and
calling `unpause` on the contract does **not** lift a per-engagement quarantine.

#### Interaction with the global pause

The two mechanisms are tracked in **separate storage flags** and enforced by two
independent guards — `assert_not_paused` for the contract-wide pause and
`assert_engagement_not_paused` for the quarantine (see `lib.rs`). A
state-changing call must clear **both** guards to proceed; they are an **AND**,
not an OR.

Because they are independent, neither pause clears the other:

- `unpause(admin)` — the contract-wide resume **does not** lift a per-engagement
  quarantine. An engagement quarantined before the contract was paused stays
  quarantined after the contract is resumed; its lifecycle calls keep failing
  with `EngagementPaused` until `unpause_engagement` is called for that ID.
- `unpause_engagement(admin, engagement_id)` — lifting a single engagement's
  quarantine **does not** resume a globally paused contract. While the whole
  contract is paused, that engagement's calls still fail with `ContractPaused`
  regardless of its own quarantine state.

The combined effect for any given engagement:

| Global pause | Engagement quarantine | State-changing call                                      |
| ------------ | --------------------- | -------------------------------------------------------- |
| off          | off                   | proceeds                                                 |
| off          | on                    | rejected — `EngagementPaused`                            |
| on           | off                   | rejected — `ContractPaused`                              |
| on           | on                    | rejected — `ContractPaused` (global guard checked first) |

**Example.** An admin quarantines `ENG-42` with `pause_engagement` while the
contract is running, then later pauses the whole contract with `pause` for
maintenance:

1. `pause_engagement(admin, "ENG-42")` → `is_engagement_paused("ENG-42")` is
   `true`, while `is_paused()` is still `false`.
2. `pause(admin)` → `is_paused()` becomes `true`; `ENG-42` remains quarantined.
3. A lifecycle call on `ENG-42` now fails with `ContractPaused` (the global guard
   is checked before the engagement guard).
4. `unpause(admin)` → `is_paused()` is `false` again, **but** `ENG-42` is still
   quarantined, so its calls still fail with `EngagementPaused`.
5. `unpause_engagement(admin, "ENG-42")` → quarantine lifted; lifecycle calls on
   `ENG-42` proceed normally.

To check ahead of a write, query both `is_paused()` and
`is_engagement_paused(engagement_id)` — a call is only accepted when **both**
return `false`.

### Per-Function Pause and Sensitive Functions

Two admin features identify contract entry points by a numeric `u32` `fn_id`
(defined in `constants.rs`):

- **Per-function pause** (issue #589) halts one state-changing entry point and
  leaves the rest of the contract running.
- **Sensitive functions** (issue #473) mark admin setters that need a second
  signer, the config cosigner, before they take effect.

The two id ranges are disjoint, so one id never means both.

#### `fn_id` map

Per-function pause ids (`set_function_paused`):

| `fn_id` | Constant                      | Entry points it pauses                                                                                                                             |
| ------- | ----------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------- |
| 10      | `FN_CREATE_ENGAGEMENT`        | `create_engagement`, `create_engagement_payment_plan`, `create_open_engagement`, `create_engagement_random_panel`, `create_category_panel`         |
| 11      | `FN_CONFIRM_MILESTONE`        | `confirm_milestone`, `confirm_milestone_with_note`, `oracle_confirm_milestone`                                                                     |
| 12      | `FN_BATCH_CONFIRM_MILESTONES` | `batch_confirm_milestones`                                                                                                                         |
| 13      | `FN_RAISE_DISPUTE`            | `raise_dispute`, `raise_dispute_with_category`, `batch_raise_dispute`                                                                              |
| 14      | `FN_SUBMIT_PROOF`             | `submit_proof`, `submit_proof_with_candidate`                                                                                                      |
| 15      | `FN_CANCEL_ENGAGEMENT`        | `cancel_engagement`, `cancel_engagement_with_reason`                                                                                               |
| 16      | `FN_TOP_UP_ESCROW`            | `top_up_escrow`, `top_up_escrow_from_pool`                                                                                                         |
| 17      | `FN_UNLOCK_MILESTONE`         | `unlock_milestone`                                                                                                                                 |

Sensitive setter ids (`set_sensitive_functions`):

| `fn_id` | Constant                         | Setter that is deferred                                |
| ------- | -------------------------------- | ------------------------------------------------------ |
| 0       | `FN_CONFIG_CHANGE_NOOP`          | None. Bare `propose_config_change`; accepting it applies nothing. |
| 1       | `FN_SET_PLATFORM_FEE`            | `set_platform_fee`                                     |
| 2       | `FN_SET_TOKEN_ALLOWLIST_ENABLED` | `set_token_allowlist_enabled`                          |
| 3       | `FN_SET_REFERRAL_DISCOUNT_BPS`   | `set_referral_discount_bps`                            |
| 4       | `FN_SET_ARBITER_FEE`             | `set_arbiter_fee`                                      |
| 5       | `FN_SET_MIN_AMOUNT`              | `set_min_amount`                                       |
| 6       | `FN_SET_FEE_REBATE_BPS`          | `set_fee_rebate_bps`                                   |
| 7       | `FN_RECOVER_STRAY_TOKENS`        | `recover_stray_tokens`                                 |
| 18      | `FN_SET_TOKEN_OUTFLOW_LIMIT`     | `set_token_outflow_limit`                              |

Entry points without a pause id, such as `submit_proof_root`,
`propose_partial_confirmation` and `force_confirm_milestone`, are not affected by
`set_function_paused`. They are still covered by the global and per-engagement
pauses.

#### Per-function pause

- `set_function_paused(admin, fn_id, paused)` (Admin; `admin` must authenticate).
  Panics with `NoAdmin` if admin has been renounced and `unauthorized` for any
  other caller. It is not blocked by the global pause, so it works while the
  contract is paused. `paused = false` clears the flag. Emits
  `function_pause_set` with `(fn_id, paused)`. Any `u32` is accepted; an id that
  matches no entry point has no effect.
- `is_function_paused(fn_id)` → `bool` (anyone). Defaults to `false`.
  Read-only queries never check this flag.

#### Precedence

A guarded state-changing call checks three pauses in this order. The first one
that is active decides the panic:

1. **Global pause**: `assert_not_paused`, which panics with `ContractPaused`.
2. **Per-function pause**: `assert_function_not_paused`, which panics with
   `FunctionPaused`.
3. **Per-engagement quarantine**: `assert_engagement_not_paused`, which panics
   with `EngagementPaused`.

The checks are an AND. A call proceeds only when all three are clear. Clearing
one pause never clears another. See
[Interaction with the global pause](#interaction-with-the-global-pause) for
how the global and per-engagement pauses combine.

`raise_dispute` and `batch_raise_dispute` (and `raise_dispute_with_category`,
which calls `raise_dispute`) do not call the global guard. They check the
per-engagement quarantine first, then the per-function pause, so `pause()` does
not stop them. Check `pause` state yourself before relying on it for disputes.

#### Sensitive functions and the config cosigner

`set_sensitive_functions(admin, fn_ids)` (Admin) replaces the whole list. It is
not blocked by the global pause. Emits `sensitive_functions_set` with the list
length. `get_sensitive_functions()` (anyone) returns the list as `Vec<u32>`, or an
empty list if none has been set.

A listed setter takes effect only when a config cosigner is set with
`set_config_cosigner(admin, Some(cosigner))`. With no cosigner, every setter
applies immediately, whatever the list contains. With a cosigner, a listed
setter runs its own checks first (the global pause, admin or fee-manager auth,
value validation). It then stores a pending change proposed by the admin and
returns without applying it. `recover_stray_tokens` returns `0` in that case.

The flow after that:

1. The pending change can be read with `get_pending_config_change(change_id)`.
   It expires `config_change_ttl` ledgers after proposal. The default is
   17,280 ledgers, about one day. Change it with `set_config_change_ttl`.
2. `accept_config_change(signer, change_id)` applies the change. `signer` must
   authenticate. When a cosigner is set, only the cosigner may accept. Otherwise
   the proposer may. Panics with `unauthorized`, `no pending config change`,
   `ConfigChangeExpired` or `ConfigChangeCancelled`. Applying the change does not
   run the setter's checks again, and `accept_config_change` is not blocked by
   the global pause.
3. `cancel_config_change(proposer, change_id)` cancels a pending change. Only the
   proposer may cancel. A cancelled change stays readable with `cancelled = true`
   but can no longer be accepted.

`propose_config_change(admin)` opens a bare proposal with `fn_id` `0`. Accepting
it applies nothing.

### Emergency Multi-Sig Pause (#474)

The contract supports an M-of-N emergency pause mechanism that allows a configured set of emergency signers to trigger a pause **without admin approval**. This is designed for rapid response to security incidents or urgent situations where the admin may be unavailable.

#### How It Works

1. **Admin configures the signer set**: The admin calls `set_emergency_signers(admin, signers, threshold)` to designate the M-of-N signers and their voting threshold.
   - `signers`: A vector of addresses authorized to cast emergency pause votes.
   - `threshold`: The number of distinct signers required to trigger a pause (M-of-N).
   - Duplicate addresses are rejected.
   - The threshold must be `≥ 1` and `≤ signers.len()`.

2. **Signers cast votes**: Any configured signer calls `cast_emergency_pause_vote(signer, engagement_id)`.
   - Pass `engagement_id: None` to vote for a **global contract pause**.
   - Pass `engagement_id: Some("ENG-123")` to vote for a **per-engagement pause** (quarantine).
   - Each signer may vote once per vote window (default: 1,728 ledgers ≈ 2 hours).
   - Duplicate votes from the same signer are rejected with `"already voted"`.

3. **Automatic pause when threshold is reached**: Once `threshold` distinct signers have voted within the vote window, the pause is triggered automatically:
   - **Global pause**: Sets the contract-wide pause flag (`is_paused()` returns `true`). Equivalent to `pause(admin)`.
   - **Per-engagement pause**: Sets the engagement's quarantine flag (`is_engagement_paused(engagement_id)` returns `true`). Equivalent to `pause_engagement(admin, engagement_id)`.
   - The vote tally is then reset.

4. **Vote window expiry**: If the threshold is not reached within the vote window, the tally expires and resets. The vote window is configurable by the admin via `set_emergency_vote_window(admin, ledgers)` (default: 1,728 ledgers ≈ 2 hours).

5. **Only the admin can unpause**: Emergency signers can **only** trigger pauses. The admin must call `unpause(admin)` or `unpause_engagement(admin, engagement_id)` to lift the pause. Emergency signers cannot reverse their own action.

#### Configuration

| Function                                           | Description                                                                                            |
| -------------------------------------------------- | ------------------------------------------------------------------------------------------------------ |
| `set_emergency_signers(admin, signers, threshold)` | Configure the M-of-N signer set. Clears any in-flight tallies. Emits `emergency_signers_set`.          |
| `set_emergency_vote_window(admin, ledgers)`        | Set the vote window duration in ledgers (default: 1,728 ≈ 2 hours). Emits `emergency_vote_window_set`. |
| `get_emergency_signers()`                          | Returns `(signers, threshold)`; empty vec and `0` when unset. Does not return the vote window. See [Emergency Signer Rotation](#emergency-signer-rotation). |

#### Voting

| Function                                           | Description                                                                                                    |
| -------------------------------------------------- | -------------------------------------------------------------------------------------------------------------- |
| `cast_emergency_pause_vote(signer, engagement_id)` | Cast an emergency pause vote. When threshold is reached, triggers pause and emits `emergency_pause_triggered`. |

#### Events

| Event                       | Topics          | Payload                              | Trigger                                                 |
| --------------------------- | --------------- | ------------------------------------ | ------------------------------------------------------- |
| `emergency_signers_set`     | —               | `(signers.len(), threshold)`         | `set_emergency_signers`                                 |
| `emergency_vote_window_set` | —               | `ledgers`                            | `set_emergency_vote_window`                             |
| `emergency_pause_vote`      | —               | `(signer, current_votes, threshold)` | `cast_emergency_pause_vote` (threshold not yet reached) |
| `emergency_pause_triggered` | —               | `(tally_key_id, threshold)`          | `cast_emergency_pause_vote` (threshold reached)         |
| `paused`                    | —               | `signer`                             | Emergency global pause triggered                        |
| `engagement_paused`         | `engagement_id` | `(signer, reason)`                   | Emergency per-engagement pause triggered                |

**Example:**

```rust
// Admin configures 3 signers with a 2-of-3 threshold
client.set_emergency_signers(&admin, &vec![&env, signer1, signer2, signer3], &2);

// Signer 1 votes for a global pause
client.cast_emergency_pause_vote(&signer1, &None);
// Not paused yet — only 1 of 2 votes

// Signer 2 votes for a global pause
client.cast_emergency_pause_vote(&signer2, &None);
// Threshold reached — contract is now paused

// Admin must unpause
client.unpause(&admin);
```

**Security considerations:**

- Emergency signers should be distinct from the admin and each other.
- The signer set is typically a cold multisig or a set of trusted guardians.
- Once configured, emergency signers can pause the contract or any engagement without admin approval, so choose signers carefully.
- The vote window should be short enough to prevent vote manipulation but long enough for M signers to coordinate.

### Emergency Signer Rotation

The emergency signer set from [Emergency Multi-Sig Pause](#emergency-multi-sig-pause-474)
can be changed on-chain without redeploying. Two paths exist, and they differ in
who must agree:

| | M-of-N rotation | Self-rotation |
| --- | --- | --- |
| Entry points | `propose_signer_rotation`, then `vote_signer_rotation` | `rotate_emergency_signer` |
| Who authorizes | The proposer and enough other signers to reach `threshold` | The signer being replaced, alone |
| Scope | One rotation at a time, for any `old_signer` → `new_signer` pair | One tally per `(current_signer, new_signer)` pair |
| Admin role | Admin can cancel an in-flight vote with `cancel_signer_rotation` | None |
| Executes when | A vote brings the count to `threshold` | Its tally reaches `threshold` (see [limitation](#current-limitation-of-self-rotation)) |

Both paths replace the address in place: the new signer takes the old signer's
slot, so the set size and `threshold` do not change.

#### M-of-N rotation flow

```mermaid
sequenceDiagram
    participant S1 as Signer 1 (proposer)
    participant S2 as Signer 2
    participant K as Anyone (keeper)
    participant C as Contract

    S1->>C: propose_signer_rotation(S1, S3, N)
    C-->>C: require_auth(S1); S1 and S3 in set; N not in set; no active vote
    C-->>S1: signer_rotation_proposed (vote count 1 from S1)

    alt threshold reached within window
        S2->>C: vote_signer_rotation(S2)
        C-->>C: require_auth(S2); S2 in set; window open; S2 not yet voted
        C-->>C: count = 2 >= threshold: S3 replaced by N, vote cleared
        C-->>S2: signer_rotation_executed(S3, N, 2)
    else window elapsed first
        K->>C: expire_signer_rotation()
        C-->>K: signer_rotation_expired(S3, N, 1)
    end
```

#### Threshold, window and expiry

- **Threshold.** The `threshold` set by `set_emergency_signers`. The proposer's
  call records the first vote. Proposing never executes the rotation, even when
  `threshold` is `1`; a later `vote_signer_rotation` call is what executes it.
- **Vote window.** `vote_window_ledgers` from the signer config, set by
  `set_emergency_vote_window` (default 1,728 ledgers ≈ 2 hours). A vote is accepted
  while `current_ledger <= started_at_ledger + vote_window_ledgers`.
- **Expiry.** After the window, `vote_signer_rotation` panics with
  `vote window expired`. That panic also rolls back the cleanup it attempted, so the
  stale vote stays in storage until anyone calls `expire_signer_rotation`, which is
  permissionless and succeeds once `current_ledger > started_at_ledger + vote_window_ledgers`.
  Only then can a new `propose_signer_rotation` start. The admin can also clear a
  live vote at any time with `cancel_signer_rotation`.
- **Self-rotation window.** `rotate_emergency_signer` uses the same window. If the
  window has passed when the signer calls again, its tally restarts from zero.

#### Current limitation of self-rotation

`rotate_emergency_signer` records only the calling signer in its tally. The
per-pair tally therefore never holds more than one vote, and a second call with the
same pair panics with `already voted`. The tally reaches `threshold` only when
`threshold` is `1`. For `threshold` ≥ 2, the call never executes a replacement.
Use `propose_signer_rotation` / `vote_signer_rotation` for any rotation when
`threshold` ≥ 2.

#### Function reference

| Function | Caller | Panics |
| --- | --- | --- |
| `propose_signer_rotation(proposer, old_signer, new_signer)` | Emergency signer (`proposer`) | `emergency signers not configured`, `proposer not in emergency signer set`, `old signer not in emergency signer set`, `new signer already in emergency signer set`, `signer rotation vote already in progress` |
| `vote_signer_rotation(voter)` | Emergency signer | `emergency signers not configured`, `no active signer rotation vote`, `voter not in emergency signer set`, `vote window expired`, `already voted` |
| `cancel_signer_rotation(admin)` | Admin | `NoAdmin` (admin renounced), `unauthorized` (not the admin), `no active signer rotation vote` |
| `expire_signer_rotation()` | Anyone | `emergency signers not configured`, `no active signer rotation vote`, `vote window not yet expired` |
| `rotate_emergency_signer(current_signer, new_signer)` | Emergency signer (`current_signer`) | `no emergency signers`, `unauthorized` (caller not in set), `DuplicateEmergencySigner`, `already voted` |
| `get_signer_rotation_vote()` → `Option<(Address, Address, Vec<Address>, u32)>` | Anyone | None |
| `get_emergency_signers()` → `(Vec<Address>, u32)` | Anyone | None |

Each state-changing call requires auth from its named caller via `require_auth()`
before any other check, so a missing signature fails before the panics above.
`cancel_signer_rotation` checks auth, then the admin role, then the active vote.

#### Events

| Event | Payload | Emitted by |
| --- | --- | --- |
| `signer_rotation_proposed` | `(proposer, old_signer, new_signer)` | `propose_signer_rotation` |
| `signer_rotation_vote_cast` | `(voter, vote_count)` | `vote_signer_rotation` (before the threshold check) |
| `signer_rotation_executed` | `(old_signer, new_signer, vote_count)` | `vote_signer_rotation` when threshold is reached |
| `signer_rotation_cancelled` | `(old_signer, new_signer)` | `cancel_signer_rotation` |
| `signer_rotation_expired` | `(old_signer, new_signer, voter_count)` | `expire_signer_rotation` |
| `emergency_signer_rotation_vote` | `(current_signer, new_signer, vote_count, threshold)` | `rotate_emergency_signer` (threshold not reached) |
| `emergency_signer_rotated` | `(current_signer, new_signer)` | `rotate_emergency_signer` (threshold reached) |

### Milestone Due-Soon Notifications

Soroban contracts cannot schedule their own work, so the due-soon signal follows
the same permissionless-keeper shape as `unlock_milestone` and
`escalate_dispute`. Once a `Locked` retention milestone is within
`get_due_soon_window()` ledgers of its `valid_after_ledger`, anyone may call
`notify_milestone_due_soon(engagement_id, milestone_index)` to emit a
`milestone_due_soon` event. Off-chain notification services subscribe to that
single event stream instead of polling `ledgers_until_unlock` for every locked
milestone.

The event fires **at most once per deadline** — a second call panics with
`DueSoonAlreadyNotified`. The record is cleared whenever the deadline itself
moves (an accepted milestone extension, or a replacement restarting the
retention timer) or the milestone unlocks, so a rescheduled milestone is
announced again for its new deadline. Use `is_milestone_due_soon` to test the
window condition and `is_milestone_due_soon_notified` to skip milestones that
have already been announced.

The call deliberately does **not** touch `last_activity_ledger`: a notification
is not engagement activity, and bumping it would let a keeper postpone
`expire_engagement` indefinitely.

### Engagement Tags

Engagements can be labelled with free-form string tags so off-chain tooling can
group and filter them (e.g. by client, role, or campaign). Tags are managed by
the engagement's **company** (or its registered co-signer) and are only ever read
by the tag-based queries — they do not affect escrow, payments, or lifecycle.

**Limits** (enforced when the engagement is created via `config.tags`):

- **Max tags per engagement: 10** — creating with more panics `TooManyTags`.
- **Max tag length: 32 characters** — a longer tag panics `TagTooLong`; a
  zero-length tag panics `TagEmpty`.
- Tags are de-duplicated at creation, so a repeated tag lists the engagement once
  in its index.

These bounds exist so storage stays predictable regardless of caller input. The
cap is checked at creation time; `add_engagement_tag` appends to a tag's
engagement index without re-checking the per-engagement cap.

| Function                                                       | Caller                 | Purpose                                                                                 | Panics                                 |
| -------------------------------------------------------------- | ---------------------- | --------------------------------------------------------------------------------------- | -------------------------------------- |
| `add_engagement_tag(company, engagement_id, tag)`              | Company (or co-signer) | Add `engagement_id` to a tag's index. Duplicate tags are silently ignored.              | `unauthorized`, `engagement not found` |
| `remove_engagement_tag(company, engagement_id, tag)`           | Company (or co-signer) | Remove `engagement_id` from a tag's index. No-op if the tag was not present.            | `unauthorized`, `engagement not found` |
| `get_engagements_by_tag(tag, page, page_size)` → `Vec<String>` | Anyone                 | Paginated engagement IDs tagged with `tag`. Out-of-range pages return an empty vec.     | —                                      |
| `get_engagement_tag_count(tag)` → `u32`                        | Anyone                 | Total number of engagements tagged with `tag`. Returns `0` for a tag no engagement has. | —                                      |

`get_engagement_tag_count` is the companion to `get_engagements_by_tag` for
sizing pagination: pass the same `tag` to both to know how many pages to fetch.

### Amendments

`propose_amendment`, `accept_amendment`, `reject_amendment`, `withdraw_amendment_proposal`

### Cosigners

`set_company_cosigner`, `get_company_cosigner`, `set_recruiter_cosigner`, `get_recruiter_cosigner`

See [Cosigners](#cosigners) for the full authorization-delegation flow.

### Arbiter Succession

`nominate_arbiter_successor`, `claim_arbiter`

### Arbiter Voting & Succession

#### Arbiter Voting

HireSettle uses a **multi-arbiter M-of-N voting model** to resolve disputes. When a company raises a dispute on a milestone, each assigned arbiter may cast a single vote using `cast_arbiter_vote()`.

Votes are tracked until one of the following conditions is met:

- **Approval quorum reached** (`approve_votes >= quorum`)
  - The dispute is resolved in favour of the recruiter.
  - The milestone payment is released from escrow.
- **Rejection quorum reached** (`reject_votes > arbiters.len() - quorum`)
  - The submitted proof is rejected.
  - The milestone returns to the `Pending` state, allowing the recruiter to submit new proof.

Each arbiter may vote only once for a dispute. Duplicate votes are rejected by the contract.

#### Viewing Vote Progress

Applications can retrieve the current dispute vote tally using:

```text
get_arbiter_votes()
```

This read-only function returns the current approval and rejection vote counts without exposing the voter list, allowing dashboards to display dispute progress while preserving voter privacy.

#### Split (Partial-Approval) Voting (#462)

A binary approve/reject vote forces arbiters to pick a side even when the fair outcome is "pay most of it." Split voting lets each arbiter instead vote a percentage (0–100) of the milestone's share that should go to the recruiter, settling the dispute at a weighted median instead of an all-or-nothing quorum.

| Function                                                                          | Caller                                                           | Description                                                                                               |
| ----------------------------------------------------------------------------------- | ------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------ |
| `set_split_voting_enabled(admin, engagement_id, enabled)`                         | Admin                                                            | Turn split voting on or off for one engagement. Disabled by default.                                      |
| `is_split_voting_enabled(engagement_id)` → `bool`                                 | Anyone                                                           | Whether split voting is enabled for the engagement.                                                       |
| `cast_arbiter_split_vote(arbiter, engagement_id, milestone_index, split_percent)` | Arbiter, or their [vote delegate](#arbiter-vote-delegation-463) | Vote that `split_percent`% of the milestone's share should go to the recruiter.                           |
| `get_dispute_split_votes(engagement_id, milestone_index)` → `Vec<u32>`            | Anyone                                                           | The individual split percentages submitted so far, in submission order. Empty once the dispute resolves. |

Once the cumulative weight of split voters reaches the engagement's `quorum`, the dispute resolves at the **lower weighted median** of the submitted percentages: sort the votes ascending and take the first percentage whose cumulative voter weight (at or below it) reaches at least half the total weight cast. Unweighted, that's the middle vote for an odd count and the lower of the two middle votes for an even count — e.g. votes of 30 and 70 settle at 30.

On resolution, with `share = total_amount * payment_percent / 100`, `share * settled / 100` is released exactly like an approved binary dispute — platform fee deducted, arbiter fee to the arbiter whose vote reached quorum, net to the recruiter(s). The remainder stays in escrow: it is not released, counts toward the engagement's escrow balance, and is refunded to the company (or credited to its pool, if [pool-funded](#pooled-company-escrow-balances-472)) on a later cancel, expiry, or completion. The milestone moves to `Resolved`. A settled percentage of 50 or more counts as a recruiter win for `record_dispute_outcome`, same as an approved binary vote.

A dispute is decided by binary votes or split votes, never both: casting one after the other fails with `MixedVoteModes`. Split voting is also not supported together with [commit-reveal voting](#arbiter-voting) (`CommitRevealSplitUnsupported`); use binary weighted votes under commit-reveal instead. A recused arbiter (self-recused or recused by the vote deadline) cannot cast a split vote (`ArbiterRecused`), and each arbiter slot may cast at most one split vote per dispute (`duplicate vote`).

Panics: `SplitVotingDisabled`, `InvalidSplitPercent` (`split_percent > 100`), `CommitRevealSplitUnsupported`, `MixedVoteModes`, `ArbiterRecused`, `duplicate vote`, plus the usual `engagement is not active` / `milestone is not in disputed status` / `unauthorized`.

Events: `("arbiter_split_voted", engagement_id)` with `(milestone_index, split_percent)`; if cast through a delegate, also `("arbiter_vote_delegated", engagement_id)` with `(milestone_index, arbiter, delegate)`. On resolution: `("dispute_split_resolved", engagement_id)` with `(milestone_index, settled_percent, released, withheld)`, followed by the usual `dispute_resolved` and status-change events.

#### Arbiter Succession

To support long-running engagements, HireSettle allows arbiters to transfer their responsibilities to a successor without modifying the engagement itself.

The succession process consists of two steps:

1. The current arbiter nominates a successor using:

```text
nominate_arbiter_successor()
```

2. The nominated address accepts the role by calling:

```text
claim_arbiter()
```

Only the nominated address can complete the claim. Once claimed, the successor assumes the arbiter's position for future dispute voting while preserving the integrity of the arbitration panel.

#### Arbiter Vote Delegation (#463)

Succession permanently hands a panel slot to a new address. Delegation is lighter: the arbiter stays on the panel and keeps full ownership of the seat, but authorizes one other address to cast votes on its behalf — useful for an arbiter who uses a hot key for day-to-day voting while keeping the seat's identity on a cold key, or a firm that arbitrates as an organization but votes through a specific employee.

| Function                                                                     | Caller  | Description                                                                                            |
| ------------------------------------------------------------------------------- | ------- | ---------------------------------------------------------------------------------------------------------- |
| `set_arbiter_vote_delegate(arbiter, engagement_id, delegate)`                | Arbiter | Set (`Some(delegate)`) or clear (`None`) the address that may vote for this arbiter's slot.           |
| `get_arbiter_vote_delegate(engagement_id, arbiter)` → `Option<Address>`      | Anyone  | The delegate currently set for this arbiter's slot on this engagement, if any.                        |

A delegate can call `cast_arbiter_vote`, `change_arbiter_vote`, and `cast_arbiter_split_vote` in place of the arbiter; the vote is recorded against the arbiter's slot and weight, not the delegate's. The delegate has no other arbiter power — it cannot recuse the seat, nominate a successor, or anything else gated on `arbiters.contains(caller)`.

A delegate must be a disinterested third party: it is rejected (`InvalidDelegate`) if it is the engagement's company, its recruiter, or any address already on the arbiter panel. Each address may be the active delegate for at most one arbiter slot per engagement at a time (`DelegateAlreadyAssigned`), so a company can't quietly consolidate votes behind one address. Delegation is set per engagement and is cleared automatically if the arbiter's slot is removed by `admin_remove_arbiter`.

Panics: `InvalidDelegate`, `DelegateAlreadyAssigned`, `unauthorized` (caller is not on the arbiter panel), `engagement is in a terminal state`.

Events: `("arbiter_delegate_set", engagement_id)` with `(arbiter, delegate)`. A vote cast through a delegate also emits `("arbiter_vote_delegated", engagement_id)` with `(milestone_index, arbiter, delegate)` alongside the usual vote event.

#### Arbiter Self-Recusal (#477)

An arbiter with a conflict of interest on a specific dispute can step aside instead of voting (or not voting and stalling it).

| Function                                                            | Caller  | Description                                                                                                  |
| ---------------------------------------------------------------------- | ------- | ------------------------------------------------------------------------------------------------------------- |
| `recuse_arbiter(arbiter, engagement_id, milestone_index)`           | Arbiter | Step aside from this dispute. The arbiter can no longer cast a binary or split vote on it.                  |
| `get_recused_arbiters(engagement_id, milestone_index)` → `Vec<Address>` | Anyone  | Addresses that have recused from this specific dispute.                                                      |

Recusal only affects the **rejection** threshold's math, by shrinking the active arbiter weight it's computed against (`Self::active_arbiter_weight`); the **approval** quorum (`engagement.quorum`) is unchanged, since it's an absolute weight regardless of how many seats remain live. A recused arbiter is simply removed from the dispute — it is not replaced, and the panel itself (`engagement.arbiters`) is untouched. Recusal is per dispute: it is cleared when the dispute resolves and again whenever a new dispute is later raised on the same milestone.

An arbiter cannot recuse after already voting on the dispute (`already voted`), and cannot recuse twice (`already recused`). This is the same recusal list that [`enforce_vote_deadline`](#arbiter-vote-deadline-560) writes to when it force-recuses arbiters who missed the vote deadline — `get_recused_arbiters` returns both voluntary and forced recusals, and `is_arbiter_recused` is checked the same way before any vote.

Panics: `unauthorized` (caller is not on the arbiter panel), `engagement is not active`, `milestone is not in disputed status`, `already voted`, `already recused`.

Events: `("arbiter_recused", engagement_id)` with `(milestone_index, arbiter)`.

#### Arbiter Pool & Randomized Panels (#467, #468, #562)

`create_engagement` takes an explicit, company-supplied arbiter panel. For companies that would rather not hand-pick their own arbitrators (or be accused of stacking a panel), the admin can maintain a shared pool of vetted arbiters and let the contract draw a random panel from it at creation time.

| Function                                                                  | Caller | Description                                                                                                                 |
| ----------------------------------------------------------------------------- | ------ | ------------------------------------------------------------------------------------------------------------------------------ |
| `add_arbiter_pool_member(admin, address)`                                | Admin  | Add an address to the pool. Panics `AlreadyInPool` if it's already a member.                                              |
| `remove_arbiter_pool_member(admin, address)`                              | Admin  | Remove an address from the pool. Panels already drawn onto existing engagements are unaffected. Panics `NotInPool`.       |
| `get_arbiter_pool()` → `Vec<Address>`                                     | Anyone | The current pool membership.                                                                                                |
| `suspend_arbiter_pool_member(admin, arbiter, until_ledger)`               | Admin  | Exclude a member from new draws until `until_ledger`. Keeps its stats and any already-drawn panel seats. Panics `NotInPool`, `InvalidUntilLedger`. |
| `unsuspend_arbiter_pool_member(admin, arbiter)`                           | Admin  | Lift a suspension early. No-op if not suspended. Panics `NotInPool`.                                                       |
| `get_arbiter_suspension(arbiter)` → `Option<u32>`                        | Anyone | The ledger a member is suspended until, or `None` if not currently suspended (including an expired suspension).           |
| `set_preferred_arbiters(company, arbiters)` | Company (must sign) | Store the company's pre-approved arbiter list (max 10, no duplicates), replacing any previous one. An empty list clears it. Emits `preferred_arbiters_set`. Panics `TooManyPreferredArbiters`, `DuplicatePreferredArbiter`. |
| `get_preferred_arbiters(company)` → `Vec<Address>` | Anyone | The company's pre-approved arbiter list, or an empty vector if none is set. |
| `create_engagement_random_panel(engagement_id, company, recruiter, random_setup, token, total_amount, job_title, milestones, retention_days, config)` → `String` | Company | Same as `create_engagement`, except the arbiter panel is drawn from the pool instead of supplied directly. `random_setup: RandomArbiterSetup { panel_size, quorum }`. |

**The draw.** `panel_size` distinct members are drawn without replacement from the pool, excluding the engagement's own `company` and `recruiter` (who would otherwise be rejected as colliding parties anyway) and any currently-suspended member. If the company has a preferred list (`set_preferred_arbiters`, issue #751) and at least `panel_size` eligible members are on it, the draw is restricted to those members; otherwise the full eligible pool is used. Each eligible member's chance of being drawn is proportional to its *selection weight* (`get_arbiter_selection_weight(address)` → `1`–`100`), computed from `get_arbiter_stats(address)`:

- An address with no dispute history yet gets the neutral weight `50`, so new pool members are eligible rather than excluded.
- Otherwise `weight = max(1, completion * speed / 100)`, where `completion = 100 * votes_cast / (disputes_assigned + missed_vote_deadlines)` and `speed = 100 * R / (R + avg_response_ledgers)` (`R` = 17 280 ledgers, ~1 day). A [missed vote deadline](#arbiter-vote-deadline-560) counts as a second unanswered assignment. `speed` is 100 for instant votes, 50 at a one-day average response, and 0 if the arbiter never voted. The floor of 1 keeps even a consistently absent member drawable, just rarely — the admin, not the formula, decides pool membership.

The drawn panel is passed straight into the normal engagement-creation path with unweighted arbiters (`weights: None`) and the given `quorum`, so everything else — voting, delegation, recusal, succession, panel resize — works identically to a manually-assigned panel.

**Randomness caveat.** The draw uses `env.prng()`, Soroban's per-invocation PRNG — a ChaCha20 stream seeded from ledger data that is public as soon as a ledger is nominated and is under the influence of validators. It raises the cost of a company hand-picking its own panel; it is **not** a cryptographic guarantee of fairness against a motivated validator. Pair it with a large, vetted pool for high-value disputes, or supply an explicit panel via `create_engagement` instead.

Panics: `ArbiterPoolTooSmall` (the pool, after excluding the company, recruiter, and suspended members, has fewer than `panel_size` eligible candidates), `AlreadyInPool`, `NotInPool`, `InvalidUntilLedger`, plus everything `create_engagement` panics on (including `invalid quorum` when `quorum` is 0 or exceeds `panel_size`).

Events: `("arbiter_pool_added",)` with `address`; `("arbiter_pool_removed",)` with `address`; `("arbiter_suspended",)` with `(arbiter, until_ledger)`; `("arbiter_unsuspended",)` with `arbiter`; `("arbiters_drawn", engagement_id)` with the drawn panel, emitted before `engagement_created`.

#### Conflict-of-Interest Declarations & Pool Suspension (#711)

An arbiter on an engagement's panel can declare a conflict of interest on that engagement, and the admin can suspend a pool member from new random panel draws for a period. **A declaration is informational only.** It does not stop the arbiter from voting, does not change quorum, and does not affect panel draws (see **Effect of a conflict** below).

| Function                                                                                    | Caller  | Description                                                                                                                                                                                                                       |
| ------------------------------------------------------------------------------------------- | ------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `declare_conflict_of_interest(arbiter, engagement_id, reason)`                              | Arbiter | Record a conflict on this engagement. The arbiter must be on its panel. `reason` is at most 256 characters. Panics `engagement not found`, `unauthorized`, `ConflictReasonTooLong`, `ConflictAlreadyDeclared`.                         |
| `clear_conflict_declaration(admin, engagement_id, arbiter)`                                 | Admin   | Mark an active declaration inactive, e.g. if it was made in error. The record is kept. Panics `engagement not found`, `unauthorized`, `NoConflictDeclaration`.                                                                    |
| `get_conflict_declaration(engagement_id, arbiter)` → `Option<ConflictDeclaration>`          | Anyone  | The arbiter's active declaration on this engagement, or `None` if there is none (including after a clear).                                                                                                                         |
| `get_engagement_conflicts(engagement_id)` → `Vec<ConflictDeclaration>`                      | Anyone  | Active declarations held by the engagement's current panel members. Panics `engagement not found`.                                                                                                                                |
| `suspend_arbiter_pool_member(admin, arbiter, until_ledger)`                                 | Admin   | Exclude a pool member from new random panel draws while the current ledger is below `until_ledger`. Replaces any existing suspension. Panics `NotInPool`, `InvalidUntilLedger`.                                                    |
| `unsuspend_arbiter_pool_member(admin, arbiter)`                                             | Admin   | Lift a suspension early. No-op if not suspended. Panics `NotInPool`.                                                                                                                                                              |
| `get_arbiter_suspension(arbiter)` → `Option<u32>`                                           | Anyone  | The ledger a member is suspended until, or `None` if it is not currently suspended.                                                                                                                                               |

Admin calls in this table also panic `NoAdmin` once the admin role has been renounced.

**`ConflictDeclaration` fields.**

- `arbiter: Address`: the arbiter who made the declaration.
- `reason: String`: free text, at most 256 characters.
- `declared_at_ledger: u32`: the ledger in which it was declared. Declaring again after a clear overwrites the record, so this reflects the newer declaration.
- `active: bool`: `true` after `declare_conflict_of_interest`, `false` after `clear_conflict_declaration`. The two getters return only active declarations.

**Effect of a conflict.** None of the following change when a declaration is active:

- **Voting.** `cast_arbiter_vote` and `cast_arbiter_split_vote` do not check declarations, so a conflicted arbiter can still vote. To step aside from one dispute, the arbiter must call [`recuse_arbiter`](#arbiter-self-recusal-477) instead.
- **Quorum.** The approval quorum and the rejection math are computed as if the arbiter were still live.
- **Panel.** The arbiter stays on the panel. Removing it needs the normal [succession](#arbiter-succession) or [panel resize](#admin-panel-resize-507) flows.
- **Random draws.** Draws on other engagements do not exclude an arbiter because it has declared a conflict on this one. To keep a member out of draws, the admin suspends it.

Integrations that need to enforce a conflict must do so off-chain or through per-dispute recusal.

**Pool suspension semantics.**

- Only random draws (`create_engagement_random_panel`) check suspension. Suspended members keep their stats and any seats they already hold, and they can still vote on existing panels.
- A suspension is in force while the current ledger is below `until_ledger`. `until_ledger` must be in the future when set, or the call panics `InvalidUntilLedger`.
- Expiry is automatic and lazy. Nothing is cleaned up and no event is emitted. From the expiry ledger onward, `get_arbiter_suspension` returns `None` and the member is drawable again.
- Removing a member from the pool does not clear its suspension record. If the member is re-added before `until_ledger`, it is still suspended.

Events: `("conflict_declared", engagement_id)` with `arbiter`; `("conflict_cleared", engagement_id)` with `arbiter`; `("arbiter_suspended",)` with `(arbiter, until_ledger)`; `("arbiter_unsuspended",)` with `arbiter`.

#### Admin Panel Resize (#507)

Succession swaps one slot for another. To change the panel's size instead, the admin calls:

| Function                                                           | Purpose                                                                                                                                                                                                                                               |
| ------------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `admin_add_arbiter(admin, engagement_id, new_arbiter, new_quorum)` | Append a slot. Quorum is unchanged unless `new_quorum` is `Some`. On a weighted panel the new slot has weight 1.                                                                                                                                      |
| `admin_remove_arbiter(admin, engagement_id, arbiter, new_quorum)`  | Remove a slot and its weight. Panics `QuorumUnreachable` if the current quorum would exceed the remaining panel, unless `new_quorum` supplies a reachable one. Also clears the removed arbiter's vote delegate and any succession nomination it made. |

Whenever `new_quorum` is given, it must be between 1 and the new panel's total weight (`invalid quorum`). Both calls panic `PanelChangeDuringDispute` while any milestone is `Disputed`, and reject terminal engagements. Like other admin panel repairs, they still work on a quarantined engagement. Other panics: `DuplicateArbiter`, `CompanyArbiterCollision` and `RecruiterArbiterCollision` on add; `ArbiterNotFound` and `at least one arbiter required` on remove. They emit `arbiter_added` or `arbiter_removed` with `(arbiter, quorum)`.

#### Arbiter Vote Deadline (#560)

A dispute can stall when an arbiter never votes. With a vote deadline
configured, anyone can recuse the arbiters who have not voted once the
deadline passes, and the dispute is settled on the votes that were cast.

| Function                                                | Access         | Purpose                                                                                                                                        |
| ------------------------------------------------------- | -------------- | ---------------------------------------------------------------------------------------------------------------------------------------------- |
| `set_arbiter_vote_deadline(admin, ledgers)`             | Admin          | Set the vote deadline in ledgers, measured from when the dispute was raised. `0` (the default) disables it. Emits `arbiter_vote_deadline_set`. |
| `get_arbiter_vote_deadline()` → `u32`                   | Public         | Return the vote deadline in ledgers (`0` = disabled).                                                                                          |
| `enforce_vote_deadline(engagement_id, milestone_index)` | Permissionless | Recuse every panel arbiter who has not voted, then settle the dispute on the recomputed quorum or leave it ready to escalate.                  |

**What enforcement does.** Once the current ledger is past
`dispute_raised_ledger + deadline`:

1. Every panel arbiter who has not voted, and has not already recused, is
   added to the dispute's recusal list. This is the same list that
   `recuse_arbiter` writes, so they can no longer vote (binary or split).
2. Each of them gets `ArbiterStats::missed_vote_deadlines` incremented. The
   random-pool selection weight counts a missed deadline as a second unanswered
   assignment, so `completion = 100 * votes_cast / (disputes_assigned + missed_vote_deadlines)`.
3. The quorum is recomputed over the weight still on the dispute:
   `effective_quorum = ceil(quorum * active_weight / total_weight)`, at least 1.
4. Every arbiter still on the dispute has voted, so the dispute settles
   right away if anyone voted:
   - binary votes approve when `approve_weight >= effective_quorum`, and
     otherwise reject, because `reject_weight > active_weight - effective_quorum`
     then holds;
   - split votes settle at the weighted median, as `cast_arbiter_split_vote` would.

   No arbiter fee is paid on a payout settled this way, because no single vote
   decided it.

5. If nobody voted, the dispute stays `Disputed` and every arbiter is recused.
   `escalate_dispute` can then be called right away, without waiting for the
   dispute window to elapse.

For example, with a 3-arbiter panel and quorum 2, if only one arbiter votes
before the deadline, the other two are recused, the effective quorum becomes
`ceil(2 * 1 / 3) = 1`, and the single vote decides the dispute.

Recusals are per dispute. They are cleared when the dispute resolves and when
a new dispute is raised on the milestone.

| Panic                                                              | When                                                                   |
| ------------------------------------------------------------------ | ---------------------------------------------------------------------- |
| `VoteDeadlineDisabled`                                             | The vote deadline is `0`.                                              |
| `engagement is not active` / `milestone is not in disputed status` | There is no live dispute to enforce.                                   |
| `no dispute in progress`                                           | No dispute raise ledger is recorded for the milestone.                 |
| `VoteDeadlineNotReached`                                           | The current ledger is not yet past `dispute_raised_ledger + deadline`. |
| `NoPendingVoters`                                                  | Every panel arbiter has already voted or recused.                      |

#### Dispute Escalation to Super Arbiter

If a dispute's arbiter votes remain split — neither the approval quorum nor the
rejection threshold reached — past the dispute window, it can be escalated to a
single configured Super Arbiter for a tie-breaking resolution.

| Function                                                                        | Access         | Purpose                                                                              |
| ------------------------------------------------------------------------------- | -------------- | ------------------------------------------------------------------------------------ |
| `set_super_arbiter(admin, super_arbiter)`                                       | Admin          | Configure (or replace) the Super Arbiter address used to resolve escalated disputes. |
| `get_super_arbiter()` → `Option<Address>`                                       | Public         | Return the currently configured Super Arbiter, or `None` if none has been set.       |
| `is_dispute_escalated(engagement_id, milestone_index)` → `bool`                 | Public         | Return whether the dispute on that milestone is currently escalated.                 |
| `escalate_dispute(engagement_id, milestone_index)`                              | Permissionless | Escalate an eligible, still-hung dispute to the configured Super Arbiter.            |
| `super_arbiter_resolve(super_arbiter, engagement_id, milestone_index, approve)` | Super Arbiter  | Directly approve or reject an escalated dispute, bypassing the normal M-of-N vote.   |

**Escalation eligibility.** A dispute becomes eligible for `escalate_dispute`
only when **all** of the following hold:

1. The contract and the engagement are not paused.
2. The engagement is `Active`.
3. The milestone is `Disputed`.
4. The dispute window has elapsed (measured from when `raise_dispute` was called),
   or `enforce_vote_deadline` has run on the dispute (see [Arbiter Vote Deadline](#arbiter-vote-deadline-560)).
5. Neither approval nor rejection has reached its quorum (the vote is still hung).
6. A Super Arbiter has been configured.

**Anyone can call `escalate_dispute` once those conditions are satisfied.** No
client, freelancer, arbiter, or admin authorization is required — escalation
follows the same permissionless-keeper pattern as `unlock_milestone`.

**Normal arbiter voting vs. Super Arbiter resolution.** The Super Arbiter
resolves an escalated dispute directly, without the M-of-N threshold that normal
arbiter voting requires:

|                 | Normal arbiter voting                         | Super Arbiter resolution                      |
| --------------- | --------------------------------------------- | --------------------------------------------- |
| Trigger         | `cast_arbiter_vote`                           | `super_arbiter_resolve`                       |
| Decision makers | Multiple arbiters                             | Configured Super Arbiter                      |
| Threshold       | M-of-N quorum                                 | No vote threshold                             |
| Authorization   | Individual arbiter                            | Configured Super Arbiter                      |
| Approval        | Quorum resolves dispute                       | Direct approval resolves dispute              |
| Rejection       | Quorum rejection returns dispute to `Pending` | Direct rejection returns dispute to `Pending` |
| Arbiter fee     | Deciding arbiter                              | Super Arbiter                                 |

**Timeout.** If the Super Arbiter does not call `super_arbiter_resolve` within
the configured response window (default `super_arbiter_response_window`, ~3
days) after escalation, the permissionless `resolve_escalation_timeout` may be
invoked to auto-resolve the escalated dispute in the recruiter's favor — no
arbiter fee is deducted since the Super Arbiter did not act. The admin can tune
the window via `set_super_arbiter_deadline(admin, ledgers)` and read it with
`get_super_arbiter_deadline()`; `get_super_arbiter_resolutions()` reports the
total number of disputes concluded through the escalation path.

#### Dispute Cycle Cap (#481)

By default, a milestone can be disputed an unlimited number of times — a company can raise a dispute, the arbiter panel can reject it (returning the milestone to `Pending`), the recruiter can submit new proof, and the company can dispute again, indefinitely.

To prevent abuse or endless cycles, the admin can configure a **maximum number of dispute cycles per milestone**:

```rust
set_max_dispute_cycles(admin, count)
```

- **`count = 0`**: Removes the cap, restoring unlimited dispute cycles (default behavior).
- **`count > 0`**: Limits each milestone to `count` dispute cycles.

**Behavior:**

- Each time `raise_dispute` is called on a milestone, the contract increments that milestone's dispute cycle counter.
- Once the counter reaches the configured cap, `raise_dispute` panics with `MaxDisputeCyclesReached`.
- **Instant escalation**: When a milestone is at its dispute cycle cap and a dispute is in progress, `escalate_dispute` becomes eligible **immediately** (no need to wait out the dispute window). This fast-tracks tie-breaking when the cycle limit proves normal arbiter voting is not converging.

**Configuration:**

| Function                               | Description                                                                                    |
| -------------------------------------- | ---------------------------------------------------------------------------------------------- |
| `set_max_dispute_cycles(admin, count)` | Set the maximum dispute cycles per milestone. `0` = unlimited. Emits `max_dispute_cycles_set`. |
| `get_max_dispute_cycles()` → `u32`     | Returns the current cap. `u32::MAX` when unlimited (the default).                              |

**Queries:**

| Function                                                          | Description                                                                    |
| ----------------------------------------------------------------- | ------------------------------------------------------------------------------ |
| `get_dispute_cycle_count(engagement_id, milestone_index)` → `u32` | Returns the number of times `raise_dispute` has been called on this milestone. |

**Example:**

```rust
// Admin sets a cap of 2 dispute cycles per milestone
client.set_max_dispute_cycles(&admin, &2);

// Company disputes milestone 0 (cycle 1)
client.raise_dispute(&company, &eng_id, &0, &"Proof insufficient");

// Arbiters reject, milestone returns to Pending
// Recruiter submits new proof, company disputes again (cycle 2)
client.raise_dispute(&company, &eng_id, &0, &"Still insufficient");

// Arbiters reject again, milestone returns to Pending
// Recruiter submits new proof, company tries to dispute again (cycle 3)
client.raise_dispute(&company, &eng_id, &0, &"Third time"); // ❌ Panics: MaxDisputeCyclesReached

// At the cap, if the dispute is hung, escalation is instant
client.escalate_dispute(&eng_id, &0); // ✓ No need to wait out the dispute window
```

**Use cases:**

- Prevent a company from repeatedly disputing milestones as a stalling tactic.
- Fast-track Super Arbiter resolution when normal voting is not converging.
- Provide a clear upper bound on dispute resolution time.

#### Per-Engagement Dispute Window Override (#469)

The contract has a global dispute window (default ~3 days, configurable via `set_dispute_window(admin, ledgers)`). By default, all engagements use this global window: a company must raise a dispute within `get_dispute_window()` ledgers after a proof is submitted.

However, some engagements may require shorter or longer dispute windows. The contract supports **per-engagement dispute window overrides** that company and recruiter can agree on for a specific engagement, overriding the global default.

**How It Works:**

1. **One party proposes an override**: The company or recruiter calls `propose_dispute_window_override(proposer, engagement_id, ledgers)` to propose a custom dispute window (in ledgers).
   - The proposal expires after a configurable TTL (default: 17,280 ledgers ≈ 1 day).
   - Only one proposal can be pending at a time per engagement.

2. **The other party accepts or rejects**:
   - **Accept**: The other party calls `accept_dispute_window_override(acceptor, engagement_id)` to accept the proposal. The custom window is now in effect for this engagement.
   - **Reject**: The other party calls `reject_dispute_window_override(rejecter, engagement_id)` to reject the proposal. The engagement continues using the global window.

3. **Query the effective window**: `get_engagement_dispute_window(engagement_id)` returns the effective dispute window for the engagement:
   - If an override was accepted, it returns the override value.
   - Otherwise, it returns the global `get_dispute_window()`.

**Configuration:**

| Function                                                             | Description                                                                                   |
| -------------------------------------------------------------------- | --------------------------------------------------------------------------------------------- |
| `propose_dispute_window_override(proposer, engagement_id, ledgers)`  | Propose a custom dispute window for the engagement. Panics if a proposal is already pending.  |
| `accept_dispute_window_override(acceptor, engagement_id)`            | Accept the pending proposal. The override is now in effect. Panics if no proposal is pending. |
| `reject_dispute_window_override(rejecter, engagement_id)`            | Reject the pending proposal. The engagement continues using the global window.                |
| `withdraw_dispute_window_override_proposal(proposer, engagement_id)` | Withdraw the pending proposal before the other party acts. Panics if no proposal is pending.  |

**Queries:**

| Function                                                                       | Description                                                                   |
| ------------------------------------------------------------------------------ | ----------------------------------------------------------------------------- |
| `get_engagement_dispute_window(engagement_id)` → `u32`                         | Returns the effective dispute window for the engagement (override or global). |
| `get_dispute_window_proposal(engagement_id)` → `Option<DisputeWindowProposal>` | Returns the pending proposal, or `None` if none is pending.                   |

**Events:**

| Event                               | Topics          | Payload                                  | Trigger                                     |
| ----------------------------------- | --------------- | ---------------------------------------- | ------------------------------------------- |
| `dispute_window_proposed`           | `engagement_id` | `(proposer, ledgers, expires_at_ledger)` | `propose_dispute_window_override`           |
| `dispute_window_accepted`           | `engagement_id` | `(acceptor, ledgers)`                    | `accept_dispute_window_override`            |
| `dispute_window_rejected`           | `engagement_id` | `rejecter`                               | `reject_dispute_window_override`            |
| `dispute_window_proposal_withdrawn` | `engagement_id` | `proposer`                               | `withdraw_dispute_window_override_proposal` |

**Example:**

```rust
// Company proposes a 5-day dispute window (86,400 ledgers)
client.propose_dispute_window_override(&company, &eng_id, &86_400);

// Recruiter accepts
client.accept_dispute_window_override(&recruiter, &eng_id);

// Now this engagement has a 5-day dispute window
assert_eq!(client.get_engagement_dispute_window(&eng_id), 86_400);

// Other engagements still use the global window
assert_eq!(client.get_engagement_dispute_window(&other_eng_id), client.get_dispute_window());
```

**Use cases:**

- **Longer windows** for high-value engagements where the company needs more time to verify proof.
- **Shorter windows** for fast-turnaround placements where both parties want quick resolution.
- **Mutual agreement** ensures both parties consent to the custom window before it takes effect.

**Security considerations:**

- The override is **mutual**: both parties must agree (propose + accept) for it to take effect.
- The override is **per-engagement** and does not affect other engagements or the global window.
- The override is **immutable** once accepted: it cannot be changed without admin intervention.
- If the global window is later changed via `set_dispute_window`, engagements with overrides are **not** affected — they keep their agreed custom window.

### Hard End Dates and the Paused-Engagement Escape Hatch

#### `close_engagement_at_end`

```rust
pub fn close_engagement_at_end(env: Env, engagement_id: String)
```

Closes an engagement once its absolute deadline has passed. **Permissionless**: any address (the company, the recruiter, a keeper bot) may call it once `current_ledger >= end_ledger`.

The deadline is set at creation via `EngagementConfig::end_ledger: Option<u32>`. Engagements without a deadline keep the existing behaviour — calling this function panics with `"NoEndLedger"`.

**What happens to each milestone state:**

| Milestone status at deadline        | Outcome                                                                                              |
| ----------------------------------- | ---------------------------------------------------------------------------------------------------- |
| `ProofSubmitted`                    | Auto-confirmed with the same economics as `confirm_milestone`: platform fee collected, net payout distributed to the recruiter side. |
| `Confirmed` / `Resolved`            | Already paid; no action taken (payment is already in `released_amount`).                            |
| `Locked` / `Pending`                | Proof never submitted; no payment released.                                                          |
| `Disputed`                          | The call panics with `"DisputePending"`. Resolve the dispute first, then retry.                      |

After processing milestones, every unit of unreleased escrow (`total_amount − released_amount`) is refunded to the company (or credited to the company's pool for pool-funded engagements). The engagement status moves to `Cancelled`.

Calling on a terminal engagement (already `Completed`, `Cancelled`, or `Expired`) is a silent no-op.

The `confirmed_by` field of the receipt for each auto-confirmed milestone is `None`, because the confirmation is permissionless and no single caller is the approver.

**Panics:**

| Message | Condition |
| ------- | --------- |
| `"NoEndLedger"` | The engagement was created without `end_ledger`. |
| `"EndLedgerNotReached"` | `current_ledger < end_ledger`. |
| `"engagement is not active"` | The engagement is not `Active`. |
| `"DisputePending"` | At least one milestone is `Disputed`; resolve it first. |

**Events** (permissionless confirmation path):

- Per auto-confirmed milestone: `("milestone_confirmed", engagement_id)` with `(milestone_index, payment)` and `("milestone_payout", engagement_id)` with `(milestone_index, payment, None, invoice_ref)`.
- Once all milestones are processed: `("engagement_closed_at_end", engagement_id)` with `(released_amount, refund)`.

**Example:**

```rust
// Set a deadline of 30 days from creation (30 × 17_280 ledgers at ~5 s/ledger).
let mut config = default_config();
config.end_ledger = Some(env.ledger().sequence() + 30 * 17_280);
client.create_engagement(&eng_id, &company, &recruiter, &arbiter_setup,
                         &token, &total_amount, &job_title, &milestones,
                         &retention_days, &config);

// After the deadline anyone can close it:
client.close_engagement_at_end(&eng_id);
```

---

#### `emergency_exit`

```rust
pub fn emergency_exit(env: Env, caller: Address, engagement_id: String)
```

Refund path for an engagement that is **frozen by `pause_engagement`** when the admin key is lost or unavailable. Either the company or the recruiter (or their registered co-signer) may call it once the engagement has been continuously paused for at least `get_pause_escape_ledgers()` ledgers.

The escape hatch is disabled by default (`get_pause_escape_ledgers()` returns `0`). The admin must configure a non-zero delay with `set_pause_escape_ledgers` to enable it.

**Who can call it:**

The `caller` must be the engagement's `company`, the engagement's `recruiter`, or the registered co-signer of either party. Any other caller panics with `"unauthorized"`.

**What it does:**

1. Verifies the engagement is `Active` and quarantined.
2. Checks the escape delay is non-zero and that the quarantine has lasted at least that many ledgers.
3. Refunds all unreleased escrow to the company (or to the company's pool for pool-funded engagements). An engagement that is awaiting its `fund_on_accept` escrow has nothing to refund.
4. Sets the engagement status to `Cancelled`.
5. Removes the quarantine markers.

**Panics:**

| Message | Condition |
| ------- | --------- |
| `"ContractPaused"` | The global pause is active; `emergency_exit` is blocked while the whole contract is paused. |
| `"engagement is not active"` | The engagement is not `Active`. |
| `"unauthorized"` | `caller` is neither the company nor the recruiter (nor a co-signer of either). |
| `"EngagementNotPaused"` | The engagement is not quarantined with `pause_engagement`. |
| `"EscapeDisabled"` | `get_pause_escape_ledgers()` returns `0`; no escape delay has been configured. |
| `"EscapeNotReady"` | The quarantine has not lasted `get_pause_escape_ledgers()` ledgers yet. |

**Events:**

- `("emergency_exit", engagement_id)` with the `caller` address.
- The usual `Active → Cancelled` status-change event (`status_changed`).

**Example:**

```rust
// Admin enables a 180-day escape window (180 × 17_280 ledgers).
client.set_pause_escape_ledgers(&admin, &(180 * 17_280));

// Admin quarantines a suspicious engagement.
client.pause_engagement(&admin, &eng_id, &String::from_str(&env, "under review"));

// After 180 days with no admin action, either party can exit.
// (advance ledger past the threshold in tests)
client.emergency_exit(&company, &eng_id);
// or:
client.emergency_exit(&recruiter, &eng_id);
```

---

#### `set_pause_escape_ledgers` / `get_pause_escape_ledgers`

```rust
pub fn set_pause_escape_ledgers(env: Env, admin: Address, ledgers: u32)
pub fn get_pause_escape_ledgers(env: Env) -> u32
```

| Function | Caller | Description | Panics |
| -------- | ------ | ----------- | ------ |
| `set_pause_escape_ledgers(admin, ledgers)` | Admin | Set the quarantine duration (in ledgers) after which either party may call `emergency_exit`. Pass `0` to disable the escape hatch entirely (the default). | `ContractPaused`, `NoAdmin`, `unauthorized` |
| `get_pause_escape_ledgers()` | Anyone | Return the current delay in ledgers. Returns `0` when the escape hatch is disabled. | — |

A typical value is `180 × 17_280 = 3_110_400` (approximately 180 days). The timer starts from the ledger at which `pause_engagement` was most recently called on the engagement, stored under `DataKey::Config(ConfigKey::QuarantineStartedAt(engagement_id))`. Calling `unpause_engagement` and then `pause_engagement` again resets the clock.

**Event:** `set_pause_escape_ledgers` emits `("pause_escape_ledgers_set",)` with `ledgers`.

---

### Early Exit

The early-exit protocol allows a **recruiter** to request a graceful exit from an engagement before all milestones are completed. It is a three-step flow involving both the recruiter and the company.

#### Step 1 -- Recruiter requests early exit

```text
request_early_exit(recruiter, engagement_id)
```

**Caller:** Recruiter (must match the engagement's recruiter and sign the transaction).

The engagement must be in `Active` status. On success, the engagement transitions to `ExitRequested`. No funds are moved at this stage.

#### Step 2a -- Company accepts

```text
accept_early_exit(company, engagement_id)
```

**Caller:** Company (must match the engagement's company and sign the transaction).

On acceptance:

- The recruiter **keeps** all payments already released for confirmed or resolved milestones (`released_amount`).
- The remaining escrow balance (`total_amount - released_amount`) is **refunded** to the company.
- The engagement status moves to `Cancelled` (terminal).

#### Step 2b -- Company rejects

```text
reject_early_exit(company, engagement_id)
```

**Caller:** Company.

On rejection, the engagement returns to `Active` and the recruiter must continue working through the remaining milestones. No funds are moved.

#### Payment split summary

| Scenario                      | Recruiter receives               | Company receives                          |
| ----------------------------- | -------------------------------- | ----------------------------------------- |
| Accepted (partial progress)   | `released_amount` (already paid) | `total_amount - released_amount` (refund) |
| Accepted (no milestones done) | Nothing                          | Full `total_amount` refund                |
| Rejected                      | N/A -- engagement continues      | N/A -- engagement continues               |

### Negotiated Cancellation

`cancel_engagement` always refunds all unreleased escrow to the company. A
**negotiated cancellation** lets both sides agree that part of the unreleased
escrow goes to the recruiter side as compensation for partial work, with the
rest refunded. It is a two-step flow:

1. One side calls `propose_cancellation(proposer, engagement_id, recruiter_bps_of_unreleased)`.
2. The other side calls `accept_cancellation(acceptor, engagement_id)`.

`recruiter_bps_of_unreleased` is in basis points. `0` refunds everything, the
same outcome as `cancel_engagement`. `10_000` pays the whole unreleased amount
to the recruiter side. Any value above `10_000` panics with `InvalidCancellationBps`.

**Who can propose and accept**

- The proposer may be the company or its cosigner, or the recruiter or its
  cosigner. Company team members cannot propose.
- The acceptor must be on the other side. A proposal from the company side can
  only be accepted by the recruiter side, and the reverse.
- The engagement must be `Active` or `ReplacementRequested`, and no milestone
  may be `Disputed`.

**How the split is computed**

Let `unreleased = total_amount - released_amount`. Let `withheld` be any share
held back by an earlier split-vote dispute resolution (issue #462), capped at
`unreleased`. Then:

```
recruiter_amount = floor((unreleased - withheld) * recruiter_bps_of_unreleased / 10_000)
refund           = unreleased - recruiter_amount
```

Rounding always favours the company: the recruiter amount is rounded down, so
any remainder stays in the refund. The `withheld` share is never negotiated. It
is part of the refund. For example, with 1,000 units unreleased, nothing
withheld and `recruiter_bps_of_unreleased = 2_500`, the recruiter side receives
250 and the company is refunded 750.

On acceptance, `recruiter_amount` is added to `released_amount` and runs
through the regular payout pipeline. The platform fee is collected first and
recorded under milestone index `u32::MAX`. The co-recruiter split and the
recruiter's payout preferences (including `pull_payouts`) then apply to the net
amount. The refund goes back to the company. For pool-funded engagements it
returns to the pool by default. The engagement then becomes `Cancelled`.

**Expiry and replacement**

- A new proposal replaces any pending one for the engagement.
- A proposal expires `get_amendment_ttl()` ledgers after it was made. The
  default is 17,280 ledgers, about one day at 5-second ledgers. After that,
  `accept_cancellation` panics with `cancellation_expired`.
- That panicking call does not delete the expired entry, because a failed call
  rolls back its writes. `get_pending_cancellation` returns `None` for an
  expired entry, and the next proposal overwrites it.

**Interaction with other actions**

- `cancel_engagement` does not clear a pending proposal. Once the engagement
  leaves `Active` or `ReplacementRequested`, `accept_cancellation` panics with
  `engagement is not active`. `get_pending_cancellation` does not check the
  engagement's status, so it keeps returning the proposal until it expires.
  Check the engagement status alongside it.
- Raising a dispute does not clear a pending proposal either. While a milestone
  is `Disputed`, both `propose_cancellation` and `accept_cancellation` panic
  with `MilestoneDisputed`. The proposal can be accepted again once the dispute
  is over, if it has not expired.
- Pausing the contract or the engagement blocks both calls with `ContractPaused`
  or `EngagementPaused`. The stored proposal is left unchanged.

**Panics**

| Call | Panics |
| ---- | ------ |
| `propose_cancellation` | `ContractPaused`, `EngagementPaused`, `InvalidCancellationBps`, `engagement is not active`, `unauthorized`, `MilestoneDisputed` |
| `accept_cancellation` | `ContractPaused`, `EngagementPaused`, `no pending cancellation proposal`, `cancellation_expired`, `engagement is not active`, `unauthorized`, `MilestoneDisputed` |

Event payloads for this flow are listed in the [Events](#events) section.

### Mutual Dispute Settlement

While a milestone is `Disputed`, the company side or the recruiter side can
settle the dispute between themselves, without waiting for arbiter votes. The
other side then accepts.

1. `propose_dispute_settlement(proposer, engagement_id, milestone_index, recruiter_bps)`
2. `accept_dispute_settlement(acceptor, engagement_id, milestone_index)`

`recruiter_bps` is the recruiter side's share of the milestone, in basis points.
Values above `10_000` panic with `InvalidRecruiterBps`.

**When a settlement can be proposed**

- The engagement is `Active`.
- The milestone is `Disputed`, and the dispute has not been escalated to the
  super arbiter. An escalated dispute panics with `DisputeEscalated`.
- The proposer is on the company side or the recruiter side, including
  cosigners. Company team members cannot propose.

Arbiter votes do not block a proposal. Votes cast so far are cleared when the
settlement is accepted.

**Payout on acceptance**

Let `share = total_amount * payment_percent / 100`, the milestone's full share.
Then:

```
released = floor(share * recruiter_bps / 10_000)   -> paid to the recruiter side
refunded = share - released                         -> sent to the company address
```

- `released` runs through the platform fee and the recruiter payout path, the
  same as an arbiter decision. No arbiter fee is charged, because no arbiter
  decided the outcome.
- `refunded` is sent straight to the company's address. For pool-funded
  engagements it does not return to the pool. This differs from
  `accept_cancellation`, which refunds to the pool by default.
- The milestone becomes `Resolved`, and the vote tallies and the settlement
  proposal are cleared.

**Lifecycle of a proposal**

- A new proposal on the same dispute replaces the pending one.
- A proposal has no time expiry. It is tied to the dispute cycle
  (`get_dispute_cycles`) it was made in. The proposal stops applying when the
  dispute is decided by a vote, when the dispute is rejected, or when a later
  dispute is raised on that milestone. Accepting it then panics with
  `no pending dispute settlement`, and `get_pending_dispute_settlement` returns `None`.
- Escalating the dispute to the super arbiter does not clear the proposal. While
  it is escalated, both calls panic with `DisputeEscalated`, but
  `get_pending_dispute_settlement` still returns the proposal until the dispute
  ends.

**Panics**

| Call | Panics |
| ---- | ------ |
| `propose_dispute_settlement` | `ContractPaused`, `EngagementPaused`, `InvalidRecruiterBps`, `engagement is not active`, `unauthorized`, `milestone is not in disputed status`, `DisputeEscalated` |
| `accept_dispute_settlement` | `ContractPaused`, `EngagementPaused`, `engagement is not active`, `no pending dispute settlement`, `unauthorized`, `milestone is not in disputed status`, `DisputeEscalated` |

Event payloads for this flow are listed in the [Events](#events) section.

### Partial Milestone Confirmation

Sometimes a recruiter has delivered only part of a milestone. The company can
then release a fraction of the milestone's payment without raising a dispute.
The recruiter decides whether to accept.

```mermaid
sequenceDiagram
    participant R as Recruiter
    participant C as Company
    participant S as Contract

    R->>S: submit_proof (milestone becomes ProofSubmitted)
    C->>S: propose_partial_confirmation(company, id, index, release_bps)
    S-->>S: store proposal, expires after amendment TTL
    alt Recruiter accepts
        R->>S: accept_partial_confirmation(recruiter, id, index)
        S-->>R: release_bps paid, remainder refunded, milestone Confirmed
    else Recruiter rejects
        R->>S: reject_partial_confirmation(recruiter, id, index)
        S-->>C: proposal discarded, milestone stays ProofSubmitted
    end
```

**Proposing**

- Only the company or its cosigner can propose.
- The engagement must be `Active`, and the milestone must be `ProofSubmitted`.
  Otherwise the call panics with `milestone proof not yet submitted`.
- `release_bps` is in basis points. Values above `10_000` panic with `InvalidReleaseBps`.
- A new proposal on the same milestone replaces the pending one.
- The proposal is bound to the submission it was made against
  (`proof_submitted_at`). It expires `get_amendment_ttl()` ledgers after it was
  made, and `get_pending_partial_confirmation` returns `None` once it has expired.

**Accepting**

Only the recruiter or its cosigner can accept. The payment is computed as:

```
full_share = total_amount * payment_percent / 100
payment    = full_share - replacement_paid_out
released   = floor(payment * release_bps / 10_000)
refunded   = payment - released
```

- `released` runs through the platform fee first, recorded under the milestone
  index. It then goes through streaming if the engagement sets
  `stream_duration_ledgers`. Otherwise it goes through the recruiter payout path,
  which applies the co-recruiter split and pull payouts.
- `refunded` is sent to the company's address. `released + refunded` always
  equals `payment`.
- The milestone becomes `Confirmed` whatever `release_bps` is. A value of `0`
  closes the milestone with a full refund, and a value of `10_000` releases the
  full payment. The milestone cannot be disputed or confirmed again afterwards.
- Retention milestones still need their `valid_after_ledger` to have passed, and
  the same prerequisites as `confirm_milestone` apply.
- If the proposal has expired, the call panics with `PartialConfirmationExpired`.
  If the milestone has left `ProofSubmitted`, or its proof has changed, the call
  panics with `milestone proof not yet submitted`.

**Rejecting**

The recruiter or its cosigner can reject. The proposal is discarded and nothing
is paid. The milestone stays `ProofSubmitted`, so the company can still confirm
it in full, raise a dispute, or propose again.

**Withdrawing a proof**

`withdraw_proof` is blocked while an unexpired partial confirmation is pending on
the same proof (`CompanyAlreadyActed`). Once the proposal expires, the recruiter
can withdraw the proof again.

**Panics**

| Call | Panics |
| ---- | ------ |
| `propose_partial_confirmation` | `ContractPaused`, `EngagementPaused`, `InvalidReleaseBps`, `engagement is not active`, `unauthorized`, `invalid milestone index`, `milestone proof not yet submitted` |
| `accept_partial_confirmation` | `ContractPaused`, `EngagementPaused`, `engagement is not active`, `unauthorized`, `no pending partial confirmation`, `PartialConfirmationExpired`, `milestone proof not yet submitted`, `PreviousMilestoneNotComplete`, `retention window has not elapsed — cannot confirm yet` |
| `reject_partial_confirmation` | `ContractPaused`, `EngagementPaused`, `unauthorized`, `no pending partial confirmation` |

Event payloads for this flow are listed in the [Events](#events) section.

### Company Team Members

A company can register **team members**: addresses that may confirm milestones
or raise disputes on the company's engagements, without holding the company's
key or being its cosigner.

Each member has one of two roles:

```rust
pub enum CompanyMemberRole {
    Confirmer, // confirm_milestone, confirm_milestone_with_note, batch_confirm_milestones
    Disputer,  // raise_dispute, batch_raise_dispute
}
```

Only these four entry points accept a team member. Every other company-side
entry point checks only the company address or its cosigner. A member therefore
cannot propose or accept a cancellation, change amendments, or top up escrow.

**Managing members**

The company's own key must sign each of these. A cosigner cannot manage members.

- `add_company_member(company, member, role, expires_at_ledger, engagement_ids)` registers
  the member, or overwrites the member's existing role, expiry and scope. `expires_at_ledger`
  is the first ledger at which the membership no longer applies; `0` means no expiry.
  `engagement_ids` is `None` for company-wide access, or a list of 1 to 20 engagement IDs
  the member may confirm or dispute on (an empty or longer list is rejected). It emits
  `company_member_added`.
- `remove_company_member(company, member)` takes effect immediately, so the
  member's next call fails. Removing an address that is not a member is allowed.
  It still emits `company_member_removed`.
- `get_company_member_scope(company, member)` returns `Option<Vec<String>>`: the engagement
  IDs the member is limited to, or `None` for company-wide access (or a non-member).
- `get_company_member_role(company, member)` returns `Option<CompanyMemberRole>`,
  or `None` if the address is not a member or the membership has expired. Expired
  members fail every company-member permission check.

**Team members and cosigners**

| | Cosigner (`set_company_cosigner`) | Team member (`add_company_member`) |
| --- | --- | --- |
| Registered by | The company's own key | The company's own key |
| Rights | All company-side actions | Only the actions of the member's role |
| Can cancel, amend, top up, or transfer | Yes | No |
| Can manage other members | No | No |

**Acting identity for indexers**

Team members are not identified in the standard `milestone_confirmed` and
`dispute_raised` events. Instead, a registered member acting for the company
also emits an extra event that names the member:

- `milestone_confirmed_by_member` is emitted once per milestone confirmed by a
  member, through `confirm_milestone`, `confirm_milestone_with_note` or
  `batch_confirm_milestones`.
- `dispute_raised_by_member` is emitted by `raise_dispute`. `batch_raise_dispute`
  does not emit it, so indexers must treat batch disputes as company-attributed.

Neither event is emitted when the company address or a cosigner acts. Indexers
should match these events in the same transaction as the standard event.

**Panics**

| Call | Panics |
| ---- | ------ |
| `add_company_member`, `remove_company_member` | Auth failure if the company's own key did not sign |
| `confirm_milestone` / `batch_confirm_milestones` by a member with the wrong role | `unauthorized` |
| `raise_dispute` / `batch_raise_dispute` by a member with the wrong role | `unauthorized` |

Event payloads for this flow are listed in the [Events](#events) section.

### Read-Only Queries

- **`get_config_snapshot()`**: Fetches all active contract configuration tunables and parameters in a single read-only call, eliminating the need for indexers to make multiple round-trips.

All read-only functions are permissionless and require no authentication.

#### Which query do I call?

A quick lookup for common frontend needs. See the subsections below for full
argument and return-type details.

| Frontend need                                                          | Function                                                                      |
| ---------------------------------------------------------------------- | ----------------------------------------------------------------------------- |
| Show a company their active engagements                                | `get_engagements_by_company` + `get_company_active_count`                     |
| Show all engagements (admin / explorer view)                           | `get_engagement_ids_by_status` + `get_engagement_count`                       |
| List engagements that opted into public listing (job board / explorer) | `get_public_engagement_ids`                                                   |
| Show one engagement's full detail                                      | `get_engagement` / `get_engagement_summary`                                   |
| Show an engagement's milestone list + status                           | `get_all_milestone_statuses`                                                  |
| Show a single milestone's detail                                       | `get_milestone`                                                               |
| Check if a milestone is unlockable now                                 | `is_milestone_unlockable`                                                     |
| Show how long until a milestone unlocks                                | `ledgers_until_unlock` / `get_estimated_unlock_seconds`                       |
| Warn a user a milestone is due soon                                    | `is_milestone_due_soon`                                                       |
| Show how much has been released / remains in escrow                    | `get_total_released` / `get_escrow_balance`                                   |
| Check if an engagement is finished                                     | `get_is_engagement_complete`                                                  |
| Show milestone unlock progress for a bar                               | `get_unlock_progress`                                                         |
| Show a recruiter's / company's star rating                             | `get_recruiter_rating` / `get_company_rating`                                 |
| Check whether I already rated someone                                  | `is_recruiter_rated` / `is_company_rated`                                     |
| Show pending milestone amendment / its TTL                             | `get_pending_amendment` / `get_amendment_ttl`                                 |
| Show the split-amendment re-proposal cooldown                          | `get_amendment_reprop_cooldown`                                               |
| Check whether one entry point is paused                                | `is_function_paused` ([details](#per-function-pause-and-sensitive-functions)) |
| List the setters that need cosigner approval                           | `get_sensitive_functions` ([details](#per-function-pause-and-sensitive-functions)) |
| Show amendment history for a milestone                                 | `get_amendment_log`                                                           |
| Show arbiter vote tally on a dispute                                   | `get_arbiter_votes`                                                           |
| Show why a milestone is in dispute                                     | `get_dispute_reason`                                                          |
| Check that one evidence item is in a milestone's committed proof set   | `verify_proof_inclusion` / `get_proof_merkle_root`                            |
| Show replacement history / reason                                      | `get_replacement_count` / `get_replacement_reason` / `get_replacement_record` |
| Show everything that happened on an engagement, in order               | `get_engagement_timeline`                                                     |
| Show past disputes / status transitions                                | `get_dispute_history` / `get_status_history`                                  |
| Show a recruiter's / co-recruiter's bond                               | `get_recruiter_bond` / `get_co_recruiter_bond`                                |
| Fetch the contract PDF / metadata hash                                 | `get_contract_pdf_hash` / `get_metadata_hash`                                 |
| Is the contract (or one engagement) paused?                            | `is_paused` / `is_engagement_paused`                                          |
| Load current config in one call (indexers)                             | `get_config_snapshot`                                                         |
| Fetch a single config value                                            | `get_version`, `get_min_amount`, `get_platform_fee`, `get_allowed_tokens`, …  |
| Show a pending negotiated cancellation | `get_pending_cancellation` |
| Show a pending partial confirmation for a milestone | `get_pending_partial_confirmation` |
| Show a pending dispute settlement for a milestone | `get_pending_dispute_settlement` |
| Show a company team member's role | `get_company_member_role` |
| Show the emergency signer set and threshold | `get_emergency_signers` |
| Read the paused-engagement escape delay | `get_pause_escape_ledgers` ([details](#hard-end-dates-and-the-paused-engagement-escape-hatch)) |
| Show the in-flight emergency signer rotation vote | `get_signer_rotation_vote` |
| Show open dispute count on an engagement                               | `get_active_dispute_count`                                                    |
| Show a pending platform-fee change, or the fee-change delay | `get_scheduled_fee` / `get_fee_change_delay` ([details](#scheduled-platform-fee-changes-541)) |
| Show who holds the pauser / fee manager / arbiter pool manager role    | `get_pauser` / `get_fee_manager` / `get_arbiter_pool_manager` ([details](#role-based-admin-pauser-fee-manager-arbiter-pool-manager)) |
| Get a recruiter's recency-weighted rating | `get_recruiter_recent_rating` ([details](#recency-weighted-recruiter-rating-596)) |
| List disputes awaiting an arbiter's vote | `get_pending_votes` / `get_pending_vote_count` ([details](#arbiter-dispute-inbox-568)) |
| List disputes a delegate can vote on behalf of its principals | `get_pending_votes_as_delegate` ([details](#arbiter-dispute-inbox-568)) |
| Get a recruiter's verification expiry ledger | `get_recruiter_verification_expiry` ([details](#recruiter-verification-expiry-597)) |
| Read the retention proof deadline | `get_retention_proof_deadline` ([details](#retention-milestone-proof-deadline-555)) |

#### Engagement Queries

| Function                       | Arguments                     | Return Type              |
| ------------------------------ | ----------------------------- | ------------------------ |
| `get_engagement`               | `engagement_id: String`       | `Engagement`             |
| `get_engagement_summary`       | `engagement_id: String`       | `EngagementSummary`      |
| `get_is_engagement_complete`   | `engagement_id: String`       | `bool`                   |
| `get_active_dispute_count`     | `engagement_id: String`       | `u32`                    |
| `get_unlock_progress`          | `engagement_id: String`       | `(u32, u32)`             |
| `get_metadata_hash`            | `engagement_id: String`       | `Option<String>`         |
| `get_contract_pdf_hash`        | `engagement_id: String`       | `Option<String>`         |
| `get_total_released`           | `engagement_id: String`       | `i128`                   |
| `get_escrow_balance`           | `engagement_id: String`       | `i128`                   |
| `batch_get_engagement_summary` | `engagement_ids: Vec<String>` | `Vec<EngagementSummary>` |

`batch_get_engagement_summary(engagement_ids: Vec<String>) -> Vec<EngagementSummary>`
returns the same [`EngagementSummary`](#engagementsummary) shape as
`get_engagement_summary`, but for many engagements in one call — letting a
dashboard render a list view without one round-trip per row.

- **Max batch size**: 20 IDs per call; passing more than 20 panics with
  `"too many IDs"`.
- **Unknown IDs**: silently skipped rather than causing a panic — the
  returned vector may be shorter than `engagement_ids` when some entries
  don't exist. Unlike `get_engagement_summary`, which panics with
  `EngagementNotFound` for a single missing ID, the batch variant never
  panics on missing entries; check the length (or missing `id` values) of
  the result if you need to detect which IDs were skipped.

#### Milestone Queries

| Function                         | Arguments                                       | Return Type            |
| -------------------------------- | ----------------------------------------------- | ---------------------- |
| `get_milestone`                  | `engagement_id: String`, `milestone_index: u32` | `Milestone`            |
| `get_all_milestone_statuses`     | `engagement_id: String`                         | `Vec<MilestoneStatus>` |
| `is_milestone_unlockable`        | `engagement_id: String`, `milestone_index: u32` | `bool`                 |
| `ledgers_until_unlock`           | `engagement_id: String`, `milestone_index: u32` | `u32`                  |
| `get_estimated_unlock_seconds`   | `engagement_id: String`, `milestone_index: u32` | `u64`                  |
| `is_milestone_due_soon`          | `engagement_id: String`, `milestone_index: u32` | `bool`                 |
| `is_milestone_due_soon_notified` | `engagement_id: String`, `milestone_index: u32` | `bool`                 |
| `get_arbiter_votes`              | `engagement_id: String`, `milestone_index: u32` | `ArbiterVoteCounts`    |
| `get_dispute_reason`             | `engagement_id: String`, `milestone_index: u32` | `Option<String>`       |

#### Engagement Listing & Counting

| Function                          | Arguments                                                             | Return Type   |
| --------------------------------- | --------------------------------------------------------------------- | ------------- |
| `get_engagement_count`            | —                                                                     | `u64`         |
| `get_company_engagement_count`    | `company: Address`                                                    | `u32`         |
| `get_engagements_by_company`      | `company: Address`, `page: u32`, `page_size: u32`                     | `Vec<String>` |
| `get_company_active_count`        | `company: Address`                                                    | `u32`         |
| `get_engagement_ids_by_status`    | `status: EngagementStatus`, `page: u32`, `page_size: u32`             | `Vec<String>` |
| `get_engagement_count_by_status`  | `status: EngagementStatus`                                            | `u32`         |
| `get_engagements_by_amount_range` | `min_amount: i128`, `max_amount: i128`, `page: u32`, `page_size: u32` | `Vec<String>` |
| `get_engagement_count_by_amount`  | `min_amount: i128`, `max_amount: i128`                                | `u32`         |
| `get_public_engagement_ids`       | `page: u32`, `page_size: u32`                                         | `Vec<String>` |

`get_engagement_ids_by_status` paginates the **filtered** result, so page 0 always
holds the first `page_size` matches regardless of how many non-matching
engagements they are interleaved with. It scans every engagement record, since
status lives on the engagement rather than in a per-status index — prefer the
per-company / per-recruiter queries when the party is already known. Its backing
index is populated at `create_engagement`, so engagements created before this
function was deployed are not enumerated (their records stay readable via
`get_engagement`).

`page` is 0-indexed and `status` accepts any
[`EngagementStatus`](#engagementstatus) variant, so
`get_engagement_ids_by_status(EngagementStatus::Active, 0, 50)` returns the
first 50 IDs currently in `Active` status. A `page_size` of `0` returns an
empty vec rather than erroring or falling back to a default size; an unset
caller-side page size therefore silently yields nothing. Requesting a page
past the last match also returns an empty vec, so iterate until a page comes
back empty instead of precomputing a page count
(`get_engagement_count_by_status` can size one, but its count shifts as
engagements change status between calls). Results reflect each engagement's
status at call time, and index entries whose engagement record has expired
from storage are skipped rather than returned stale.

`get_engagements_by_amount_range` works the same way, filtering on each
engagement's `total_amount` instead of its status. The range
`[min_amount, max_amount]` is inclusive on both ends, so
`get_engagements_by_amount_range(1_000, 1_000, 0, 50)` returns engagements of
exactly `1_000`. Pagination follows the rules above: `page` is 0-indexed over
the **filtered** matches, a `page_size` of `0` returns an empty vec, and a page
past the last match comes back empty. `get_engagement_count_by_amount` returns
the total number of matches for the same range and can size a pagination loop.
Both functions scan the full engagement index, share its coverage caveat for
engagements created before the index existed, and skip expired records. Both
panic with `"InvalidAmountRange"` when `min_amount > max_amount`; the paginated
query checks `page_size == 0` first, so a zero page size returns an empty vec
even for an inverted range.

##### Engagement visibility

Every engagement has an `is_public` flag. It is copied from
`EngagementConfig::is_public` in `create_engagement` and defaults to `false` in
the usual config. Only `get_public_engagement_ids` reads it, and that function
returns the IDs of engagements created with `is_public: true`.

```rust
let mut config = default_config();
config.is_public = true;               // opt in at creation
client.create_engagement(/* ..., */ &config);

let page0 = client.get_public_engagement_ids(&0, &50); // first 50 public IDs
```

- **It is a listing flag, not access control.** A private engagement is only
  left out of this one enumeration. Soroban ledger state is public, so a
  private engagement stays fully readable by anyone who knows its ID
  (`get_engagement`, `get_engagement_summary`, …). It also still appears in
  `get_engagement_ids_by_status`, `get_engagements_by_amount_range`,
  `get_engagements_by_company` and `get_engagements_by_recruiter`, and in
  every event it emits. Never use `is_public: false` to hide sensitive data.
- **It is fixed at creation.** No function flips `is_public` later, and it is
  not an amendable field. To change visibility you need a new engagement.
- **It is independent of status.** Completed, cancelled and expired public
  engagements are still listed. Filter on status client-side if you only want
  open roles.
- **Pagination** works like `get_engagement_ids_by_status`. `page` is
  0-indexed over the **public** matches only, `page_size == 0` returns an empty
  vec, and a page past the last match comes back empty, so iterate until you
  get an empty page. No count function exists for public engagements.
- **Cost and coverage** are also the same as `get_engagement_ids_by_status`.
  The function walks `DataKey::AllEngagements` in creation order and loads
  each record until it has filled the requested page. Late pages therefore
  cost more, and a sparse public set means scanning many private records.
  Engagements missing from that index, and index entries whose record has
  expired, are skipped.

#### Amendment Queries

| Function                | Arguments                                       | Return Type                 |
| ----------------------- | ----------------------------------------------- | --------------------------- |
| `get_amendment_log`     | `engagement_id: String`, `milestone_index: u32` | `Vec<AmendmentEntry>`       |
| `get_pending_amendment` | `engagement_id: String`, `milestone_index: u32` | `Option<AmendmentProposal>` |
| `get_amendment_ttl`     | —                                               | `u32`                       |

#### Feedback Rating Queries

| Function               | Arguments               | Return Type     |
| ---------------------- | ----------------------- | --------------- |
| `get_recruiter_rating` | `recruiter: Address`    | `RatingSummary` |
| `get_company_rating`   | `company: Address`      | `RatingSummary` |
| `is_recruiter_rated`   | `engagement_id: String` | `bool`          |
| `is_company_rated`     | `engagement_id: String` | `bool`          |

An address that has never been rated returns a zeroed summary rather than
panicking, so new recruiters and companies render without a prior existence
check. Always check `count` before presenting `average_x100` — a `0` average
means "no ratings yet", not "rated zero".

#### Replacement Queries

| Function                 | Arguments                                         | Return Type                 |
| ------------------------ | ------------------------------------------------- | --------------------------- |
| `get_replacement_reason` | `engagement_id: String`, `replacement_index: u32` | `Option<String>`            |
| `get_replacement_count`  | `engagement_id: String`                           | `u32`                       |
| `get_replacement_record` | `engagement_id: String`, `replacement_index: u32` | `Option<ReplacementRecord>` |

#### Contract Config Getters

| Function                         | Arguments | Return Type      |
| -------------------------------- | --------- | ---------------- |
| `get_version`                    | —         | `String`         |
| `get_min_amount`                 | —         | `i128`           |
| `get_platform_fee`               | —         | `(u32, Address)` |
| `get_fee_tiers`                  | —         | `Vec<FeeTier>`   |
| `get_ledgers_per_day`            | —         | `u32`            |
| `get_max_retention_days`         | —         | `u32`            |
| `get_max_milestones`             | —         | `u32`            |
| `get_max_replacements`           | —         | `u32`            |
| `get_max_active_per_company`     | —         | `u32`            |
| `get_inactivity_timeout_ledgers` | —         | `u32`            |
| `get_storage_ttl_extend_to`      | —         | `u32`            |
| `get_confirm_window`             | —         | `u32`            |
| `get_dispute_window`             | —         | `u32`            |
| `get_max_proof_hash_length`      | —         | `u32`            |
| `get_arbiter_fee`                | —         | `u32`            |
| `get_upgrade_lock_duration`      | —         | `u32`            |
| `get_amendment_reprop_cooldown`  | —         | `u32`            |
| `get_due_soon_window`            | —         | `u32`            |
| `get_allowed_tokens`             | —         | `Vec<Address>`   |
| `get_config_snapshot`            | —         | `ConfigSnapshot` |

`get_config_snapshot` returns every admin-configurable parameter above in a
single read-only call, so off-chain indexers do not need ~20 separate
round-trips to reconstruct the current configuration. Each field is sourced from
the same accessor its dedicated getter uses — including the defaults applied to
parameters that were never explicitly set — and because the whole struct is read
within one invocation the values are mutually consistent, with no window for an
admin transaction to land between two reads and yield a torn view.

#### Admin & Contract State

| Function               | Arguments               | Return Type       |
| ---------------------- | ----------------------- | ----------------- |
| `is_paused`            | —                       | `bool`            |
| `is_engagement_paused` | `engagement_id: String` | `bool`            |
| `get_admin`            | —                       | `Address`         |
| `get_pending_admin`    | —                       | `Option<Address>` |
| `get_contract_health`  | —                       | `ContractHealth`  |

`get_contract_health()` bundles the most commonly polled diagnostic fields
into a single read-only call, so an off-chain keeper or status page doesn't
need four separate round-trips:

| Field                    | Type      | Description                                                                                                                          |
| ------------------------ | --------- | ------------------------------------------------------------------------------------------------------------------------------------ |
| `paused`                 | `bool`    | Whether the global pause switch is engaged. `false` if never set.                                                                    |
| `admin`                  | `Address` | The current contract admin.                                                                                                          |
| `version`                | `String`  | Contract version string set via `set_version`; falls back to the default version string if never set.                                |
| `total_engagement_count` | `u64`     | Total number of engagements ever created — monotonic, so cancelled/completed engagements stay counted and the value never decreases. |

Each call also emits a `contract_health_snapshot` event carrying the same
`ContractHealth` value, so keepers polling this view show up on-chain rather
than only in RPC access logs.

### Milestone Confirmation Functions

HireSettle provides three milestone confirmation paths with different authorization, preconditions, and semantics. The canonical single-milestone `confirm_milestone` is documented here as a reference point so the two batch / force variants can be contrasted against it.

---

#### `confirm_milestone` — Single Milestone (Reference)

Contract function reference: [confirm_milestone](file:///C:/Users/Shepherd/projects/hiresettle-contract/contracts/hiresettle/src/lib.rs#L1169-L1286)

**Caller**: The engagement's `company` address. Requires authentication (`company.require_auth()`).

**Preconditions**:

- Engagement status is `Active`.
- Milestone status is `ProofSubmitted` (recruiter has already submitted a proof hash).
- **Sequential confirmation** (Issue #67): every milestone with a lower index must already be in `Confirmed` or `Resolved` status. A later milestone cannot leapfrog an earlier unfinished one.
- For `Retention` milestones: `env.ledger().sequence() >= milestone.valid_after_ledger`. The retention time-gate is re-verified at confirmation time even if `unlock_milestone` was already called, preventing a company from accidentally confirming before the window truly elapses.
- Contract is not paused.

**Payment / Side effects**:

- The gross share is `engagement.total_amount × milestone.payment_percent ÷ 100`. From this, `milestone.replacement_paid_out` is subtracted (Issue #183) so escrow topped up _after_ a replacement reset still reaches the recruiter rather than getting permanently stuck in the contract.
- Platform fee (bps × gross share ÷ 10 000) is transferred to the treasury. See [Platform Fee](#platform-fee) for how `bps` is configured and its 5% cap.
- The net remainder is distributed to the recruiter (and co-recruiter, if configured, per `recruiter_split_bps`).
- Milestone moves to `Confirmed`; engagement moves to `Completed` if this was the last outstanding milestone.
- Emits `milestone_confirmed` with `(milestone_index, payment)`.

---

#### `batch_confirm_milestones` — Atomic Multi-Milestone Confirmation

Contract function reference: [batch_confirm_milestones](file:///C:/Users/Shepherd/projects/hiresettle-contract/contracts/hiresettle/src/lib.rs#L3195-L3332)

Confirms several milestones in one transaction with a single company signature and all-or-nothing semantics. Useful when a batch of milestones (e.g. placement + 30-day retention) have proof submitted and the company wants to release them together.

**Caller**: The engagement's `company` address. Requires authentication (`company.require_auth()`).

**Arguments**:

- `milestone_indices: Vec<u32>` — ordered list of milestone indices to confirm. Must be non-empty (panics with `EmptyIndices` otherwise).

**Preconditions** (validated for every index in the batch _before_ any state mutation or transfer):

- Engagement status is `Active`.
- Each target milestone is in `ProofSubmitted` status.
- For each `Retention` milestone in the batch: `current_ledger >= valid_after_ledger`.
- **Sequential confirmation (Issue #67 / #184)**: For every index `idx` in the batch, _all_ milestones with index `< idx` must be either (a) already `Confirmed` or `Resolved` on-chain, _or_ (b) present somewhere in `milestone_indices` itself. This allows a single batch to close a contiguous gap of unfinished milestones — e.g. confirming indices `[0, 1, 2]` atomically even if none of them were previously confirmed — while still forbidding index `[2]` without index `[1]`.

**Differences from single `confirm_milestone`**:

| Aspect                        | `confirm_milestone`                                                         | `batch_confirm_milestones`                                                                                                                                               |
| ----------------------------- | --------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Scope / signature             | One `milestone_index` per tx.                                               | `milestone_indices: Vec<u32>` — arbitrary count per tx.                                                                                                                  |
| Atomicity                     | Single call per milestone. tx failure leaves prior milestones confirmed.    | **Validate-all first, then mutate-all.** Any failing precondition in the batch rejects the entire transaction — no partial confirmations and no stuck half-paid batches. |
| Sequential rule               | Only prior on-chain `Confirmed`/`Resolved` milestones count.                | Prior milestones may be either on-chain done **or** another entry in the same batch.                                                                                     |
| Replacement paid-out handling | Deducts `milestone.replacement_paid_out` from the gross share (Issue #183). | **Does not deduct** `replacement_paid_out` — always pays the full `total_amount × payment_percent ÷ 100` gross share.                                                    |
| Completion check              | Checked once per call.                                                      | Checked once _after_ the loop, so a batch that closes the final milestone(s) transitions the engagement to `Completed` and emits exactly one `engagement_completed`.     |
| Events per milestone          | One `milestone_confirmed` event.                                            | One `milestone_confirmed` event **per index** in the batch.                                                                                                              |

**Payment / Side effects**:

- Identical per-milestone payout path (platform fee → treasury, net payout → recruiter(s), `released_amount` += gross) but **without** the `replacement_paid_out` subtraction (see above).
- Milestones move to `Confirmed` in batch order; if the batch exhausts the engagement, engagement → `Completed`.

---

#### `force_confirm_milestone` — Confirm-Window Timeout Override

Contract function reference: [force_confirm_milestone](file:///C:/Users/Shepherd/projects/hiresettle-contract/contracts/hiresettle/src/lib.rs#L3404-L3519)

A permissionless keeper function that force-confirms a milestone whose proof was submitted but the company never acted on it within the configured confirm window. This is the "auto-confirm" safety net advertised in the feature table: it guarantees the recruiter eventually gets paid if the deliverable is not disputed, even if the company goes silent.

**Caller**: **Any** address. `caller.require_auth()` is checked (so a real signature is required) but no role-based restriction is applied. The company, recruiter, an arbiter, or an unaffiliated keeper bot may all invoke it.

**Preconditions**:

- Engagement status is `Active`.
- Milestone status is exactly `ProofSubmitted`.
- **Confirm window has elapsed** — the timeout gate. See "Confirm Window" subsection below.
- Contract is not paused.

**Preconditions that `confirm_milestone` enforces but `force_confirm_milestone` intentionally skips**:

- **No sequential-confirmation check**: A later milestone whose own confirm window has elapsed can be force-confirmed even if earlier milestones are still open. This keeps the timeout path usable even if an earlier milestone is stuck in a dispute.
- **No retention time-gate re-check**: `force_confirm_milestone` does not re-verify `valid_after_ledger`. A `Retention` milestone in `ProofSubmitted` status has, by definition, already been unlocked (either by `unlock_milestone` or because it was a `Placement`), so the time-gate is not re-tested.
- **No replacement paid-out deduction**: Always pays the full gross share, matching `batch_confirm_milestones` and contrasting with single `confirm_milestone`.

**Confirm Window (Timeout Condition)**

The confirm window is a global admin-configured ledger delta stored under `DataKey::ConfirmWindow`. It is managed by two admin/read functions:

- [set_confirm_window](file:///C:/Users/Shepherd/projects/hiresettle-contract/contracts/hiresettle/src/lib.rs#L3355-L3362) — `set_confirm_window(env, admin, ledgers)`. Admin only. Sets the confirm-window ledger delta and emits `confirm_window_set`.
- [get_confirm_window](file:///C:/Users/Shepherd/projects/hiresettle-contract/contracts/hiresettle/src/lib.rs#L3365-L3370) — `get_confirm_window(env) -> u32`. Read-only. Returns the active window; defaults to `DEFAULT_CONFIRM_WINDOW_LEDGERS = 86_400` (≈ 5 calendar days at 5 s / ledger) if admin has never set one.

The force-confirm gate inside `force_confirm_milestone` is the **strict greater-than** inequality:

```
current_ledger  >  milestone.proof_submitted_at  +  confirm_window
```

If this does not hold, the call panics with `ConfirmWindowNotElapsed`. In particular, equality (`==`) is **not** sufficient: callers must wait one additional ledger past the deadline.

`proof_submitted_at` is populated by `submit_proof` at the moment the recruiter's proof hash is accepted, and is part of the on-chain `Milestone` struct.

**Differences from single `confirm_milestone` (summary)**:

| Aspect                         | `confirm_milestone`        | `force_confirm_milestone`                                                                                                                      |
| ------------------------------ | -------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------- |
| Caller restriction             | `company` only.            | **Any** authenticated address (permissionless).                                                                                                |
| Gate                           | Company signature.         | Confirm-window elapsed since `proof_submitted_at`.                                                                                             |
| Sequential rule                | Enforced.                  | Skipped.                                                                                                                                       |
| Retention time-gate re-checked | Yes.                       | No.                                                                                                                                            |
| Replacement paid-out handling  | Deducted from gross share. | Not deducted.                                                                                                                                  |
| Authorization path             | `company.require_auth()`.  | `caller.require_auth()` with no role check.                                                                                                    |
| Emitted event                  | `milestone_confirmed`.     | **`milestone_force_confirmed`** (distinct symbol for off-chain indexers to distinguish timeout-driven payouts from genuine company approvals). |

**Payment / Side effects**:

- Identical transfer mechanics to `confirm_milestone` (gross share, platform fee deduction, recruiter / co-recruiter distribution) except without the `replacement_paid_out` subtraction.
- Milestone → `Confirmed`; engagement → `Completed` if this closes the last outstanding milestone.
- Emits `milestone_force_confirmed` with `(milestone_index, payment)`.

---

## Milestone Receipts, Invoice References & External References (#669, #572, #790)

Every confirmed milestone can carry three pieces of off-chain reconciliation data: a **payout receipt** written on-chain at confirmation, a recruiter-supplied **invoice reference** that is locked once the milestone is confirmed, and an engagement-level **external reference** from an ATS or job board that is unique per company.

### `MilestoneReceipt`

`get_milestone_receipt(engagement_id, milestone_index)` returns `Option<MilestoneReceipt>`:

| Field | Type | Meaning |
|-------|------|---------|
| `milestone_index` | `u32` | Index of the confirmed milestone. |
| `confirmed_by` | `Option<Address>` | Who confirmed: the company, a co-signer, a team member, the placement oracle, or the `force_confirm_milestone` caller. `None` for permissionless auto-confirmation in `close_engagement_at_end`. |
| `confirmed_at_ledger` | `u32` | Ledger of the confirmation. |
| `payment` | `i128` | Gross amount released by the confirmation, before the platform fee. |
| `invoice_ref` | `Option<String>` | Invoice reference set before confirmation (see below), if any. |
| `note_hash` | `Option<String>` | Optional note hash (e.g. an IPFS CID) the company attached when confirming (#665). |
| `bonus` | `i128` | Gross performance bonus paid with the confirmation, before the platform fee and withholding; `0` when none was paid (#777). |

A receipt is written by the confirmation paths below. A re-confirmation after a replacement overwrites the receipt. Milestones that reach `Resolved` through dispute arbitration have no receipt; their payout is reported by the `dispute_resolved` event.

| Confirmation path | Writes receipt |
|-------------------|----------------|
| `confirm_milestone`, `confirm_milestone_with_note`, `confirm_placement_with_salary` | Yes (shared confirmation core) |
| `confirm_milestone_signed` (relayed, signed confirmation) | Yes (shared confirmation core) |
| `oracle_confirm_milestone` | Yes, with `confirmed_by` set to the oracle |
| `batch_confirm_milestones` | Yes, one per milestone |
| `accept_partial_confirmation` | Yes |
| `force_confirm_milestone` | Yes, with `confirmed_by` set to the caller |
| `close_engagement_at_end` | Yes, with `confirmed_by` set to `None` |

### `milestone_payout` event

Every receipt write emits:

```
("milestone_payout", engagement_id) with (milestone_index, amount, confirmed_by, invoice_ref)
```

`amount` is the gross payment, `confirmed_by` is `Option<Address>` and `invoice_ref` is `Option<String>`, matching the receipt fields above.

### Invoice references

A recruiter (or their co-signer) attaches an invoice reference to a milestone so the payout can be reconciled off-chain. It can be corrected repeatedly until the milestone is confirmed; after that it is locked.

```rust
client.set_milestone_invoice_ref(
    &recruiter,
    &engagement_id,
    &0,                                              // milestone_index
    &String::from_str(&env, "INV-2026-0001"),        // invoice_ref, 1..=64 chars
);

let invoice = client.get_milestone_invoice_ref(&engagement_id, &0);
// Some(String("INV-2026-0001"))

let receipt = client.get_milestone_receipt(&engagement_id, &0).unwrap();
assert_eq!(receipt.invoice_ref, invoice);       // copied into the receipt on confirmation
```

`set_milestone_invoice_ref(recruiter, engagement_id, milestone_index, invoice_ref)`:

- **Authorisation:** `recruiter` must authorise the call and be the engagement's recruiter or a recruiter co-signer.
- **Lock:** the reference is locked once the milestone is `Confirmed` or `Resolved`. A replacement that resets a placement milestone to `Pending` unlocks it again.
- **Event:** `("milestone_invoice_ref_set", engagement_id)` with `(milestone_index, invoice_ref)`.
- **Uniqueness:** a reference is unique per company (#790). Setting the same reference on a second milestone of the same company panics. When the company changes via `transfer_company`, the references move to the new company and the transfer panics if it already uses one of them.

Lookups:

- `get_milestone_invoice_ref(engagement_id, milestone_index) -> Option<String>`
- `get_milestone_by_invoice_ref(company, invoice_ref) -> Option<(String, u32)>` returns the `(engagement_id, milestone_index)` holding the reference for that company.

**Panics** from `set_milestone_invoice_ref`:

| Panic | Cause |
|-------|-------|
| `ContractPaused` | The contract is paused. |
| `EngagementPaused` | The engagement is paused. |
| `InvoiceRefEmpty` | `invoice_ref` is empty. |
| `InvoiceRefTooLong` | `invoice_ref` is longer than 64 characters. |
| `engagement is not active` | The engagement is in a terminal status. |
| `unauthorized` | The caller is not the recruiter or a recruiter co-signer. |
| `invalid milestone index` | `milestone_index` is out of bounds. |
| `InvoiceRefLocked` | The milestone is already `Confirmed` or `Resolved`. |
| `DuplicateInvoiceRef` | Another milestone of the company already holds this reference. |

### External references

An engagement can be created with an external reference from an ATS or job board in `EngagementConfig::external_ref: Option<String>` (passed as the last argument of `create_engagement`).

- **Validation:** the reference must be 1..=64 characters.
- **Uniqueness:** a reference is unique per company. Creating an engagement with a reference the company already uses panics with `DuplicateExternalRef`.
- **Transfers:** after `transfer_company` the reference is found under the new company only. If the new company already uses the reference for a different engagement, the transfer panics with `DuplicateExternalRef`.
- **Retention:** mappings are kept after the engagement ends, so a reference stays reserved for its company.

```rust
let found = client.get_engagement_by_external_ref(&company, &String::from_str(&env, "ATS-4521"));
// Some(String("eng-001")) while the engagement created with that reference exists
```

`get_engagement_by_external_ref(company, external_ref) -> Option<String>` returns the engagement id. `get_engagement_external_ref(engagement_id) -> Option<String>` returns the reference an engagement was created with.

**Panics** from external reference validation:

| Panic | Cause |
|-------|-------|
| `ExternalRefEmpty` | The reference is empty. |
| `ExternalRefTooLong` | The reference is longer than 64 characters. |
| `DuplicateExternalRef` | The company already uses this reference (on creation or on `transfer_company`). |


## Events

The contract emits Soroban events for all state transitions. Events are grouped by feature area below. Each event's first topic is its symbol name; `engagement_id` appears as a second topic for engagement-scoped events.

### Admin & Contract Config

| Event                        | Topics          | Payload           | Trigger                          |
| ---------------------------- | --------------- | ----------------- | -------------------------------- |
| `platform_fee_set`           | —               | `(bps, treasury)` | `set_platform_fee`               |
| `fee_tiers_set`              | —               | `tiers.len()`     | `set_fee_tiers`                  |
| `version_set`                | —               | `version`         | `set_version`                    |
| `min_amount_set`             | —               | `amount`          | `set_min_amount`                 |
| `paused`                     | —               | `admin`           | `pause`                          |
| `unpaused`                   | —               | `admin`           | `unpause`                        |
| `admin_nominated`            | —               | `new_admin`       | `nominate_admin`                 |
| `admin_claimed`              | —               | `nominee`         | `claim_admin`                    |
| `admin_renounced`            | —               | `final_ledger`    | `renounce_admin`                 |
| `max_replacements_set`       | —               | `count`           | `set_max_replacements`           |
| `ledgers_per_day_set`        | —               | `value`           | `set_ledgers_per_day`            |
| `max_retention_days_set`     | —               | `days`            | `set_max_retention_days`         |
| `max_milestones_set`         | —               | `count`           | `set_max_milestones`             |
| `max_active_per_company_set` | —               | `count`           | `set_max_active_per_company`     |
| `inactivity_timeout_set`     | —               | `ledgers`         | `set_inactivity_timeout_ledgers` |
| `storage_ttl_extend_to_set`  | —               | `ledgers`         | `set_storage_ttl_extend_to`      |
| `confirm_window_set`         | —               | `ledgers`         | `set_confirm_window`             |
| `dispute_window_set`         | —               | `ledgers`         | `set_dispute_window`             |
| `upgrade_lock_duration_set`  | —               | `ledgers`         | `set_upgrade_lock_duration`      |
| `max_proof_hash_length_set`  | —               | `len`             | `set_max_proof_hash_length`      |
| `arbiter_fee_set`            | —               | `bps`             | `set_arbiter_fee`                |
| `arbiter_vote_deadline_set`  | —               | `ledgers`         | `set_arbiter_vote_deadline`      |
| `due_soon_window_set`        | —               | `ledgers`         | `set_due_soon_window`            |
| `amendment_reprop_cooldown_set` | —            | `ledgers`         | `set_amendment_reprop_cooldown`  |
| `engagement_paused`          | `engagement_id` | `admin`           | `pause_engagement`               |
| `engagement_unpaused`        | `engagement_id` | `admin`           | `unpause_engagement`             |
| `token_allowlisted`          | —               | `token`           | `add_allowed_token`              |
| `token_removed`              | —               | `token`           | `remove_allowed_token`           |
| `allowlist_enabled_set`      | —               | `enabled`         | `set_token_allowlist_enabled`    |
| `super_arbiter_set`          | —               | `super_arbiter`   | `set_super_arbiter`              |
| `super_arbiter_deadline_set` | —               | `ledgers`         | `set_super_arbiter_deadline`     |

### Upgrade

| Event              | Topics | Payload                                 | Trigger                                       |
| ------------------ | ------ | --------------------------------------- | --------------------------------------------- |
| `upgrade_proposed` | —      | `(new_wasm_hash, execute_after_ledger, audit_report_hash)` | `propose_upgrade`                             |
| `upgrade_executed` | —      | `(new_wasm_hash, audit_report_hash)`    | `execute_upgrade` (permissionless after lock) |
| `upgrade_cancelled` | —     | `(new_wasm_hash, audit_report_hash)`    | `cancel_upgrade`                              |

### Engagement Lifecycle

| Event                     | Topics          | Payload                                         | Trigger                                                 |
| ------------------------- | --------------- | ----------------------------------------------- | ------------------------------------------------------- |
| `engagement_created`      | `engagement_id` | `engagement_id`                                 | `create_engagement`                                     |
| `engagement_offered`      | `engagement_id` | `(company, recruiter, total_amount)`            | `create_engagement` with `require_recruiter_acceptance` |
| `engagement_accepted`     | `engagement_id` | `recruiter`                                     | `accept_engagement`                                     |
| `offer_withdrawn`         | `engagement_id` | `refund`                                        | `withdraw_offer`                                        |
| `open_offer_created`      | `engagement_id` | `(company, eligible_recruiters, total_amount)`  | `create_open_engagement`                                |
| `open_offer_claimed`      | `engagement_id` | `recruiter`                                     | `accept_engagement` on an open offer                    |
| `counter_offer_proposed`  | `engagement_id` | `(recruiter, total_amount, milestone_percents)` | `counter_offer`                                         |
| `counter_offer_accepted`  | `engagement_id` | `(company, old_total, new_total)`               | `accept_counter_offer`                                  |
| `counter_offer_rejected`  | `engagement_id` | `(company, recruiter)`                          | `reject_counter_offer`                                  |
| `counter_offer_withdrawn` | `engagement_id` | `recruiter`                                     | `withdraw_counter_offer`                                |
| `stray_tokens_recovered`  | `token`         | `(to, amount)`                                  | `recover_stray_tokens` / its accepted config change     |
| `payout_credited`         | `recipient`     | `(engagement_id, token, amount)`                | Any payout on a `pull_payouts` engagement               |
| `payouts_claimed`         | `recruiter`     | `(token, amount)`                               | `claim_payouts`                                         |
| `engagement_cancelled`    | `engagement_id` | `refund`                                        | `cancel_engagement` (company + recruiter)               |
| `engagement_expired`      | `engagement_id` | `refund`                                        | `expire_engagement` (permissionless keeper)             |
| `engagement_completed`    | `engagement_id` | `(engagement_id, released_amount, ledger)`      | Final milestone confirmed                               |
| `engagement_closed_at_end` | `engagement_id` | `(released_amount, refund)`                    | `close_engagement_at_end` (permissionless after deadline) |
| `emergency_exit`          | `engagement_id` | `caller`                                        | `emergency_exit` (company or recruiter after escape delay) |
| `escrow_topped_up`        | `engagement_id` | `(amount, total_amount)`                        | `top_up_escrow`                                         |
| `company_transferred`     | `engagement_id` | `(old_company, new_company)`                    | `transfer_company_role`                                 |
| `recruiter_transferred`   | `engagement_id` | `(old_recruiter, new_recruiter)`                | `accept_recruiter_transfer`                             |
| `status_changed`          | `engagement_id` | `(old_status, new_status)`                      | Any engagement status transition                        |

### Milestone

| Event                       | Topics          | Payload                                                            | Trigger                                                                                                                                                    |
| --------------------------- | --------------- | ------------------------------------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `milestone_unlocked`        | `engagement_id` | `(milestone_index, valid_after_ledger, unlocked_at_ledger)`        | `unlock_milestone`                                                                                                                                         |
| `milestone_due_soon`        | `engagement_id` | `(milestone_index, valid_after_ledger, ledgers_remaining, window)` | `notify_milestone_due_soon` (permissionless keeper)                                                                                                        |
| `proof_submitted`           | `engagement_id` | `milestone_index`                                                  | `submit_proof` / `submit_proof_root` (first submission)                                                                                                    |
| `proof_resubmitted`         | `engagement_id` | `(milestone_index, old_hash, proof_hash)`                          | `submit_proof` / `submit_proof_root` (resubmission)                                                                                                        |
| `proof_root_submitted`      | `engagement_id` | `(milestone_index, merkle_root)`                                   | `submit_proof_root` (after `proof_submitted` / `proof_resubmitted`)                                                                                        |
| `milestone_confirmed`       | `engagement_id` | `(milestone_index, payment)`                                       | `confirm_milestone` / `batch_confirm_milestones`                                                                                                           |
| `milestone_force_confirmed` | `engagement_id` | `(milestone_index, payment)`                                       | `force_confirm_milestone` (permissionless after window)                                                                                                    |
| `milestone_status_changed`  | `engagement_id` | `(milestone_index, old_status, new_status)`                        | Any milestone status transition                                                                                                                            |
| `platform_fee_collected`    | `engagement_id` | `(milestone_index, fee_amount, treasury)`                          | Milestone confirmation when fee > 0. With [multiple treasuries](#multiple-treasuries-540), one event per treasury with that treasury's share as the amount |

### Dispute

| Event                            | Topics          | Payload                                              | Trigger                                               |
| -------------------------------- | --------------- | ---------------------------------------------------- | ----------------------------------------------------- |
| `dispute_raised`                 | `engagement_id` | `(milestone_index, reason)`                          | `raise_dispute`                                       |
| `arbiter_voted`                  | `engagement_id` | `(milestone_index, approve)`                         | `cast_arbiter_vote`                                   |
| `dispute_resolved`               | `engagement_id` | `(milestone_index, approved)`                        | Quorum reached in `cast_arbiter_vote`                 |
| `arbiter_vote_deadline_missed`   | `engagement_id` | `(milestone_index, arbiter)`                         | `enforce_vote_deadline`, once per recused arbiter     |
| `vote_deadline_enforced`         | `engagement_id` | `(milestone_index, recused_count, effective_quorum)` | `enforce_vote_deadline`, before any resolution events |
| `dispute_escalated`              | `engagement_id` | `(milestone_index, super_arbiter)`                   | `escalate_dispute`                                    |
| `dispute_escalation_resolved`    | `engagement_id` | `(milestone_index, super_arbiter, approved)`         | `super_arbiter_resolve`                               |
| `super_arbiter_timeout_resolved` | `engagement_id` | `milestone_index`                                    | `resolve_escalation_timeout` (auto-favor recruiter)   |

#### Dispute-to-Super-Arbiter Escalation Path

Disputes normally resolve through M-of-N arbiter voting. If no quorum is reached
before the dispute window elapses, the dispute can be escalated to a configured
super arbiter for a tie-breaking resolution (issue #246):

```
   Company            Arbiter(s)           HireSettle           Super-Arbiter
      │                    │                    │                     │
      │ raise_dispute(engagement_id, milestone_index, reason)         │
      │────────────────────────────────────────▶│                     │
      │                    │                    │                     │
      │                    │                    │ milestone: ProofSubmitted ▶ Disputed
      │                    │                    │                     │
      │                    │ cast_arbiter_vote(approve = true/false)  │
      │                    │───────────────────▶│                     │
      │                    │                    │                     │
      │                    │                    │ tallies M-of-N votes│
      │                    │                    │                     │
      │                    │                    │ approve_votes >= quorum ▶ Confirmed (payment released)
      │                    │                    │ reject_votes > N - quorum ▶ Pending (proof cleared)
      │                    │                    │                     │
      │                    │ no quorum reached  │                     │
      │                    │ dispute window elapses                   │
      │                    │                    │                     │
      │ escalate_dispute(engagement_id, milestone_index) [any keeper] │
      │────────────────────────────────────────▶│                     │
      │                    │                    │                     │
      │                    │                    │  dispute_escalated  │
      │                    │                    │────────────────────▶│
      │                    │                    │                     │
      │                    │                    │ super_arbiter_resolve(engagement_id, milestone_index, approve)
      │                    │                    │◀────────────────────│
      │                    │                    │                     │
      │                    │                    │ approve  ▶ Resolved (payment released)
      │                    │                    │ reject   ▶ Pending (proof cleared)
      │                    │                    │                     │
```

### Amendment

| Event                 | Topics          | Payload                                                                 | Trigger                                                      |
| --------------------- | --------------- | ----------------------------------------------------------------------- | ------------------------------------------------------------ |
| `amendment_proposed`  | `engagement_id` | `(milestone_index, proposer, new_payment_percent, expires_at_ledger)`   | `propose_amendment`                                          |
| `amendment_accepted`  | `engagement_id` | `(milestone_index, acceptor, old_payment_percent, new_payment_percent)` | `accept_amendment`                                           |
| `amendment_rejected`  | `engagement_id` | `(milestone_index, rejector, reason)`                                   | `reject_amendment` or expired proposal on `accept_amendment` |
| `amendment_withdrawn` | `engagement_id` | `(milestone_index, proposer, new_payment_percent)`                      | `withdraw_amendment_proposal`                                |

### Feedback Ratings

| Event             | Topics          | Payload                          | Trigger                   |
| ----------------- | --------------- | -------------------------------- | ------------------------- |
| `recruiter_rated` | `engagement_id` | `(recruiter, rating, new_count)` | `submit_recruiter_rating` |
| `company_rated`   | `engagement_id` | `(company, rating, new_count)`   | `submit_company_rating`   |

### Arbiter Succession

| Event               | Topics          | Payload     | Trigger                      |
| ------------------- | --------------- | ----------- | ---------------------------- |
| `arbiter_nominated` | `engagement_id` | `successor` | `nominate_arbiter_successor` |
| `arbiter_claimed`   | `engagement_id` | `nominee`   | `claim_arbiter`              |

### Early Exit

| Event                  | Topics          | Payload     | Trigger              |
| ---------------------- | --------------- | ----------- | -------------------- |
| `early_exit_requested` | `engagement_id` | `recruiter` | `request_early_exit` |
| `early_exit_accepted`  | `engagement_id` | `refund`    | `accept_early_exit`  |
| `early_exit_rejected`  | `engagement_id` | `company`   | `reject_early_exit`  |

### Negotiated Cancellation

| Event                   | Topics          | Payload                                                  | Trigger                  |
| ----------------------- | --------------- | -------------------------------------------------------- | ------------------------ |
| `cancellation_proposed` | `engagement_id` | `(proposer, recruiter_bps_of_unreleased, expires_at_ledger)` | `propose_cancellation`   |
| `cancellation_accepted` | `engagement_id` | `(acceptor, recruiter_bps, recruiter_amount, refund)`    | `accept_cancellation`    |

### Dispute Settlement

| Event                          | Topics          | Payload                                    | Trigger                       |
| ------------------------------ | --------------- | ------------------------------------------ | ----------------------------- |
| `dispute_settlement_proposed`  | `engagement_id` | `(milestone_index, proposer, recruiter_bps)` | `propose_dispute_settlement` |
| `dispute_settled`              | `engagement_id` | `(milestone_index, recruiter_bps, released, refunded)` | `accept_dispute_settlement` |

### Partial Confirmation

| Event                           | Topics          | Payload                                          | Trigger                            |
| ------------------------------- | --------------- | ------------------------------------------------ | ---------------------------------- |
| `partial_confirmation_proposed` | `engagement_id` | `(milestone_index, release_bps, expires_at_ledger)` | `propose_partial_confirmation`  |
| `partial_confirmation_accepted` | `engagement_id` | `(milestone_index, release_bps, released, refunded)` | `accept_partial_confirmation` |
| `partial_confirmation_rejected` | `engagement_id` | `(milestone_index, release_bps)`                 | `reject_partial_confirmation`      |

### Company Members

| Event                           | Topics       | Payload                       | Trigger                                                              |
| ------------------------------- | ------------ | ----------------------------- | -------------------------------------------------------------------- |
| `company_member_added`          | `company`    | `(member, role)`              | `add_company_member`                                                 |
| `company_member_removed`        | `company`    | `member`                      | `remove_company_member` (emitted even if the address was not a member) |
| `milestone_confirmed_by_member` | `engagement_id` | `(milestone_index, member)` | `confirm_milestone`, `confirm_milestone_with_note`, `batch_confirm_milestones` (member callers only) |
| `dispute_raised_by_member`      | `engagement_id` | `(milestone_index, member)` | `raise_dispute` (member callers only; not `batch_raise_dispute`)     |

### Replacement

| Event                   | Topics          | Payload                       | Trigger               |
| ----------------------- | --------------- | ----------------------------- | --------------------- |
| `replacement_requested` | `engagement_id` | `(replacement_index, reason)` | `request_replacement` |

---

## Project Structure

```
hiresettle-contract-1/
├── Cargo.toml              # Workspace root
├── contracts/
│   └── hiresettle/
│       ├── Cargo.toml      # Contract crate config
│       ├── Makefile        # Build helpers
│       └── src/
│           ├── lib.rs      # Main contract logic (~3500 lines)
│           └── test.rs     # Unit tests (~2000 lines)
├── TODO.md                 # Task tracking
└── README.md               # This file
```

---

## Testing

Run the full test suite from the contract directory:

```bash
cd contracts/hiresettle && cargo test
```

Tests cover creation, proof submission, confirmation, disputes, arbiter voting, replacement flow, early exit, amendments, batch confirmations, auto-confirm, expiry, admin configuration, and edge cases for all validation rules.

See [TESTING.md](TESTING.md) for how `test.rs` is organised, its shared helpers, and how to run a single test or a group of tests (`cargo test <name> -- --exact`).

---

## Usage Example

```rust
// 1. Init contract
HireSettleContract::init(env, admin);

// 2. Create engagement
let config = EngagementConfig {
    metadata_hash: Some(String::from_str(&env, "Qm...")),
    co_recruiter: None,
    recruiter_split_bps: 10_000,
    contract_pdf_hash: Some(String::from_str(&env, "sha256:abc123...")),
};
HireSettleContract::create_engagement(
    env, "engagement-1", company, recruiter,
    arbiter_setup, token, 100_000_000, "Senior Engineer",
    milestones, retention_days, config
);

// 3. Recruiter unlocks & submits proof
HireSettleContract::unlock_milestone(env, "engagement-1", 1);
HireSettleContract::submit_proof(env, recruiter, "engagement-1", 1, "ipfs://QmProof...");

// 4. Company confirms → payment released
HireSettleContract::confirm_milestone(env, company, "engagement-1", 1);
```

### Create a test engagement via CLI

```bash
stellar contract invoke \
  --id <CONTRACT_ID> \
  --source my-account \
  --network testnet \
  -- create_engagement \
  --engagement_id "ENG-TEST-001" \
  --company <COMPANY_ADDRESS> \
  --recruiter <RECRUITER_ADDRESS> \
  --arbiter_setup '{"arbiters":["<ARBITER_ADDRESS>"],"quorum":1}' \
  --token <USDC_SAC_ADDRESS> \
  --total_amount 5000000000 \
  --job_title "Senior Engineer" \
  --milestones '[...]' \
  --retention_days '[30, 90]'
```

> USDC SAC on Testnet: `CBIELTK6YBZJU5UP2WWQEUCYKLPU6AUNZ2BQ4WWFEIE3USCIHMXQDAMA`

> **Note:** the payout amounts in the examples above assume the default 0 bps platform fee. If `set_platform_fee` has been called, the recruiter (and co-recruiter, if configured) receives `gross_share − platform_fee`, not the full gross share. See [Platform Fee](#platform-fee).

---

## Numeric Precision

All money math in the contract uses integers. There are no floats and no fixed-point library. Knowing the three unit systems below and the one rounding rule tells you, to the unit, what every party is paid.

### Units

| Quantity                                                                             | Type   | Unit                                        | Range / cap                                          |
| ------------------------------------------------------------------------------------ | ------ | ------------------------------------------- | ---------------------------------------------------- |
| Token amounts (`total_amount`, `released_amount`, fees, payouts, bonds, min amounts) | `i128` | Raw base units of the engagement's token    | `total_amount > 0` and `>=` the effective min amount |
| `Milestone.payment_percent`                                                          | `u32`  | Whole percent, divisor `100`                | All milestones must sum to exactly `100`             |
| Split-vote `split_percent` / settled split                                           | `u32`  | Whole percent, divisor `100`                | `0..=100`                                            |
| Platform fee `PlatformFee.bps`                                                       | `u32`  | Basis points, divisor `10_000`              | `<= 500` (5%) — `FeeTooHigh`                         |
| Fee tier `FeeTier.bps`                                                               | `u32`  | Basis points                                | `<=` current base platform fee                       |
| Referral discount                                                                    | `u32`  | Basis points, subtracted from the fee rate  | `<= 500`                                             |
| Arbiter fee                                                                          | `u32`  | Basis points                                | `<= 200` (2%) — `ArbiterFeeTooHigh`                  |
| Fee rebate (`set_fee_rebate_bps`)                                                    | `u32`  | Basis points of each collected platform fee | `<= 500` — `FeeTooHigh`                              |
| `recruiter_split_bps`                                                                | `u32`  | Basis points kept by the primary recruiter  | `<= 10_000` — `InvalidSplitBps`                      |
| Bond forfeit (`set_bond_forfeit_bps`)                                                | `u32`  | Basis points                                | `<= 10_000` — `InvalidBondForfeitBps`                |

A milestone percentage and a basis-point rate are **different scales**. `payment_percent: 30` means 30%, and `platform_fee_bps: 30` means 0.30%. Milestone percentages are whole numbers, so a 33.33% milestone can't be expressed. Use something like `33 / 33 / 34`.

### Token decimals

The contract never calls a token's `decimals()`. `1_000_000_000` means 100 USDC for a 7-decimal Stellar asset and 0.000000001 of an 18-decimal token. Every percentage and bps result is the same _fraction_ on any token, but absolute thresholds are not: `set_min_amount` and fee-tier `threshold`s are compared against raw units. Prefer per-token minimums (`set_token_min_amount`). Only allowlist tokens of comparable precision if you rely on tiers. All examples in this README use 7-decimal USDC, where `1 USDC = 10_000_000` units. (Tests: `test_engagement_payout_math_is_decimal_agnostic_for_18_decimal_token`, `test_min_amount_is_raw_units_not_scaled_per_token_decimals`.)

### Order of operations

For a single milestone payout:

```text
gross        = total_amount × payment_percent ÷ 100            (minus any replacement_paid_out)
platform_fee = gross × effective_platform_bps ÷ 10_000
after_fee    = gross − platform_fee
arbiter_fee  = after_fee × arbiter_fee_bps ÷ 10_000             (approved disputes only)
net          = after_fee − arbiter_fee
primary      = net × recruiter_split_bps ÷ 10_000               (only when a co-recruiter is set)
co_recruiter = net − primary
```

The platform fee is then split further: `credit = (platform_fee − rebate_offset) × fee_rebate_bps ÷ 10_000` goes to the company's rebate balance and the rest goes to the treasury. For a split-vote dispute, `gross` is first scaled by `settled_percent ÷ 100` and the unreleased part is withheld for the company. For a streamed payout, `net` vests as `net × min(elapsed, duration) ÷ duration`.

The arbiter fee is taken from the amount **after** the platform fee, not from `gross`, so the two rates compound rather than add: 250 bps + 200 bps removes 4.45%, not 4.50%.

### Rounding rule

Every `÷` above is Rust integer division on non-negative `i128`, which **rounds down**. Wherever the contract computes a remainder by subtraction (`gross − fee`, `net − primary`, `fee − credit`), the party on the subtracted side receives the rounding dust. So:

| Division                                                                 | Rounded down       | Receives the dust                                                  |
| ------------------------------------------------------------------------ | ------------------ | ------------------------------------------------------------------ |
| Platform / arbiter fee                                                   | Treasury / arbiter | Recruiter(s)                                                       |
| Co-recruiter split                                                       | Primary recruiter  | Co-recruiter                                                       |
| Fee rebate credit                                                        | Company rebate     | Treasury                                                           |
| Streamed vesting                                                         | Early claims       | Final claim (`vested == total` exactly once `elapsed >= duration`) |
| Milestone share `total × pct ÷ 100`                                      | Every milestone    | **Nobody** — see below                                             |
| Early retention departure `payment × served_ledgers ÷ retention_ledgers` | Recruiter          | Company refund (`payment − earned`)                                |

For an early departure (issue #655) the recruiter's pro-rata share is rounded
down and the company receives `payment − earned`, so all residual dust stays
with the company and the two amounts always sum to the full milestone payment.
Fees are then applied to the recruiter's earned amount as usual.

Worked example: 1,000 USDC engagement (`10_000_000_000` units), 30% milestone, 250 bps fee, 60/40 co-recruiter split:

```text
gross        = 10_000_000_000 × 30 ÷ 100      = 3_000_000_000
platform_fee = 3_000_000_000 × 250 ÷ 10_000   =    75_000_000   → treasury
net          = 3_000_000_000 − 75_000_000     = 2_925_000_000
primary      = 2_925_000_000 × 6_000 ÷ 10_000 = 1_755_000_000   → recruiter
co_recruiter = 2_925_000_000 − 1_755_000_000  = 1_170_000_000   → co-recruiter
```

Rounding examples:

- **A fee rounds to zero on tiny payouts.** A fee is only charged once `gross × bps >= 10_000`. At 250 bps a gross share of `399` units gives `399 × 250 ÷ 10_000 = 9` (not 9.975), and anything under `40` units pays no fee and emits no `platform_fee_collected` event.
- **The split remainder goes to the co-recruiter.** With a net of `1_001` and `recruiter_split_bps = 3_333`, the primary gets `333` and the co-recruiter gets `668`. (Test: `test_co_recruiter_split_with_odd_percentage_remainder`.)

### Milestone-share dust stays in escrow

Each milestone's share is rounded down on its own. The shares therefore add up to exactly `total_amount` only when `total_amount × payment_percent` is divisible by 100 for every milestone. For example, `total_amount = 1_000_000_007` with a `30 / 40 / 30` schedule pays `300_000_002 + 400_000_002 + 300_000_002 = 1_000_000_006`, which leaves **1 unit** behind. `released_amount` never reaches `total_amount`, so `get_escrow_balance` reports `1` after the engagement is `Completed`. No function refunds or sweeps it: `cancel_engagement` requires an `Active` or `ReplacementRequested` engagement, and `expire_engagement` refuses a `Completed` one. The loss is at most `milestone_count − 1` units (well under one cent for 7-decimal tokens), but it is real.

**To avoid it, make `total_amount` a multiple of 100.** Every whole-percent share is then exact.

### Which fee reductions apply on each payout path

Every payout path resolves the effective platform-fee rate through the same helper, so the fee waiver, company override, per-token override, fee tiers (or snapshot) and referral discount apply identically everywhere. Every path also collects the fee the same way, so the fee rebate and multi-treasury routing apply everywhere. Only the arbiter fee differs:

| Payout path                                               | Platform fee (all reductions) | Arbiter fee |
| --------------------------------------------------------- | ----------------------------- | ----------- |
| `confirm_milestone`                                       | ✓                             | —           |
| `batch_confirm_milestones`                                | ✓                             | —           |
| `force_confirm_milestone`                                 | ✓                             | —           |
| `cast_arbiter_vote` (approve) / `cast_arbiter_split_vote` | ✓                             | ✓           |
| `super_arbiter_resolve` (approve)                         | ✓                             | ✓           |
| `resolve_escalation_timeout`                              | ✓                             | —           |

Before #539, `batch_confirm_milestones` and `force_confirm_milestone` skipped the referral discount, and `batch_confirm_milestones` paid the treasury directly without the fee rebate.

### Overflow

Every intermediate product is at most `total_amount × 10_000`, so any `total_amount` below about `1.7 × 10³⁴` units is safe in `i128`. The contract uses plain operators, not `checked_*`. The workspace release profile sets `overflow-checks = true`, so an overflow aborts the transaction and never wraps silently. Counters and ledger arithmetic use `saturating_*` where they could overflow (`page × page_size`, TTL expiry ledgers).

---

## Security Considerations

- **Authorization**: Every state-changing function calls `require_auth()`. Recruiters cannot confirm their own milestones. Companies cannot cast arbiter votes.
- **No party/arbiter address overlap**: `create_engagement` rejects `company == recruiter`, `company` appearing in the arbiter set, or `recruiter` appearing in the arbiter set. Without this check a company could name itself (or a colluding address) as arbiter and vote on its own disputes, or name itself as recruiter to self-confirm milestones.
- **Multi-arbiter quorum**: Disputes require M-of-N arbiter votes to resolve. A single arbiter cannot unilaterally release or withhold payment — both approval and rejection require a configurable quorum. Duplicate votes from the same arbiter are rejected on-chain.
- **Token amounts are raw integer units, not decimal-aware**: The token allowlist accepts any allowlisted SAC, not just USDC. `total_amount`, `MinEngagementAmount`, and all milestone payout math (`amount * payment_percent / 100`) operate on raw integer units of whichever token is used — the contract never reads a token's `decimals()`. Percentage splits are exact regardless of precision, but a single admin-wide minimum amount (`set_min_amount`) will represent a different real-world value across tokens of different precision (e.g. 7-decimal vs. 18-decimal tokens). Integrators are responsible for only allowlisting tokens of comparable precision, or adjusting the minimum accordingly, when using a token other than the reference 7-decimal USDC used throughout this README's examples. See [Numeric Precision](#numeric-precision).
- **Arbiter fee cap**: The arbiter fee is capped at 200 bps (2%) to prevent excessive deduction from recruiter payouts on dispute approval.
- **Retention double-check**: `confirm_milestone()` re-verifies `valid_after_ledger` even if `unlock_milestone()` was called, preventing a company from confirming a retention milestone before the window truly ends.
- **Replacement fee fairness**: The Placement tranche paid to the recruiter is non-refundable. Only unreleased amounts are frozen. This is explicit in the contract and documented clearly so both parties understand the terms at engagement creation.
- **Ledger drift**: The 5s/ledger assumption is approximate. Stellar's actual ledger time may vary slightly. The contract uses ledger sequence numbers — not timestamps — so the unlock is purely count-based. Production deployments should account for ~±5% drift in real-world retention windows.
- **Upgrade time-lock**: Contract upgrades require a configurable time-lock (default 17,280 ledgers ≈ 1 day) between proposal and execution, giving stakeholders time to review before changes take effect.
- **Emergency pause signers**: The emergency M-of-N pause mechanism allows rapid response to security incidents without admin availability, but signers should be carefully chosen as they can pause the contract without admin approval. The vote window should balance coordination time with manipulation resistance.
- **Dispute cycle cap**: Prevents companies from repeatedly disputing milestones as a stalling tactic. When the cap is reached, escalation becomes instant, fast-tracking tie-breaking via the Super Arbiter.
- **Per-engagement dispute window**: Requires mutual agreement (propose + accept) from both company and recruiter, ensuring neither party can unilaterally change the dispute window for an engagement. Once accepted, the override is immutable and not affected by global window changes.

---

## Roadmap

- [x] Core escrow + milestone logic
- [x] Time-gated retention milestones (ledger-based unlock)
- [x] Replacement clause with clock reset (`request_replacement`: company-only, requires confirmed Placement; resets the Placement milestone, restarts retention clocks, panics on bad preconditions, and emits the `replacement_requested` event)
- [x] Dispute resolution via arbiter
- [x] Flexible milestone structure (2-milestone 50/50, 3-milestone, custom)
- [x] Unit tests — 282 `#[test]` functions (see `cargo test` output for current count)
- [ ] Multi-candidate engagements (multiple positions, one company-recruiter pair)
- [ ] Partial payout on replacement (configurable replacement fee)
- [x] Contract upgrade mechanism
- [ ] Mainnet deployment

---

---

## Errors

The contract uses panic messages (strings) to signal errors instead of a formal error enum. This reference table documents the most frequently encountered error messages, their triggering conditions, and which function(s) raise them. Off-chain integrators can match on these message strings to classify and handle errors appropriately.

### Contract Lifecycle Errors

| Message            | Triggered by                                  | Condition                                                                                                                                                                                                                                       |
| ------------------ | --------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ContractPaused`   | Any state-changing function                   | The admin has called `pause()` and not yet called `unpause()`. Check `is_paused()` before retrying.                                             |
| `FunctionPaused`   | Entry points that have a per-function pause id | The admin has paused this entry point via `set_function_paused(admin, fn_id, true)`. Check `is_function_paused(fn_id)` before retrying. See [Per-Function Pause and Sensitive Functions](#per-function-pause-and-sensitive-functions). |                                                                                                |
| `EngagementPaused` | Any engagement-scoped state-changing function | The admin has quarantined this specific engagement via `pause_engagement()`. Check `is_engagement_paused(engagement_id)` before retrying.                                                                                                       |
| `NoAdmin`          | Any admin-gated function                      | The admin has called `renounce_admin()`, permanently disabling all admin operations. This is irreversible.                                                                                                                                      |
| `unauthorized`     | Any function with role-based authorization    | Caller does not match the required role (e.g. called `confirm_milestone` as recruiter instead of company) or is not a registered co-signer. Check authorization helpers: `is_authorized_company()`, `is_authorized_recruiter()`, `get_admin()`. |

### Engagement Creation & Management

| Message                                 | Triggered by                                              | Condition                                                                                                                                                                                                                                         |
| --------------------------------------- | --------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `AlreadyInitialized`                    | `init` (repeated call)                                    | The contract has already been initialized. `init` is idempotent by re-write but not by guard.                                                                                                                                                     |
| `InvalidEngagementId`                   | `create_engagement`                                       | `engagement_id` is empty, exceeds 64 characters, or contains non-alphanumeric + hyphen characters.                                                                                                                                                |
| `JobTitleEmpty`                         | `create_engagement`                                       | `job_title` is empty. Provide a non-empty short job title (max 64 chars).                                                                                                                                                                         |
| `JobTitleTooLong`                       | `create_engagement`                                       | `job_title` exceeds 64 characters. Truncate and retry.                                                                                                                                                                                            |
| `ZeroMilestones`                        | `create_engagement`                                       | Engagement created with an empty milestone list. At least one milestone is required.                                                                                                                                                              |
| `TooManyMilestones`                     | `create_engagement`                                       | Milestone count exceeds the admin-configured max (default 10). Check `get_max_milestones()` and request higher limit from admin or split into multiple engagements.                                                                               |
| `MilestoneNameEmpty: index {i}`         | `create_engagement`                                       | Milestone `i` has an empty `name` field. All milestones must have a non-empty name.                                                                                                                                                               |
| `MilestoneNameTooLong: index {i}`       | `create_engagement`                                       | Milestone `i`'s `name` exceeds 64 characters. Truncate milestone names and retry.                                                                                                                                                                 |
| `DuplicateMilestoneName: {name}`        | `create_engagement`                                       | Two or more milestones share the same `name`. Each milestone must have a unique name.                                                                                                                                                             |
| `TooManyTags`                           | `create_engagement` or `get_engagements_by_multiple_tags` | More than 10 tags provided. Reduce tag count to ≤ 10.                                                                                                                                                                                             |
| `TagEmpty: index {i}`                   | `create_engagement`                                       | Tag `i` in `config.tags` is an empty string. All tags must be non-empty.                                                                                                                                                                          |
| `TagTooLong: index {i}`                 | `create_engagement`                                       | Tag `i` exceeds 32 characters. Shorten all tags to ≤ 32 chars.                                                                                                                                                                                    |
| `amount must be greater than zero`      | `create_engagement`                                       | `total_amount ≤ 0`. The escrow fee must be a positive amount.                                                                                                                                                                                     |
| `AmountBelowMinimum`                    | `create_engagement`                                       | `total_amount` is below the admin-configured minimum (default 100,000 stroops). Check `get_effective_min_amount(token)` for the resolved minimum and retry with higher amount.                                                                    |
| `CompanyRecruiterCollision`             | `create_engagement`                                       | `company == recruiter`. The company and recruiter must be different addresses.                                                                                                                                                                    |
| `CompanyArbiterCollision`               | `create_engagement`                                       | `company` appears in the arbiter list. The company cannot be an arbiter on its own engagements (conflict of interest).                                                                                                                            |
| `RecruiterArbiterCollision`             | `create_engagement`                                       | `recruiter` appears in the arbiter list. The recruiter cannot be an arbiter on its own engagements (conflict of interest).                                                                                                                        |
| `at least one arbiter required`         | `create_engagement`                                       | The arbiter list is empty. Provide at least one arbiter address.                                                                                                                                                                                  |
| `invalid quorum`                        | `create_engagement`                                       | `quorum` is 0, greater than the number of arbiters, or otherwise invalid. Set `quorum` to 1 ≤ quorum ≤ arbiters.len().                                                                                                                            |
| `TokenNotAllowed`                       | `create_engagement`                                       | The token allowlist is enabled and `token` is not in it. Check `get_allowed_tokens()` or request the admin to allowlist your token with `add_allowed_token()`.                                                                                    |
| `CompanyBlacklisted`                    | `create_engagement`                                       | The `company` address is on the admin's blacklist (issue #358). Contact the admin to be removed.                                                                                                                                                  |
| `RecruiterBlacklisted`                  | `create_engagement`                                       | The `recruiter` address is on the admin's blacklist (issue #359). Contact the admin to be removed.                                                                                                                                                |
| `engagement already exists`             | `create_engagement`                                       | An engagement with this `engagement_id` has already been created. Use a unique engagement ID.                                                                                                                                                     |
| `milestone percentages must sum to 100` | `create_engagement`                                       | The `payment_percent` fields across all milestones do not sum to exactly 100. Adjust percentages so they total 100.                                                                                                                               |
| `CompanyActiveLimitReached`             | `create_engagement`                                       | The company has reached the admin-configured limit of simultaneously active engagements (default 50). Cancel or complete an existing engagement before creating a new one. Check `get_company_active_count()` and `get_max_active_per_company()`. |
| `engagement not found`                  | Any query or state-changing function                      | The engagement ID does not exist. Check the ID spelling and ensure `create_engagement` has been successfully called.                                                                                                                              |
| `RetentionDaysZero`                     | `create_engagement`                                       | A retention milestone has `days = 0` in the `retention_days` vector. Retention windows must be positive. Set all retention days ≥ 1.                                                                                                              |
| `RetentionDaysTooLarge`                 | `create_engagement`                                       | A retention milestone exceeds the admin-configured max (default 365 days). Either request a higher limit from the admin or split multi-year retentions into shorter windows.                                                                      |
| `InvalidMetadataHash`                   | `create_engagement`                                       | `config.metadata_hash` is an empty string. Omit the field entirely or provide a real IPFS CID.                                                                                                                                                    |
| `InvalidContractPdfHash`                | `create_engagement`                                       | `config.contract_pdf_hash` is an empty string. Omit the field entirely or provide a real attestation hash.                                                                                                                                        |
| `InvalidSplitBps`                       | `create_engagement`                                       | `config.recruiter_split_bps > 10_000`. The split percentage must be ≤ 100% (≤ 10,000 basis points).                                                                                                                                               |

### Milestone Operations

| Message                                              | Triggered by                                                                         | Condition                                                                                                                                                                                                          |
| ---------------------------------------------------- | ------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `engagement is not active`                           | Various                                                                              | The engagement status is not `Active` (e.g. it is `Completed`, `Cancelled`, or `ReplacementRequested` when only `Active` is valid). Check engagement status and only perform this operation on active engagements. |
| `invalid milestone index`                            | Any function taking `milestone_index`                                                | The index is out of bounds for the engagement's milestone list. Ensure `milestone_index < milestone_count`.                                                                                                        |
| `milestone is not locked`                            | `unlock_milestone`                                                                   | The target milestone's status is not `Locked`. Call `is_milestone_unlockable()` first to check preconditions.                                                                                                      |
| `only retention milestones can be unlocked this way` | `unlock_milestone`                                                                   | A `Placement` milestone (which starts `Pending`) cannot be unlocked. Only `Retention` milestones have a `Locked` state.                                                                                            |
| `retention window has not elapsed yet`               | `unlock_milestone` or `confirm_milestone`                                            | `current_ledger < valid_after_ledger`. Wait additional ledgers for the retention period to elapse before retrying. Call `ledgers_until_unlock()` to check how many ledgers remain.                                 |
| `InvalidProofHash`                                   | `submit_proof` or `add_milestone_attachment`                                         | The proof hash is empty. Provide a non-empty IPFS CID or proof URI.                                                                                                                                                |
| `ProofHashTooLong`                                   | `submit_proof` or `add_milestone_attachment`                                         | The proof hash exceeds the admin-configured max length (default 200 chars). Provide a shorter proof identifier or request the admin to increase the limit with `set_max_proof_hash_length()`.                      |
| `milestone is not pending`                           | `submit_proof`                                                                       | The milestone status is not `Pending` (e.g. already `ProofSubmitted` or further along). Reset the milestone or check the status before resubmitting.                                                               |
| `ResubmitTooSoon`                                    | `submit_proof`                                                                       | A proof was previously submitted on this milestone and rejected. The admin-configured proof cooldown (default ~4 hours) has not elapsed. Wait before resubmitting.                                                 |
| `DuplicateProofHash`                                 | `submit_proof`                                                                       | The same proof hash is already used by another milestone in this engagement. Use a unique proof hash per milestone or per resubmission.                                                                            |
| `milestone proof not yet submitted`                  | `confirm_milestone` or similar                                                       | The milestone status is not `ProofSubmitted`. The recruiter must call `submit_proof()` first.                                                                                                                      |
| `PreviousMilestoneNotComplete`                       | `confirm_milestone`, `batch_confirm_milestones`, or `execute_scheduled_auto_confirm` | An earlier milestone (lower index) has not yet been confirmed or resolved (issue #67: sequential confirmation rule). Complete earlier milestones first.                                                            |
| `only retention milestones can be due soon`          | `notify_milestone_due_soon`                                                          | Attempted to check due-soon status on a `Placement` milestone. Only `Retention` milestones have time-gate-based due-soon windows.                                                                                  |
| `milestone is already unlockable`                    | `notify_milestone_due_soon`                                                          | The deadline has already passed; the milestone can be unlocked immediately. Call `unlock_milestone()` instead.                                                                                                     |
| `DueSoonWindowNotReached`                            | `notify_milestone_due_soon`                                                          | The milestone is still further out than the due-soon window. Wait for it to approach its deadline.                                                                                                                 |
| `DueSoonAlreadyNotified`                             | `notify_milestone_due_soon`                                                          | The due-soon notification has already been emitted for this deadline. Check `is_milestone_due_soon_notified()` before retrying.                                                                                    |
| `milestone is not in disputed status`                | `cast_arbiter_vote` or similar                                                       | The milestone is not in `Disputed` status (e.g. `ProofSubmitted` or already resolved). The company must raise a dispute first via `raise_dispute()`.                                                               |
| `can only dispute a submitted proof`                 | `raise_dispute`                                                                      | The milestone status is not `ProofSubmitted`. The recruiter must submit proof before the company can dispute it.                                                                                                   |
| `DisputeWindowClosed`                                | `raise_dispute`                                                                      | The dispute window has elapsed since the proof was submitted. Disputes must be raised within the admin-configured window (default ~3 days). Check `get_dispute_window()` for the current limit.                    |

### Dispute Resolution

| Message                                         | Triggered by                                            | Condition                                                                                                                                                                                    |
| ----------------------------------------------- | ------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `duplicate vote`                                | `cast_arbiter_vote`                                     | This arbiter has already voted on this dispute. Each arbiter may vote once per dispute.                                                                                                      |
| `DisputeWindowNotElapsed`                       | `escalate_dispute`                                      | The dispute window has not yet elapsed since the dispute was raised, and `enforce_vote_deadline` has not run on it. Wait for the window to pass before escalating to the super arbiter.      |
| `ArbiterRecused`                                | `cast_arbiter_vote` or `cast_arbiter_split_vote`        | The arbiter recused from this dispute, or was recused by `enforce_vote_deadline`.                                                                                                            |
| `VoteDeadlineDisabled`                          | `enforce_vote_deadline`                                 | The admin has not set a vote deadline (`set_arbiter_vote_deadline`).                                                                                                                         |
| `VoteDeadlineNotReached`                        | `enforce_vote_deadline`                                 | The vote deadline has not passed since the dispute was raised. Check `get_arbiter_vote_deadline()`.                                                                                          |
| `NoPendingVoters`                               | `enforce_vote_deadline`                                 | Every panel arbiter has already voted or recused, so there is no one to recuse.                                                                                                              |
| `dispute already resolvable without escalation` | `escalate_dispute`                                      | The dispute has already reached quorum (or rejection threshold) and can be resolved via normal arbiter voting. Escalation is only for tied disputes past the window.                         |
| `no super arbiter configured`                   | `escalate_dispute` or `super_arbiter_resolve`           | The admin has not set a super arbiter via `set_super_arbiter()`. Either the admin must configure one, or the dispute must be resolved through normal arbiter voting.                         |
| `no dispute in progress`                        | `escalate_dispute`                                      | Attempted to escalate a dispute that was not found in the vote tally. The dispute may have already resolved.                                                                                 |
| `dispute has not been escalated`                | `super_arbiter_resolve` or `resolve_escalation_timeout` | Attempted a super-arbiter resolution on a dispute that is not escalated. Call `escalate_dispute()` first.                                                                                    |
| `SuperArbiterResponseWindowNotElapsed`          | `resolve_escalation_timeout`                            | The super arbiter still has time to respond. Wait for the admin-configured response deadline to elapse before auto-resolving in the recruiter's favor. Check `get_super_arbiter_deadline()`. |
| `ReasonTooLong`                                 | `raise_dispute`                                         | The dispute reason string exceeds 128 bytes. Provide a shorter reason.                                                                                                                       |

### Amendments

| Message                                     | Triggered by                                                       | Condition                                                                                                           |
| ------------------------------------------- | ------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------- |
| `payment percent must be 0-100`             | `propose_amendment`                                                | The new payment percent is outside 0–100 inclusive.                                                                 |
| `no pending amendment proposal`             | `accept_amendment`, `reject_amendment`, or `get_pending_amendment` | No amendment proposal exists for this milestone. Either the proposal expired, was withdrawn, or was never proposed. |
| `proposer cannot accept their own proposal` | `accept_amendment`                                                 | The acceptor is the same as the original proposer. The counterparty must accept or reject.                          |
| `amendment_expired`                         | `accept_amendment`                                                 | The proposal's TTL has elapsed (current ledger > `expires_at_ledger`). The proposal is cleared.                     |
| `proposer cannot reject their own proposal` | `reject_amendment`                                                 | The rejector is the same as the original proposer. The counterparty must accept or reject.                          |
| `unauthorized`                              | `withdraw_amendment_proposal`                                      | Caller is not the original proposer. Only the proposer may withdraw their own proposal.                             |
| `AmendmentCooldownActive` | `propose_split_amendment` | The proposer's own split amendment was rejected less than `cooldown` ledgers ago on this engagement. Wait until `rejected_at_ledger + cooldown`. |

### Milestone Extensions

| Message                                        | Triggered by                                                  | Condition                                                                                                                                            |
| ---------------------------------------------- | ------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------- |
| `only retention milestones can be extended`    | `propose_milestone_extension`                                 | Attempted to extend a `Placement` milestone. Only `Retention` milestones have extendable deadlines.                                                  |
| `milestone is not locked`                      | `propose_milestone_extension` or `accept_milestone_extension` | The milestone has progressed beyond `Locked` (e.g. to `Pending` or `ProofSubmitted`). Only locked milestones with pending deadlines can be extended. |
| `additional ledgers must be greater than zero` | `propose_milestone_extension`                                 | The extension request is for 0 ledgers. Provide a positive number of ledgers to extend.                                                              |
| `MilestoneExtensionLimitReached`               | `propose_milestone_extension`                                 | This milestone has already been granted the admin-configured maximum number of extensions (default 3). No further extensions are allowed.            |
| `no pending milestone extension proposal`      | `accept_milestone_extension` or `reject_milestone_extension`  | No extension proposal exists for this milestone.                                                                                                     |
| `milestone_extension_expired`                  | `accept_milestone_extension`                                  | The extension proposal's TTL has elapsed. The proposal is cleared and an event is emitted.                                                           |

### Replacement

| Message                                                       | Triggered by          | Condition                                                                                                                               |
| ------------------------------------------------------------- | --------------------- | --------------------------------------------------------------------------------------------------------------------------------------- |
| `placement not yet confirmed — use cancel_engagement instead` | `request_replacement` | The placement milestone has not been confirmed yet. Early-stage cancellations use `cancel_engagement()` instead.                        |
| `ReplacementLimitReached`                                     | `request_replacement` | The company has already requested the admin-configured maximum number of replacements (default 3). No further replacements are allowed. |
| `replacement reason too long`                                 | `request_replacement` | The reason string exceeds 128 bytes. Provide a shorter reason.                                                                          |

### Early Exit

| Message                             | Triggered by                                    | Condition                                                                                                            |
| ----------------------------------- | ----------------------------------------------- | -------------------------------------------------------------------------------------------------------------------- |
| `no exit request pending`           | `accept_early_exit` or `reject_early_exit`      | The engagement status is not `ExitRequested`. The recruiter must call `request_early_exit()` first.                  |
| `engagement is in a terminal state` | `nominate_arbiter_successor` or `claim_arbiter` | The engagement is `Completed`, `Cancelled`, or `Expired`. Arbiter succession has no purpose on terminal engagements. |

### Expiry & Cancellation

| Message                              | Triggered by                            | Condition                                                                                                                                                  |
| ------------------------------------ | --------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `Cannot expire completed engagement` | `expire_engagement`                     | The engagement is already `Completed` and cannot expire. Expiry only applies to non-terminal states.                                                       |
| `Inactivity timeout not reached`     | `expire_engagement`                     | The inactivity threshold has not been met yet. Wait for `get_inactivity_timeout_ledgers()` ledgers since `last_activity_ledger` before expiring.           |
| `engagement is in a terminal state`  | `expire_engagement`                     | The engagement is already `Cancelled` or `Expired`, so its escrow was already refunded. Checked after the timeout.                                         |
| `EngagementNotOffered`               | `accept_engagement` or `withdraw_offer` | The engagement is not in `Offered` status: it was created without `require_recruiter_acceptance`, or the offer was already accepted, withdrawn or expired. |
| `NoEndLedger`                        | `close_engagement_at_end`               | The engagement was created without `EngagementConfig::end_ledger`. Only engagements with a configured deadline can be closed this way.                     |
| `EndLedgerNotReached`                | `close_engagement_at_end`               | The current ledger is before `end_ledger`. Wait until the deadline and retry.                                                                              |
| `DisputePending`                     | `close_engagement_at_end`               | At least one milestone is in `Disputed` status. Resolve all disputes before calling.                                                                       |
| `EngagementNotPaused`                | `emergency_exit`                        | The engagement is not quarantined with `pause_engagement`. The escape hatch requires an active quarantine.                                                 |
| `EscapeDisabled`                     | `emergency_exit`                        | `get_pause_escape_ledgers()` is `0`. The admin must call `set_pause_escape_ledgers` with a positive value to enable the escape hatch.                      |
| `EscapeNotReady`                     | `emergency_exit`                        | The quarantine has not lasted `get_pause_escape_ledgers()` ledgers yet. Wait for the full escape delay to elapse.                                          |

### Configuration & Arbiter

| Message                                       | Triggered by                                                               | Condition                                                                                                         |
| --------------------------------------------- | -------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------- |
| `FeeTooHigh`                                  | `set_platform_fee`, `set_token_platform_fee` or `set_company_platform_fee` | Platform fee `bps > 500` (5%). The fee is capped at 5% for safety.                                                |
| `NoScheduledFee`                              | `apply_scheduled_fee`, `cancel_scheduled_fee`                              | No platform-fee change is scheduled.                                                                              |
| `FeeChangeDelayNotElapsed`                    | `apply_scheduled_fee`                                                      | The current ledger is before the pending change's `effective_after_ledger`. Retry at or after that ledger.        |
| `EmptyTreasuryList`                           | `set_fee_treasuries`                                                       | The list is empty. Use `clear_fee_treasuries` to go back to the single treasury.                                  |
| `TooManyTreasuries`                           | `set_fee_treasuries`                                                       | More than 10 treasuries.                                                                                          |
| `InvalidTreasuryWeight`                       | `set_fee_treasuries`                                                       | A treasury has weight `0`.                                                                                        |
| `DuplicateTreasury`                           | `set_fee_treasuries`                                                       | The same address appears more than once.                                                                          |
| `TreasuryWeightsMustSumTo10000`               | `set_fee_treasuries`                                                       | The weights do not add up to exactly 10 000 bps.                                                                  |
| `discount too high`                           | `set_referral_discount_bps`                                                | Referral discount `bps > 500`. The discount cannot exceed the maximum platform fee.                               |
| `too many fee tiers`                          | `set_fee_tiers`                                                            | More than 10 fee tiers provided. Limit to ≤ 10 tiers.                                                             |
| `tier bps exceeds base platform fee`          | `set_fee_tiers`                                                            | A tier's `bps` is higher than the current base platform fee. Tiers must be discounts (lower bps), not surcharges. |
| `tier threshold must be positive`             | `set_fee_tiers`                                                            | A tier's `threshold ≤ 0`. All tier thresholds must be positive integers.                                          |
| `tiers must be sorted by ascending threshold` | `set_fee_tiers`                                                            | Fee tiers are not in strictly ascending `threshold` order. Sort tiers before retrying.                            |
| `VersionTooLong`                              | `set_version`                                                              | Version string exceeds 32 characters. Provide a shorter version identifier (e.g. "0.2.0").                        |
| `InvalidDueSoonWindow`                        | `set_due_soon_window`                                                      | Due-soon window is 0 ledgers. The window must be ≥ 1 ledger.                                                      |
| `InvalidLedgersPerDay`                        | `set_ledgers_per_day`                                                      | Value is outside the range 1–25,920 ledgers. Pick a value in that range.                                          |
| `InvalidMaxActivePerCompany`                  | `set_max_active_per_company`                                               | Count is 0. At least 1 active engagement per company must be allowed.                                             |
| `ArbiterFeeTooHigh`                           | `set_arbiter_fee`                                                          | Arbiter fee `bps > 200` (2%). The fee is capped at 2% for fairness.                                               |
| `InvalidMaxProofHashLength`                   | `set_max_proof_hash_length`                                                | Length is outside 1–500 characters.                                                                               |
| `InvalidSuperArbiterResponseWindow`           | `set_super_arbiter_deadline`                                               | Response window is 0 ledgers. Must be ≥ 1.                                                                        |
| `InvalidMinAmount`                            | `set_token_min_amount`                                                     | Minimum amount ≤ 0. Must be positive.                                                                             |
| `ArbiterNotFound`                             | `admin_replace_arbiter`                                                    | The old arbiter is not in the engagement's arbiter list.                                                          |
| `CompanyArbiterCollision`                     | `admin_replace_arbiter`                                                    | The new arbiter is the engagement's company (conflict of interest).                                               |
| `RecruiterArbiterCollision`                   | `admin_replace_arbiter`                                                    | The new arbiter is the engagement's recruiter (conflict of interest).                                             |
| `DuplicateArbiter`                            | `admin_replace_arbiter`                                                    | The new arbiter is already in the arbiter list.                                                                   |

### Role Transfer & Cosigner

| Message                         | Triggered by                | Condition                                                                                                      |
| ------------------------------- | --------------------------- | -------------------------------------------------------------------------------------------------------------- |
| `no pending recruiter transfer` | `accept_recruiter_transfer` | No recruiter transfer has been proposed. The current recruiter must call `propose_recruiter_transfer()` first. |
| `referrer already exists`       | `add_referrer`              | This referrer address is already in the recognized list.                                                       |
| `referrer not found`            | `remove_referrer`           | This referrer address is not in the recognized list.                                                           |

### Batch Operations

| Message              | Triggered by                   | Condition                                                                                                          |
| -------------------- | ------------------------------ | ------------------------------------------------------------------------------------------------------------------ |
| `EmptyIndices`       | `batch_confirm_milestones`     | The `milestone_indices` vector is empty. Provide at least one milestone index.                                     |
| `too many IDs`       | `batch_get_engagement_summary` | More than 20 engagement IDs requested in a single batch. Paginate or reduce the batch size.                        |
| `EmptyConfigs`       | `batch_create_engagements`     | The `configs` vector is empty. Provide at least one engagement configuration.                                      |
| `TooManyEngagements` | `batch_create_engagements`     | More than 20 engagements in a single batch (issue #260 limit). Split into multiple batches or create individually. |

### Confirm Window & Force Confirm

| Message                                     | Triggered by              | Condition                                                                                                                                         |
| ------------------------------------------- | ------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ConfirmWindowNotElapsed`                   | `force_confirm_milestone` | The confirm window has not elapsed since the proof was submitted. Wait for the admin-configured window (default ~5 days) before force-confirming. |
| `milestone is not in ProofSubmitted status` | `force_confirm_milestone` | The milestone has already transitioned (e.g. to `Confirmed` or `Disputed`). Can only force-confirm from `ProofSubmitted`.                         |

### Scheduled Auto-Confirm

| Message                     | Triggered by                                                        | Condition                                                                                                                     |
| --------------------------- | ------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------- |
| `ScheduledLedgerInPast`     | `schedule_auto_confirm`                                             | The target ledger is not in the future. Schedule for a future ledger.                                                         |
| `NoScheduledAutoConfirm`    | `execute_scheduled_auto_confirm` or `cancel_scheduled_auto_confirm` | No scheduled auto-confirm exists for this milestone. Check with `get_scheduled_auto_confirm()` before executing or canceling. |
| `ScheduledLedgerNotReached` | `execute_scheduled_auto_confirm`                                    | The current ledger has not yet reached the scheduled target ledger. Wait or check `get_scheduled_auto_confirm()`.             |

### Upgrade

| Message                 | Triggered by      | Condition                                                                                                              |
| ----------------------- | ----------------- | ---------------------------------------------------------------------------------------------------------------------- |
| `no pending upgrade`    | `execute_upgrade`, `cancel_upgrade` | No upgrade proposal is pending. The admin must call `propose_upgrade()` first.                                         |
| `UpgradeLockNotElapsed` | `execute_upgrade` | The time-lock period has not elapsed since the proposal. Wait for the admin-configured lock duration (default ~1 day). |

### Rating & Visibility

| Message                  | Triggered by                                         | Condition                                                                                                                                                                 |
| ------------------------ | ---------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `EngagementNotCompleted` | `submit_recruiter_rating` or `submit_company_rating` | The engagement is not yet in `Completed` status. Ratings can only be submitted after an engagement completes.                                                             |
| `InvalidRating`          | `submit_recruiter_rating` or `submit_company_rating` | Rating is not in the range 1–5. Provide a rating between 1 (worst) and 5 (best).                                                                                          |
| `AlreadyRated`           | `submit_recruiter_rating` or `submit_company_rating` | A rating for this engagement has already been submitted by this party. Each side may rate once per engagement. Check `is_recruiter_rated()` / `is_company_rated()` first. |
| `NewTagSameAsOld`        | `rename_engagement_tag`                              | The new tag name is identical to the old tag name. Provide a different tag name.                                                                                          |
| `TagNotFound`            | `rename_engagement_tag`                              | The old tag has no engagements indexed under it.                                                                                                                          |
| `TagEmpty`               | `rename_engagement_tag` or `add_engagement_tag`      | The tag string is empty. Provide a non-empty tag.                                                                                                                         |
| `TagTooLong`             | `rename_engagement_tag` or `add_engagement_tag`      | The tag exceeds 32 characters. Shorten the tag.                                                                                                                           |

### Reorder Milestones

| Message                            | Triggered by         | Condition                                                                                                                                                             |
| ---------------------------------- | -------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `InvalidReorderLength`             | `reorder_milestones` | The `new_order` vector length does not match the number of milestones.                                                                                                |
| `DuplicateReorderIndex`            | `reorder_milestones` | The `new_order` is not a valid permutation (an index appears more than once).                                                                                         |
| `CannotReorderProgressedMilestone` | `reorder_milestones` | Attempted to move a milestone that is `ProofSubmitted`, `Confirmed`, `Disputed`, or `Resolved`. Only `Locked`/`Pending` milestones (pre-activation) can be reordered. |

---

## License

MIT

---

## Handsoff notes

<!-- handsoff-issue-579 -->

- #579: feat: get_engagements_by_created_range query — filter by creation ledger

<!-- handsoff-issue-580 -->

- #580: feat: recruiter profile aggregate query

<!-- handsoff-issue-582 -->

- #582: feat: get_protocol_stats query — global totals for dashboards

## Absolute-amount milestones (issue #668)

`create_engagement_payment_plan` accepts a plan of `MilestonePayment::Percent`
or `MilestonePayment::Absolute` values. Absolute amounts must sum (with any
percent-derived amounts) to `total_amount`; existing percent-only engagements
are unaffected. Exact amounts are stored per engagement and drive gross payouts.
For amendments and appended milestones, supply a complete plan whose absolute
amounts sum to `total_amount`. `top_up_escrow` leaves absolute amounts
unchanged, so a top-up needs a matching amendment before those funds can be
paid out as milestone amounts.
