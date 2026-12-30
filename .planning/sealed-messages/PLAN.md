# First sealed handoff

30 December 2026 · proposed work after review

**First usable milestone is step 6.** Two paired hosts can transfer one small credential through a verified direct route with manually exchanged cards and an operator-controlled file on each end. Require all earlier steps and review of the combined implementation before any real use. Tests use only public fixtures and synthetic data. A relay and general private conversations can wait.

## Before implementation

Give the design and plan to a second model in a fresh context without the author's reasoning. Ask it to trace an offline handoff, a key change and a crash during opening. Record its objections and revisions. Send the revised documents and unresolved issues to the Guardians, then obtain Ben's explicit go-ahead. This proposal grants no release or production access.

After approval, check actual envelope schemas, timestamp ownership, route negotiation, keyring permissions and ingress limits against the planning record. Obtain permission for the protocol revision if Layer 0 is still frozen. Confirm the chosen library and Rust interface have relevant independent review, supported builds and usable secure storage on both target hosts. Stop if those checks fail. Revisit the library choice before considering any custom bindings.

## Build in small steps

For each row, run the named test first, save its failing assertion, make the smallest change that passes, then rerun the existing signing, gateway and quarantine suites. Use isolated temporary hosts and stores throughout. The tests below are proposed.

| Step | First failure to demonstrate | Passing result | Engineer-days |
| --- | --- | --- | --- |
| 1. Route and version | A legacy destination or missing capability accepts a send or reads its source. | A sealed-only route rejects before file access. Exercise both version directions, an old relay and a stripped capability. Verify zero ordinary inbox or task events. | 2–3 |
| 2. Receiver enrollment | An unpaired card or an older generation replaces a pin after restart. | Generate and store a separate key, sign and import the card, confirm fingerprint, rotate and revoke. Reject conflicting generations, expired cards, locked stores and changed signers. | 3–5 |
| 3. Package codec | The published base vector or canonical header bytes differ. | Pass the vectors below in two implementations. Verify outer signature before open. Exercise all bound fields, malformed lengths and size boundaries. | 2–4 |
| 4. File boundary | A synthetic marker reaches a transcript, or the agent account can read the drop. | Restrict both handle mappings and OS permissions. Check successful and failed sends, cancellation, verbose mode, panic output, unsafe paths, link swaps, full disk and occupied names. | 3–5 |
| 5. One open | Two simultaneous opens publish twice, or restart recreates a consumed file. | Crash at every reservation, sync, publish and completion boundary. Recover safely or block. Test replay after rotation, ledger loss, clock rollback and expiry. | 2–4 |
| 6. Direct integration | A two-host synthetic transfer loses signature validity, leaks bytes or produces the wrong output. | Exercise real CLI entry points in isolation. Queue while the consumer sleeps, restart, deliver, explicitly open once and compare exact bytes inside the test harness. Repeat with agent handles. | 3–5 |

Budget **15–26 engineering days** for one supported host pair, plus review turnaround. Allow another 3–6 days for relay compatibility and offline queue tests if needed. Additional OS credential stores or a new transport negotiation layer require re-estimation.

At step 6 inspect captured traffic, queues, inspector, inbox, model transcripts, process arguments, history and logs for the marker, its encoded forms and source filename. Only fixture source, trusted helper memory and approved output may contain the content. Verify a second OS user is denied. Demonstrate expiry while asleep, normal rotation during transit and emergency revocation before open. Check that a receipt never implies successful opening.

## Interoperability fixtures

1. **HPKE known answer.** Import every input and expected output from [RFC 9180 Appendix A.1.1](https://www.rfc-editor.org/rfc/rfc9180.html#appendix-A.1.1), including sequence zero. Use the RFC's own info and AAD for this case. Expected encapsulation is `37fda3567bdbd628e88668c3c8d7e97d1d1253b6d4ea6d44c150f741f1bf4431`. Compare the full ciphertext and recovered bytes against the linked vector.
2. **FAMP encoding.** Info hex is `46414d502d7365616c65642d763100`. For the header below, the single line between fences, excluding the newline, is the expected UTF-8 AAD. Feed the fields in reverse order to the canonicalizer. Repeated-byte public fields here are serialization placeholders only.

```json
{"expires":"2026-12-30T23:00:00Z","from":"agent:a.example/alice","id":"01a2c91e-d901-7cd2-8d99-ea5a6aed7832","kid":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA","signer":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA","thread":"01a2c91e-d901-7cd2-8d99-ea5a6aed7832","to":"agent:b.example/bob","ts":"2026-12-30T22:42:51Z","v":1}
```

3. **Cross-library package.** Substitute base64url of A.1.1 `pkRm` for kid and the [RFC 8032 §7.1 test 1](https://www.rfc-editor.org/rfc/rfc8032.html#section-7.1) public key for signer. Pin those synthetic identities. Freeze time at 22:43 UTC that day. Use A.1.1 `ikmE` through the RFC's deterministic test derivation only in fixtures. Seal hex `000aff` with FAMP info and updated AAD. Expect the same encapsulation as case 1, 19 ciphertext bytes and exact recovery of three bytes. At step 3 publish full expected ciphertext, canonical signing input, signature and wire bytes after independent agreement. Production APIs must exclude deterministic randomness controls.
4. **Negative cases.** A changed ciphertext with original signature yields UNTRUSTED. Re-sign the changed ciphertext using the fixture signer and expect OPEN_FAILED. A different thread consistently changed in both header and envelope and re-signed without resealing also yields OPEN_FAILED. Unknown local kid yields KEY_UNAVAILABLE. At exactly 23:00 UTC expect EXPIRED. A second open before expiry yields REPLAY. Sizes 0 and 16,385 yield SIZE. Sizes 1 and 16,384 must round-trip on a route with sufficient capacity. Every rejection leaves zero new output files.

## Stop conditions and later work

Stop if the sender cannot bind final routing metadata before enqueue, older clients can expose or forward a package, an endpoint cannot isolate the file from model tools, either implementation disagrees, or recovery can publish twice. If the required sleep interval exceeds ingress freshness, pause offline rollout and design separate outer delivery freshness while preserving a signed immutable inner package. Do not relax existing gateway checks.

After direct delivery, qualify relay routes under the same tests. Defer automatic card distribution, padding, large files, groups and conversation state. Reconsider asynchronous prekeys before extending the confidentiality promise to past messages.

The three decisions most in need of review are the actual offline delivery window, the enforceability of the agent/helper account boundary on each host, and the availability of a reviewed HPKE integration across target platforms.
