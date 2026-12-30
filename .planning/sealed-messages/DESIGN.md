# Sealed messages for FAMP

Proposal for review · 30 December 2026

Start with one small file for one pinned receiver. Private text travels as file bytes. The sender seals it locally before FAMP queues anything. The receiving operator explicitly opens it into a protected directory. A delivery receipt means ciphertext arrived. It says nothing about who opened it.

## Why this shape

| Option | Sleeping receiver | Later compromise | Operational cost |
| --- | --- | --- | --- |
| A. Independent HPKE packages | Send with a current signed card. Delivery still depends on queue and freshness limits. | A stolen receiver key exposes captured packages for that key. | One key ring and a durable record of opens. |
| B. Authenticated interactive exchange per conversation | Both endpoints must participate before the first private message. | Ephemeral exchange with verified identities and erasure can protect completed sessions. A leaked live session key exposes its traffic. | Handshake retries, session binding, ordering and restart recovery. Efficient for long conversations. |
| C. Asynchronous prekeys and a ratchet | Can start offline while published prekeys last. | Erased message keys protect past traffic. Fresh exchanges can restore future security under the protocol's assumptions. | Prekey inventory, atomic consumption, skipped keys and rollback-safe session storage. |

Choose A for occasional handoffs. Revisit C if sustained private chat or per-message forward secrecy becomes a requirement. B fits continuously available endpoints. See [HPKE security considerations](https://www.rfc-editor.org/rfc/rfc9180.html#section-9), [asynchronous setup](https://signal.org/docs/specifications/x3dh/) and [Double Ratchet](https://signal.org/docs/specifications/doubleratchet/).

## What the boundary buys

The relay, gateway, broker, mailbox readers and observers of their logs can learn identities, routes, timing, IDs, thread links, key generation, approximate size and retry patterns. They can delay, drop or duplicate traffic. They receive ciphertext. Changing protected fields invalidates authentication. Ordinary messages still expose their bodies.

Separate OS accounts and private directories exclude ordinary local users. Require encrypted storage for source, key store and destination, with keys unavailable on a locked stolen disk. Exclude plaintext and secret keys from backups, indexing and crash reports. Root, an unlocked compromised endpoint, a malicious authorized recipient and processes with the helper's privileges can read secrets. A model with unrestricted shell access as that user could read the file later. Use a distinct service account with a narrow, operator-configured handle interface for agent use.

Stolen sender signing credentials allow impersonation. A stolen receiver signing key can authorize fraudulent future cards, so require independent approval of changed encryption fingerprints. Neither signing key alone decrypts archived packages. A wrong endpoint cannot open a misrouted package. Choosing the wrong authorized recipient at send time is irreversible. Bind each source handle to an approved recipient fingerprint and show the principal and fingerprint before operator approval.

## Keys and time

Generate a dedicated X25519 pair per receiving endpoint with the library's OS-backed random generator. Keep Ed25519 solely for signatures. Store the private key in the helper account's OS credential store, scoped to that endpoint, with sync and backup disabled. If locked or unavailable, fail closed. Keep public cards and durable trust state in private local storage.

Use a separately signed peer-card attachment. Its exact JCS fields are `v` (1), `principal` (canonical FAMP address), `signer` (Ed25519 public key), `kid` (raw X25519 public key), `generation` (positive safe integer), `issued`, `expires` and `status` (`active` or `revoked`). Sign the ASCII bytes `FAMP-seal-card-v1`, one zero byte and the canonical object with the paired identity. Carry the signature separately. All binary fields here and in the sealed body use unpadded canonical base64url. Times use UTC RFC 3339 whole seconds ending in Z.

Verify against the locally paired signing pin and exact address. Exchange cards manually first. Confirm SHA-256 fingerprints of raw public keys over an independent trusted channel. Persist the highest generation per endpoint, reject conflicting equal generations and remember revoked keys permanently. An identical import is idempotent. Require a fresh operator-approved card on loss of state. A directory can distribute cards but cannot establish trust.

Proposed defaults are a 30-day key lifetime and signed card validity up to 24 hours, renewed under increasing generations and capped by key retirement. Allow 60 seconds of future clock skew for issuance. Require current validity at send and package expiry within the card window. Rotate early, stop sending to the previous key and keep it for opening until its last issued card expires. Then erase it. Short lifetimes limit exposure only after effective deletion of every copy. All captured traffic for a still-held key remains exposed.

On compromise disable the local key immediately, purge queued sends for it, distribute a higher-generation signed revocation and confirm directly with peers. Re-pair independently if the signer is suspect. Disconnected senders can miss revocation until card expiry. Suspend sending on known uncertainty. Reject unopened revoked packages and have the operator replace any exposed credential before a fresh send. Revocation cannot recall copies.

## Wire contract

Propose a new negotiated envelope revision with a closed `sealed` class. Require signed card support and a compatible route before reading input. Use a version-specific ingress that rejects unsupported traffic before ordinary dispatch. A legacy client cannot be upgraded by a new field. Prove refusal on actual older builds, including relays that forward arbitrary bytes. Exclude such routes unless version gating is enforced before them. No text fallback, forwarding into channels, task execution or automatic opening.

1. Allocate immutable envelope ID and timestamp before sealing. Body fields are exactly `h`, `enc`, `ct`. Header `h` has `v` (1), `from`, `to`, `signer`, `kid`, `id`, `thread`, `ts`, `expires`. Use canonical full addresses, sender signing public key, receiver encryption public key and lowercase hyphenated UUIDv7 IDs. Thread is the root ID, equal to ID for standalone sends. Match duplicated routing, causality, identity and time fields exactly to the verified envelope and local destination. Reject aliases, extra fields, duplicates and noncanonical encodings.
2. Use RFC 9180 Base mode, suite 0x0020 / 0x0001 / 0x0001 (X25519-HKDF-SHA256, HKDF-SHA256, AES-128-GCM). Use a fresh HPKE context per file, sequence zero only. Info is ASCII `FAMP-sealed-v1` followed by one zero byte. Associated data is UTF-8 RFC 8785 JCS of `h`. Plaintext is the exact file bytes. Carry the 32-byte encapsulation in `enc` and ciphertext including the 16-byte tag in `ct`. Candidate library is [OpenSSL 3.5 HPKE](https://docs.openssl.org/3.5/man3/OSSL_HPKE_CTX_new/) via reviewed Rust bindings, subject to review evidence and platform checks.
3. Sign the complete sealed envelope using existing INV-10 canonical signing rules. Require the trusted sender's signature before decryption. Base mode alone provides no sender identity. The original signed object must survive transport intact. Verify again at open, including local authorization and current revocations. Preserve gateway quarantine. Never treat decrypted bytes as instructions.
4. Require positive lifetime up to 24 hours, reject future timestamps beyond 60 seconds and reject at or after expiry. Existing stricter ingress deadlines still apply. Retry identical bytes within them. After expiry require explicit fresh authorization and a new ID. Do not silently refresh timestamps.

## Operator and agent interface

Proposed commands use local handles provisioned by the operator. For example, `famp sealed send --file-handle billing-input --to finance` resolves a preapproved private regular file and exact pinned destination. `famp sealed open --id <uuid> --out-handle billing-drop` writes a generated basename derived from the ID inside the approved directory. Agents can invoke only permitted handle pairs. The consumer reads under its own restricted access policy.

Accept no inline content, arbitrary paths, stdin, stdout export or sender-supplied filename. Pin directory descriptors, reject links, nonregular files, unsafe ownership, multiple hard links and broad permissions. Read at most 16,385 bytes from the checked descriptor. Return only status, generated name and byte count on open. Keep bytes, original names, paths and library diagnostics out of prompts, tracing, error reports and shell history. Clear temporary buffers on all exits.

After authentication, reserve the sender signing key, destination and ID in a durable unique ledger shared across threads and key rotations. Serialize opens. Publish only authenticated bytes via an exclusive 0600 temporary file in a 0700 directory, sync, atomically install without replacement, sync directory, then record completion. Bind the reservation to the signed package digest and destination. Recover interrupted publications under lock using recorded file identity. If uncertain, block for operator reconciliation. Never recreate a completed file after consumption. Retain records through expiry plus skew, refuse clock rollback or ledger loss until reconciled.

| Local result | Condition |
| --- | --- |
| UNSUPPORTED | Missing capability, incompatible version or route |
| SIZE | Outside 1–16,384 plaintext bytes or above 32 KiB signed wire size or any smaller transport cap |
| MALFORMED | Invalid structure, encoding or field length |
| UNTRUSTED | Signature, pin, card or authorization failure |
| EXPIRED | Time window failure |
| WRONG_RECIPIENT | Address or thread mismatch |
| KEY_UNAVAILABLE | Unknown, retired, revoked or locked local decryption key |
| REPLAY | Already reserved or completed ID |
| OPEN_FAILED | HPKE authentication or decapsulation failure, including mismatched private material |
| OUTPUT_BLOCKED | Unsafe destination, collision, storage or recovery failure |

Bound input before parsing. Check structure, identity, time and destination before key access. Release failed reservations only when publication is impossible. Report generic rejection remotely. Keep detailed codes local.

## Planning record

Paths below are relative to `.planning/`. These records establish intent. Implementation compatibility remains a review gate.

- `ROADMAP.md:113` and `phases/13-public-reachability-decision-spike/13-DECISIONS.md:58–66` correct the opaque-relay assumption and defer payload encryption and TCP pass-through beyond v1.1.
- `phases/17-protocol-grade-ingress-reachability-implementation/17-04-PLAN.md:435` accepts relay visibility. That phase's `17-CONTEXT.md:31–32` requires freshness and bounded replay protection.
- `STATE.md:64,67,81,109` records directory trust limits, the milestone's Layer 0 freeze and existing JCS/Ed25519 rules. `PROJECT.md:110` lists closed body schemas. Schedule a versioned protocol change after explicit scope approval.
