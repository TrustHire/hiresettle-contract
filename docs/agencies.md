# Recruiting Agency Accounts

This document explains how agency accounts work in HireSettle, how they relate to individual recruiters, and how to manage membership and payouts through the on-chain contract.

---

## What is an Agency?

An **agency** is a Stellar address that has been registered on-chain as a recruiting firm. Any Stellar address can register itself as an agency; there is no admin approval step.

An agency is a grouping, not a separate permission level. Each agency has a list of **member recruiters**. Each member recruiter retains their own identity: they sign their own transactions, hold their own engagements, accumulate their own star ratings, and carry their own bonds. The agency relationship records who belongs to which firm and aggregates reputation across the firm's members for dashboard views.

A recruiter belongs to **at most one agency** at any time.

---

## Agencies and Individual Recruiters

| Concept | Individual Recruiter | Agency |
| --- | --- | --- |
| On-chain identity | A Stellar address | A Stellar address registered with `register_agency` |
| Signs transactions | Their own key | Their own key (for membership management) |
| Holds engagements | Yes | No — engagements always belong to individual recruiters |
| Accumulates ratings | Yes, per-recruiter | No — ratings are aggregated from members via `get_agency_stats` |
| Receives payouts | Yes | No — payouts always go to the recruiter address (or split addresses) on the engagement |

Joining or leaving an agency has **no effect** on any engagement a recruiter currently holds. Existing engagements keep their recruiter address, status, escrow balance, and payout configuration unchanged.

---

## Creating an Agency

Call `register_agency` to register a Stellar address as an agency. The address must sign the transaction.

```bash
stellar contract invoke --id "$CONTRACT" --source agency --network testnet \
  -- register_agency \
  --agency "$AGENCY"
```

**Panics**
- `"AgencyAlreadyRegistered"` — the address is already registered as an agency.

**Event emitted**
- `("agency_registered",)` with the agency address as the data value.

After registration the agency has an empty member list. Existing engagements held by the agency address itself are unaffected.

---

## Inviting and Removing Members

### Adding a member

Both the agency and the recruiter must sign `add_agency_recruiter`. The dual-signature requirement means the agency cannot add someone without their consent, and a recruiter cannot add themselves unilaterally.

```bash
stellar contract invoke --id "$CONTRACT" --source agency --network testnet \
  -- add_agency_recruiter \
  --agency "$AGENCY" \
  --recruiter "$RECRUITER"
```

For the recruiter's signature to be included the recruiter must also pass `--source recruiter` (or the transaction must carry both authorizations). With the Stellar CLI you can combine them in a single multi-signature transaction.

**Panics**
- `"AgencyNotFound"` — the agency address is not registered.
- `"AlreadyInAgency"` — the recruiter already belongs to an agency (including this one).

**Event emitted**
- `("agency_recruiter_added", agency)` with `recruiter` as the data value.

### Removing a member

A recruiter leaves their agency by calling `leave_agency` with their own signature. The agency cannot remove a member; only the recruiter can initiate a departure.

```bash
stellar contract invoke --id "$CONTRACT" --source recruiter --network testnet \
  -- leave_agency \
  --recruiter "$RECRUITER"
```

**Panics**
- `"NotInAgency"` — the recruiter does not currently belong to any agency.

**Event emitted**
- `("agency_recruiter_left", agency)` with `recruiter` as the data value.

After leaving, the recruiter may join another agency or re-join the same one (the agency must invite them again). Engagements the recruiter holds are unaffected.

---

## Agency Dashboard and Member Engagement Views

### Querying members

`get_agency_members(agency)` returns the list of recruiter addresses currently in the agency, or an empty list if the address is not registered.

```bash
stellar contract invoke --id "$CONTRACT" --source admin --network testnet \
  -- get_agency_members \
  --agency "$AGENCY"
```

### Querying a recruiter's agency

`get_recruiter_agency(recruiter)` returns the agency address the recruiter belongs to, or `None` if they are not a member of any agency.

```bash
stellar contract invoke --id "$CONTRACT" --source admin --network testnet \
  -- get_recruiter_agency \
  --recruiter "$RECRUITER"
```

### Aggregated agency stats

`get_agency_stats(agency)` returns an `AgencyStats` struct that aggregates reputation across all current members:

```rust
pub struct AgencyStats {
    pub member_count: u32,   // number of recruiters currently in the agency
    pub total_stars: u64,    // sum of total_stars from every member's rating summary
    pub rating_count: u32,   // sum of rating_count from every member's rating summary
}
```

The average star rating across the agency is `total_stars / rating_count` (handle `rating_count == 0` to avoid division by zero in your frontend). Only current members contribute; a recruiter who has left the agency is no longer included.

```bash
stellar contract invoke --id "$CONTRACT" --source admin --network testnet \
  -- get_agency_stats \
  --agency "$AGENCY"
```

**Panics**
- `"AgencyNotFound"` — the agency address is not registered.

#### Building a member engagement view

To show all engagements across an agency's members, call `get_agency_members` to fetch the member list, then call `get_engagements_by_company` or query your indexer for each member address. The contract does not provide a single combined view, so this fan-out query is done off-chain.

---

## Payout Split Rules

Agency membership does not create a separate payout mechanism. All payouts follow the standard engagement payout rules, which offer two split models:

### Two-way split (`co_recruiter` + `recruiter_split_bps`)

Set `co_recruiter` and `recruiter_split_bps` in `EngagementConfig` at engagement creation. After the platform fee and any arbiter fee are deducted, the net is split as follows:

```text
primary      = net × recruiter_split_bps ÷ 10_000
co_recruiter = net − primary
```

`recruiter_split_bps` is in basis points (0–10 000). A value of `10_000` sends the full net to the primary recruiter with no co-recruiter payment. A value of `6_000` gives 60% to the primary and 40% to the co-recruiter.

The split remainder (rounding dust) always goes to the co-recruiter. For example, a net of `1_001` with `recruiter_split_bps = 3_333` pays `333` to the primary and `668` to the co-recruiter.

### N-way split (`recruiter_splits`)

Set `recruiter_splits` in `EngagementConfig` as a list of up to five `(Address, bps)` pairs. All basis points must sum to exactly `10_000`. Each address receives `net × bps ÷ 10_000`, with the last entry receiving the remainder dust. `recruiter_splits` and `co_recruiter` are mutually exclusive.

### Applying splits to agency members

There is no on-chain mechanism that automatically distributes a payout across agency members. If multiple members of the same agency worked on a placement, set up the split explicitly at engagement creation:

**Example: two agency members sharing a fee 70/30**

```json
{
  "co_recruiter": "<MEMBER_B_ADDRESS>",
  "recruiter_split_bps": 7000
}
```

This pays 70% to the primary recruiter (member A) and 30% to `co_recruiter` (member B). Both must be valid Stellar addresses at the time of engagement creation.

**Example: N-way split across three members**

```json
{
  "recruiter_splits": [
    ["<MEMBER_A_ADDRESS>", 5000],
    ["<MEMBER_B_ADDRESS>", 3000],
    ["<MEMBER_C_ADDRESS>", 2000]
  ]
}
```

The basis points sum to `10_000` (100%). Member A receives 50%, member B 30%, member C 20% of each milestone net payout.

### Payout math reference

For a full worked example including platform fee and arbiter fee interactions, see the [Order of operations](../README.md#order-of-operations) section in the main README.

---

## Storage and TTL

Agency membership data is stored in `persistent` storage with a TTL of `6_300_000` ledgers (~one year at 5-second ledger close). The TTL is extended to this value on every write. If neither the agency nor any of its members interacts with the contract for a full year, the membership records may expire and be evicted from storage. Re-registering the agency restores it with an empty member list.

---

## Quick Reference

| Action | Function | Who signs |
| --- | --- | --- |
| Register an agency | `register_agency(agency)` | `agency` |
| Add a recruiter to the agency | `add_agency_recruiter(agency, recruiter)` | `agency` + `recruiter` |
| Leave an agency | `leave_agency(recruiter)` | `recruiter` |
| Get the agency a recruiter belongs to | `get_recruiter_agency(recruiter)` | — (read-only) |
| Get the members of an agency | `get_agency_members(agency)` | — (read-only) |
| Get aggregated reputation stats | `get_agency_stats(agency)` | — (read-only) |

---

## Related Documentation

- [docs/team-management.md](team-management.md) — company-side team members who can confirm milestones or raise disputes.
- [docs/README.md](README.md) — documentation index.
- [README.md](../README.md) — full contract reference, including payout math and co-recruiter split details.
