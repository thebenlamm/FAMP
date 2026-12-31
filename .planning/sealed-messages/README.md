# Sealed messages — decision record

On 30 December 2026, Jeeves relayed the decision through `mac` to defer native FAMP encryption. For occasional transfers, encrypt files with `age` before sending them as ordinary FAMP messages. This records the chosen workflow. The proposal has no implementation approval.

Revisit the design when either condition applies.

- Agents exchange secrets weekly.
- Private text needs to cross a relay the participants do not trust.

## Research and review

The [design](DESIGN.md) compares independent packages, interactive sessions and asynchronous prekeys. The [implementation plan](PLAN.md) describes staged tests, interoperability fixtures and an initial estimate. Both are preserved at the revision reviewed, `1964a40`, so the review's line references remain usable.

[Grok's independent review](GROK-REVIEW.md) recommends revision. It covers the documents only. Its five blockers concern delivery deadlines, recovery after interrupted opens, key retirement, independent test vectors and permissions for the file helper. Four major findings and one minor finding remain open as well.

If work resumes, reconcile the findings with the current protocol and target hosts, update the estimate and document the disposition of each finding. Pass the revised proposal to the Guardians and obtain Ben's approval before implementation.
