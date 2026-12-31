# Grok review of FAMP sealed messages

Reviewed DESIGN.md and PLAN.md at commit `1964a403f9120118e08ddec90a741ff3a9ddd717`. Grok received line-numbered copies in a fresh session. The findings and proposed requirements below are the reviewer's recommendations.

**Revise.** Do not start step 1 until findings F1–F5 are written into the documents and the step-6 claim matches a defined delivery window.

This review used only the two pasted documents. Planning-record line citations were not opened. No code, crypto recomputation, or RFC fetch.

## Trace

| Topic | Result |
| --- | --- |
| Offline delivery | Claimed for a sleeping receiver, then subordinated to an unstated ingress bound. F1, F8. |
| Rotation and revocation | Send-stop, open-keep, erase, and `KEY_UNAVAILABLE` disagree. F3. |
| Identity binding | Right idea; the bound field set, card generation rule, and address grammar are not pinned. F3, F6. |
| Endpoint permissions | Account split is a stop condition with no read-grant rule. F5. |
| Publication and crash recovery | Install sequence is careful; `REPLAY` contradicts resume. F2. |
| Concurrency | Global open lock is stated; revocation-during-install and two drop handles are not. F2, F7. |
| Receipts | Opening is correctly excluded; “arrived” has no durability point. F8. |
| Legacy | Refusal-before-read is right; “direct” two-host path does not name the gateway. F7. |
| Independent vectors | RFC HPKE import is real. The FAMP package vector is not yet reproducible. F4. |
| Scope and estimate | Day arithmetic adds up. The total omits work the milestone text includes. F9. |
| Tests vs requirements | Several normative sentences have no acceptance row. Matrix below. |

## Facts from the text

- Info hex `46414d502d7365616c65642d763100` is ASCII `FAMP-sealed-v1` plus one zero byte (DESIGN 42, PLAN 33).
- The case-2 object keys are already in lexicographic order. The line is ASCII, so this input needs no JSON string escapes. Reverse-order input is a canonicalizer test, not a second AAD.
- `kid` / `signer` placeholders are 43 `A`s, the unpadded base64url length of 32 bytes.
- The sample `id` has version nibble `7` and variant nibble `8`.
- Named suite `0x0020 / 0x0001 / 0x0001` matches the algorithms written beside it. The stated encapsulation hex is 32 bytes. This review did not recompute RFC 9180 A.1.1.
- AES-128-GCM as named uses a 16-byte tag, so plaintext `000aff` has ciphertext length 19 (PLAN 39).
- Step ranges sum to the stated **15–26** days (PLAN 19–26).
- Case 3’s expected ciphertext, signing input, signature, and wire bytes are deferred to step 3 (PLAN 39). Case 2’s all-zero public keys have no fixture private key.

## Assumptions

- Labeled **assumption** where the documents use “existing” rules without restating them: INV-10 bytes, address grammar, ingress freshness, quarantine path, envelope field names.
- **Unverified inherited project claim:** a local accept can be signaled before a durable mailbox append. Not re-derived here. It matters only to F8.
- **Not assumed:** that 24 hours exceeds the ingress bound. The conflict is that the bound is unnamed while sleep-queue is required.

## Findings

### F1 — Blocker. Sleeping delivery has no number

**Lines:** DESIGN 5, 11, 33, 44; PLAN 5, 28, 44, 26.

**Fact:** Paragraph 1 and option A offer a sleeping receiver. Card and package windows run to 24 hours. DESIGN 44 says stricter ingress deadlines still apply, and identical bytes may be retried only inside them. PLAN step 6 requires queue, sleep, restart, deliver. PLAN 44 says if that sleep exceeds ingress freshness, pause offline rollout. PLAN 26 prices offline-queue tests as an optional extra 3–6 days.

**Why:** Two clocks exist: package `ts`/`expires`, and whatever ingress measures at accept or delivery. They are not ordered. A step-6 test with a short sleep can pass while a 24-hour handoff is impossible. The optional 3–6 days is the same behavior step 6 already requires.

**Requirement:** Name the ingress predicate, including when it is evaluated. For this milestone pick one: **Online-window:** both ends complete transfer inside the measured ingress bound; sleep longer than that bound is out of scope. **Queued-window:** the broker’s durable hold is specified, and the package stays deliverable until `expires` without a silent `ts` change. Package `expires` is at most the card window and at most the delivery hold.

**Acceptance:** A published number for the hold. One test sleeps past `expires` and must not open. One test at `expires − 1s` opens once. If the online-window choice is taken, step 6 does not say the consumer sleeps past the ingress bound, and the extra 3–6 days is a later milestone.

### F2 — Blocker. `REPLAY` erases crash recovery

**Lines:** DESIGN 52, 63, 65, 67; PLAN 23.

**Fact:** Reserve `(signer, destination, id)` after authentication, then publish, then complete. `REPLAY` is any already reserved or completed id. Failed reservations are released only when publication is impossible. Uncertain recovery blocks. A completed file is never recreated after consumption. PLAN 23 allows “recover safely **or** block” at every crash boundary.

**Why:** A crash after reserve and before complete leaves a reservation. The retry is the same id, so `REPLAY` forbids the resume DESIGN 52 requires. “Or block” lets an implementation pass by always blocking, including when the temp file and digest match. “File identity” does not say package digest, plaintext hash, or inode. Consumption is not a state. A missing file can mean consumed, not-yet-installed, or crashed-after-sync.

**Requirement:** Under one lock, after a successful open into memory:

| State on disk and ledger | Result |
| --- | --- |
| No record | Reserve, publish, complete, return success |
| Incomplete, same package digest and plaintext hash, final name absent, temp matches | Finish that file, return success, one file |
| Complete, final file present and hash matches | Return success with the same name and byte count, zero new bytes |
| Complete or consumed, final file absent | `RECONCILE`, zero new files |
| Same id, different digest or hash | `RECONCILE`, zero new files |
| Ledger missing or clock predicate tripped | `RECONCILE`, zero new files |

Reserve only after HPKE success. `OPEN_FAILED` writes no reservation. Records live until `expires` plus the same skew used for acceptance. Purge cannot precede `expires`.

**Acceptance:** Crash injected after reserve, after temp sync, after rename, after directory sync, and after the completion record. Each case asserts file count, bytes, and the code above. A second concurrent open yields one file. A consumed file plus a completion record yields `RECONCILE` and zero new files. Deleting the ledger yields zero files.

### F3 — Blocker. Key lifetime, generation, and retirement have no single predicate

**Lines:** DESIGN 31, 33, 35, 62; PLAN 20, 28.

**Fact:** Highest generation per endpoint is stored. Equal conflicting generations are rejected. Identical import is idempotent. Revoked keys are remembered permanently. Defaults are a 30-day key and a card up to 24 hours, “renewed under increasing generations.” On rotation, stop sending to the previous key, keep it until its last card expires, then erase it. `KEY_UNAVAILABLE` includes “retired.” Local compromise disables the key, purges queued sends, and distributes a higher-generation revocation. Unopened revoked packages are rejected.

**Why:** “Renewed under increasing generations” has no subject. If every 24-hour card bumps generation, manual exchange is daily, which option A does not cost. If a card can refresh `expires` at the same generation, that conflicts with equal-generation rejection unless an exception is written. `KEY_UNAVAILABLE` for “retired” forbids the open that the overlap rule requires. “Remember permanently” and “erase” name one store; identifiers and private keys need different lifetimes. Lower generation is not an explicit reject. Revocation does not say it is only a signed card, nor which `kid` it covers.

**Requirement:**

- Generation increases only when the X25519 key changes, the pinned Ed25519 signer changes, or the status becomes `revoked`.
- A later card for the same principal, `kid`, signer, generation, and `active` status may replace `issued` and `expires` only. Any other equal-generation difference is a conflict.
- Generation lower than the stored high is rejected. The stored high survives restart.
- A `kid` that was revoked or erased never becomes active again.
- Sending uses one currently valid `active` card whose principal is `to` and whose `kid` is the header `kid`. `card.issued ≤ package.ts` and `package.expires ≤ card.expires ≤ key retirement`.
- Opening with a previous key remains allowed until that key’s last card expiry, then the private key is erased. Until erasure the code is not `KEY_UNAVAILABLE`.
- After local revocation, the private key is unusable immediately. Honest open of an unopened package returns `KEY_UNAVAILABLE` and writes zero files. Captured copies are still readable to whoever holds the key; the requirement does not claim recall.
- Revocation input is only that signed card, checked against the local pin. A directory flag is ignored.

**Acceptance:** Restart does not let an older generation replace a pin. Same-generation `kid` or status change is rejected. Same-generation later expiry is accepted once. Overlap: seal to key N, publish key N+1, open succeeds once. After key N’s card expiry, open is `EXPIRED` or `KEY_UNAVAILABLE` and writes nothing. Revoke key N, open before package expiry, zero files. A later active card for a new `kid` does not revive the revoked `kid`. Byte-identical card import does not change storage. Locked store fails closed before the source file is read.

### F4 — Blocker. The FAMP vector is not independent yet

**Lines:** DESIGN 29, 42; PLAN 21, 32–40.

**Fact:** Case 1 imports RFC 9180 A.1.1 and uses the RFC’s own info and AAD. Case 2 pins FAMP info and one AAD line. Case 3 substitutes A.1.1 `pkRm` and the RFC 8032 §7.1 test-1 public key, freezes “22:43 UTC,” and seals `000aff`, but does not give `ts`, `expires`, `id`, `thread`, `from`, `to`, AAD hex, or the test-1 secret. Expected ciphertext and signature are published only after step-3 agreement. Case 4 re-signs with “the fixture signer.” Case 2’s signer is 32 zero bytes.

**Why:** Encapsulation can match case 1 only if the ephemeral key is the A.1.1 ephemeral key. Ciphertext cannot be checked until every AAD byte is fixed. Agreement between two runs of the same library is not a second implementation. The re-sign case is impossible for the zero placeholder. There is no card-signature vector at all.

**Requirement:** Before implementation, freeze a fixture file that contains raw `ikmE` usage limited to tests, the RFC 8032 test-1 seed, every header field as RFC 3339 `Z` strings, AAD as hex, info as hex, the card domain string `FAMP-seal-card-v1` plus one zero byte as hex, and expected `enc`, `ct`, INV-10 signing input, and signature. Expected package bytes come from a second HPKE implementation and a second Ed25519 implementation. Production builds have no caller-supplied randomness. Case 4’s mutations apply only to this pinned package.

**Acceptance:** The failing test compares those frozen bytes. A one-byte AAD mismatch fails the test. Two production seals of the same file produce different `enc`. The test runner has no path that writes the oracle with the code under test.

### F5 — Blocker. The helper boundary is a gate without a grant

**Lines:** DESIGN 21, 48–50; PLAN 22, 28, 48.

**Fact:** A distinct helper account and narrow handles are required. Output is an exclusive `0600` file in a `0700` directory. The consumer reads under its own policy. The agent account must not read the drop. A second OS user is denied. PLAN 48 leaves enforceability of this boundary open, while step 6 requires it.

**Why:** `0600` owned by the helper is unreadable to a different consumer, and readable to every process in the helper account. DESIGN 21 already says a shell as that user can read the file later. No rule names the ACL or group that lets the consumer read while the agent cannot. Handle-map ownership is unstated, so an agent who can edit the map can retarget both handles.

**Requirement:** State the uids: who may send, who may open, who may read the drop, who may edit the handle map. For this milestone the agent uid may invoke only preapproved handle names and receives status, basename, and byte count. The agent uid cannot read or write the drop, the key store, or the handle map. The map is operator-owned and resolves each source handle to one canonical principal and one raw-key fingerprint. `--to` must match that principal or be absent. Mismatch fails before the source file is read. Response basenames contain no slash.

**Acceptance:** As the agent uid, open succeeds and a directory listing, read, and stat of the drop fail. A second OS user is denied. Rewriting the handle map as the agent fails. `--to` pointing at another approved principal reads zero source bytes and sends nothing. Verbose, panic, and error paths contain the marker, its encodings, the source filename, and absolute paths zero times.

### F6 — Major. Binding rules needed for a second implementer

**Lines:** DESIGN 23, 29–31, 41, 43, 48; PLAN 19, 40.

**Fact:** Header fields must match “duplicated” envelope fields and the local destination. Aliases and extra fields are rejected for the sealed header. Cards list fields but do not say the schema is closed. The sample CLI uses `--to finance` while the wire requires a canonical address. `thread` equals `id` for standalone sends. This milestone has no non-standalone send. PLAN 40 changes `thread` in header and envelope, re-signs, does not reseal, and expects `OPEN_FAILED`.

**Why:** The duplicated set is not a list. If `thread` must equal `id`, PLAN 40 is an illegal header and should fail before HPKE. AAD binding should be tested with a field that stays legal, such as `expires` moved by one second and still inside the card window. Short names on the wire will diverge. An extra card field will diverge.

**Requirement:** For this revision, `thread` equals `id`. `h` is a JSON object. AAD is the exact JCS bytes of `h` stored on the wire, not a second serialization. The envelope revision normatively lists the outer fields that must equal `from`, `to`, `signer`, `id`, `thread`, `ts`, and `expires`. `kid` must equal the approved card for `to`. Address grammar is copied into this spec. Cards use the same closed-schema, canonical-encoding, and exact-length rules as `h`. Unknown `h.v` or envelope revision is `UNSUPPORTED`. A bad type is `MALFORMED`.

Check order, first match: bound and structure; signature and pin; field equality; time; destination and thread; key present and not revoked; HPKE; ledger and publish. Remote callers receive one generic rejection. Local codes stay local.

**Acceptance:** Reseal is not performed. A legal `expires` change in both header and envelope, re-signed, returns `OPEN_FAILED` and zero files. `to` differing between header and envelope returns `WRONG_RECIPIENT` before key use. Extra card field, `+00:00` time, padded base64, and `thread ≠ id` return `MALFORMED`. Unknown version returns `UNSUPPORTED` and does not read the source file. A remote observer cannot distinguish those local codes.

### F7 — Major. “Direct route” and legacy refusal are different paths

**Lines:** DESIGN 39, 43; PLAN 5, 19, 44, 46.

**Fact:** Step 1 requires both version directions, an old relay, a stripped capability, and zero ordinary inbox or task events. Step 6 is two hosts on a verified direct route. Relay qualification is later. Gateway quarantine is preserved and existing gateway checks stay. The signed object must survive intact.

**Why:** Cross-host delivery in this project’s architecture goes through the gateway. A same-host or in-process pass can meet step 6’s words while a re-encoding gateway breaks the signature, or quarantine holds the package where `open` does not look. Step 1 correctly tests refusal. It does not qualify a relay route. Those are different claims and should stay separate.

**Requirement:** Define step 6’s path as two hosts, gateway present, no extra relay. `open` reads only mailbox state that has already passed current quarantine. Sealed class creates zero task-FSM transitions and is not forwarded to a channel. Routes that cannot prove the revision before the first hop are `UNSUPPORTED` before the source file is read. Adding a field to an old revision is not an upgrade.

**Acceptance:** On the named two-host path, the opened bytes match and the gateway transcript shows an intact signature. A quarantined package is not openable until the existing release rule says so. An old build and an old forwarder produce zero inbox records and zero FSM transitions. A current ordinary message still crosses the same path.

### F8 — Major. A receipt needs a place

**Lines:** DESIGN 5, 19; PLAN 28.

**Fact:** A receipt means ciphertext arrived and says nothing about opening. Observers may delay, drop, or duplicate. PLAN 28 checks only that a receipt does not mean open.

**Why:** “Arrived” can mean local accept, broker append, or recipient durable store. Those are different events. The negative test can pass with a receipt that fires before any durable copy exists.

**Requirement:** Name one emitter and one durability point. The receipt carries the envelope id, is covered by the existing signature rules, and is emitted only after that point. Failed enqueue emits none. Duplicate delivery still opens at most once.

**Acceptance:** Drop before the durability point yields no receipt and no file. A receipt followed by no `open` leaves zero plaintext files. Two deliveries of the same bytes yield one file. The test report quotes the durability point it actually observed.

### F9 — Major. The estimate excludes the milestone’s own gates

**Lines:** DESIGN 73; PLAN 11, 17–26, 46–48.

**Fact:** DESIGN 73 says payload encryption was deferred beyond v1.1 and that a versioned change waits on explicit scope approval. PLAN 11 repeats the gates: schema, Layer 0 permission, reviewed HPKE, secure storage on both hosts. PLAN 26 says another OS credential store or a new negotiation layer needs a new estimate. The 15–26 days cover one host pair. Step 6 also includes agent handles, sleep, rotation in transit, and revocation.

**Why:** The day sum is arithmetically right and still conditional. Two hosts are not costed as two credential stores. Sleep-queue is both inside step 6 and an optional add-on (F1). The v1.1 deferral is an open scope change, correctly gated, and not yet superseded.

**Requirement:** Keep the pre-implementation stops. Add a banner that this proposal does not supersede the deferral until scope approval is recorded. Name the two host operating systems. If their credential stores differ, put that cost inside the milestone estimate. Split step 6’s passing sentence so it lists only behavior whose window and account rules are already specified.

**Acceptance:** The plan’s day total is recomputed from the rows that remain in the milestone. A row whose precondition failed is not counted as done.

### F10 — Minor. Pin the remaining wire nits before calling the vector done

**Lines:** DESIGN 27–29, 41–44, 50, 57, 67; PLAN 33–40.

**Requirement and check, each one line:**

- Times match `YYYY-MM-DDTHH:MM:SSZ` only. Fractional seconds, offsets, and leap seconds are `MALFORMED`.
- `ts > now + 60s` is rejected. `ts == now + 60s` is accepted. Card `issued` uses that same predicate. State it.
- Clock rollback means observed time earlier than the newest ledger time. The detector is this comparison, and the result is `RECONCILE`.
- UUIDv7’s embedded time is not required to equal `ts`. The fixture’s one-minute gap is legal.
- Generation is an integer from 1 through `2^53 − 1` in canonical JCS form. `1.0` and `1e0` are `MALFORMED`.
- Hash fingerprints over the raw 32-byte key. Display 64 lowercase hex characters and the key role. A hash of the base64 text is the wrong value.
- Derive the plaintext cap from the tightest transport cap minus the largest legal envelope overhead. Until that table exists, 16,384 is a proposal. A route that cannot carry the overhead returns `SIZE` before the source read.
- Publish on the same filesystem as the drop. `EXDEV` is `OUTPUT_BLOCKED`.
- Opened bytes are written as themselves. A fixture whose plaintext is a FAMP message or a shell script produces zero sends, tasks, or child processes.
- Sender signing keys do not decrypt. A fixture sealed to the receiver and opened with the sender’s materials fails.
- Sealed class is not a directory client. Card distribution stays manual for this milestone.
- Panic and error output omit file bytes. Zeroization is required on normal and error returns. `SIGKILL` residue is an accepted residual and is not claimed to be cleared.

## Requirements against tests

| Requirement | Where tested | Gap |
| --- | --- | --- |
| Refuse before file read | PLAN 19 | Holds only if F1 and F6 codes are ordered |
| Card pin, rotation, revocation | PLAN 20 | Permanence, lower generation, overlap open, reissue |
| RFC HPKE vector | PLAN 32 | Sound independent oracle |
| FAMP package vector | PLAN 34–39 | Inputs and oracle deferred (F4) |
| Sign before decrypt | PLAN 40 | Sound for a broken signature |
| AAD binding | PLAN 40 | Uses a field this revision may forbid (F6) |
| Size 0, 1, 16384, 16385 | PLAN 40 | Wire-cap overflow absent |
| Leak and second user | PLAN 22, 28 | Read grant undefined (F5) |
| Crash and replay | PLAN 23 | Codes contradict the prose (F2) |
| Two-host exact bytes | PLAN 24, 28 | Path and quarantine unnamed (F7) |
| Receipt is not an open | PLAN 28 | Positive durability absent (F8) |
| Expiry while asleep, rotation in transit, revoke before open | PLAN 28 | No durations or state predicates |
| Closed card schema, skew boundary, no silent `ts` refresh, retry of identical bytes, new id after expiry | — | No row |
| Production build rejects test randomness | PLAN 39 prose | No failing test |
| Generic remote rejection | DESIGN 67 | No row |
| Quarantine unchanged | DESIGN 43, PLAN 44 | No row |

## Residual decisions

These are choices, not defects, once written down:

- Online-window versus queued-window (F1). This decides the milestone.
- Approval once at handle provisioning, or a prompt on every send.
- AES-128-GCM is already chosen and matches A.1.1. Keep it; do not leave it open.
- Named HPKE crate and the two host operating systems, after the PLAN 11 evidence gate.
- Whether one principal may have two drop handles. F2 assumes one output namespace per id.

## Strengths

- Option A is an honest no-forward-secrecy choice, and captured traffic for a held key stays exposed.
- Base mode’s missing sender authentication is stated, with signature verification required first.
- Card, seal, and envelope domain strings are distinct.
- Receipts are forbidden from meaning “opened.” Revocation is forbidden from meaning “recalled.”
- Legacy refusal is on old builds and dumb forwarders, with no text fallback and no task dispatch.
- Publication uses a private directory, an exclusive temp file, no replacement, and no recreation after consumption.
- Case 1 is the correct kind of oracle: import the RFC vector unchanged, including its info and AAD.
- Stop conditions name real abandon points: unbound routing metadata, a second publish, and library disagreement.
- The process gate withholds production use and asks for this review before implementation.

## Verdict condition

**Go** becomes reasonable when F1–F5 are edited into these two documents, the fixture file from F4 exists, and step 6’s paragraph lists only the chosen window and the chosen uid split. The HPKE-plus-outer-signature construction can stay. The lifecycle, recovery, and milestone sentences cannot stay as they are.
