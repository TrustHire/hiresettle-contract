# Team Management

This document covers the two ways a company or recruiter can delegate on-chain actions to other addresses without sharing their primary key: **cosigners** and **company team members**.

For recruiting agency accounts — how recruiters form firms, share a dashboard, and split payouts — see [docs/agencies.md](agencies.md).

---

## Cosigners

A cosigner is a secondary address that may act with full company-side (or recruiter-side) authority on all engagements.

- `set_company_cosigner(company, cosigner)` — registers a cosigner for the company. The company's own key must sign.
- `set_recruiter_cosigner(recruiter, cosigner)` — registers a cosigner for the recruiter. The recruiter's own key must sign.

A cosigner can do everything the primary address can do, including proposing cancellations, accepting amendments, and topping up escrow. A cosigner **cannot** manage team members.

---

## Company Team Members

A company can register **team members**: addresses that may confirm milestones or raise disputes on the company's engagements without holding the company's key.

Each member has one of two roles:

```rust
pub enum CompanyMemberRole {
    Confirmer, // confirm_milestone, confirm_milestone_with_note, batch_confirm_milestones
    Disputer,  // raise_dispute, batch_raise_dispute
}
```

Only those four entry points accept a team member. Every other company-side entry point checks only the company address or its cosigner. A member therefore cannot propose or accept a cancellation, change amendments, or top up escrow.

### Managing members

The company's own key must sign each of these calls. A cosigner cannot manage members.

- `add_company_member(company, member, role, expires_at_ledger, engagement_ids)` — registers the member or overwrites their existing role, expiry, and scope. `expires_at_ledger` is the first ledger at which the membership no longer applies; `0` means no expiry. `engagement_ids` is `None` for company-wide access, or a list of 1–20 engagement IDs the member may act on. An empty or longer list is rejected.

- `remove_company_member(company, member)` — takes effect immediately; the member's next call fails. Removing a non-member address is allowed and still emits `company_member_removed`.

- `get_company_member_role(company, member)` → `Option<CompanyMemberRole>` — returns the member's role, or `None` if the address is not a member or the membership has expired.

- `get_company_member_scope(company, member)` → `Option<Vec<String>>` — returns the engagement IDs the member is limited to, or `None` for company-wide access (or a non-member).

### Cosigners vs team members

| | Cosigner | Team member |
| --- | --- | --- |
| Registered by | Company's own key | Company's own key |
| Rights | All company-side actions | Only the actions of their assigned role |
| Can cancel, amend, top up, or transfer | Yes | No |
| Can manage other members | No | No |
| Scoped to specific engagements | No | Optional (1–20 engagement IDs) |
| Expiry | None | Optional (`expires_at_ledger`) |

### Acting identity for indexers

Team members are not identified in the standard `milestone_confirmed` and `dispute_raised` events. When a registered member acts, the contract also emits a secondary event that names them:

- `milestone_confirmed_by_member` — emitted once per milestone confirmed by a member via `confirm_milestone`, `confirm_milestone_with_note`, or `batch_confirm_milestones`.
- `dispute_raised_by_member` — emitted by `raise_dispute`. `batch_raise_dispute` does **not** emit it; indexers should treat batch disputes as company-attributed.

Neither event is emitted when the company address or a cosigner acts. Match these secondary events in the same transaction as the standard event.

---

## Related Documentation

- [docs/agencies.md](agencies.md) — recruiting agency accounts, member management, and payout split rules.
- [docs/README.md](README.md) — documentation index.
- [README.md](../README.md) — full contract reference.
