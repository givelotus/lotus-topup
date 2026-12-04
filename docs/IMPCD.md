# IMPCD v3 run

The initial ledger, author intent and acceptance are in the master plan. All 13 claims start open. The critique perspectives are anchor, adversary, minimalist, payment and chain integrity, provider operations, mobile UX/accessibility, and learner-data isolation.

Run settings. Scope starts at C01–C13. Disagreement is the number of claims where revisions differ in substance, tolerance 2. Stable claim identifiers survive edits, with any new mechanism recorded separately if independently testable. Rejected scopes split into contiguous groups of at most four, then individual claims if needed. Accepted scopes widen to adjacent open claims. The run follows the two-accepted-iteration lock rule, with an eight-iteration cap. A concrete counterexample can reopen a locked claim. The stop check requires all design criteria answered and no unresolved severity 8+ finding.

## Round 1 common findings

| Claim | Perspective | Severity / evidence | Smallest fix to consider |
|---|---|---|---|
| C01 | Anchor | 8 argument | Describe four destination blocks as product policy, with real operator availability and legal scope verified separately. Enforce at lookup, quote creation and fulfillment. |
| C02 | Adversary | 8 counterexample | A bearer receipt copied to a referrer exposes the transaction. Store a lookup hash, apply no-referrer/no-store, and keep the masked receipt separate from any mutation authority. |
| C04 | Mobile UX | 8 counterexample | The oracle contract allows a null USD result in a successful envelope. Make quote-lifetime and rate-source status explicit. |
| C05 | Chain integrity | 10 counterexample | A replaced or disconnected transaction can disappear after first observation. Tie fulfillment eligibility to canonical outputs and an explicit confirmation/finality rule. Set a deterministic grace deadline and account for late/extra payments. |
| C06 | Provider operations | 10 counterexample | The vendor may receive the request and the response can be lost. A database lease and client reference cannot establish vendor deduplication. Reconcile uncertainty and park unresolvable attempts. |
| C07 | Chain integrity | 10 counterexample | The first transaction input may belong to another party or have a nonrefundable script. Require a designated valid refund destination and reserve funds for fees. Make refund broadcast retries replay one signed transaction. |
| C08 | Adversary | 9 counterexample | A valid HTTPS URI can point to an impersonator. Bind auto-return to exact configured origins and top-up receipt path. Show the host at confirmation and reject lookalikes and invalid encodings. |
| C09 | Anchor | 10 counterexample | The current Web Vase profile uses current-network Bech32m and Flutter's active payment path uses legacy XAddress and Chronik. A syntactically prefilled link alone cannot make both routes send the same asset. |
| C10 | Minimalist | 6 argument | Reuse the existing connector contract only when positively detected and leave its explicit wallet confirmation in place. |
| C11 | Learner-data isolation | 10 counterexample | A queued request can use the next account's session after a switch. Partition data and compare active account identity at dispatch and response before persisting. A four-digit PIN needs an explicit local threat model. |
| C12 | Mobile UX | 8 argument | Use local voices only, use thresholded groups resistant to differencing, and make the discreet setting apply before first paint. Make pseudonymous publication explicitly opt-in. |
| C13 | Minimalist | 7 counterexample | Existing Lotus and LearnGains work contains user-owned changes. Preserve canonical state, inventory diffs, and isolate independent candidates with traceable base commits. |

## Round 0 ledger

| Claim | State | Design |
|---|---|---|
| C01 | Open | Offer only digital prepaid carrier goods. Parse and normalize E.164 server-side, reject destinations in CU, KP, IR, SY before provider calls, and verify catalog selection belongs to the normalized number and carrier. Carrier lookups can return an explicit correction step for unclear or ported numbers. |
| C02 | Open | Keep checkout on one screen with browser-local optional recent numbers and unguessable opaque receipt tokens. Store phone numbers server-side only for order operations under restricted access and a retention policy. Mask public receipts and remove receipt URLs and phone numbers from logs, analytics, and referrers. |
| C03 | Open | Use an environment-configured brand and endpoints, explicit mock or Reloadly driver, basis-point markup, and a single Compose start. Use dual MIT/Apache-2.0 licensing and source-controlled fixture config. Use mock-only defaults with no live secrets. |
| C04 | Open | Read Explorer /price via a PriceOracle trait. Require a positive exact decimal from the response envelope. Treat 503, null, timeout, and malformed data as quote unavailable. Use XPI_USD_OVERRIDE only when explicitly configured. Round up once in integer base units and persist a five-minute quote using the database clock. |
| C05 | Open | Persist a unique destination script per order and count distinct outputs in integer base units. Show provisional observations as confirming. Mature exact or partial sums before fulfillment. Expired unpaid quotes require fresh checkout. Design late deposits, top-up completion windows, excess amounts, and reorg handling before accepting funds. |
| C06 | Open | Insert one fulfillment outbox row in the same transaction as the funded transition. Use the order ID as Reloadly customIdentifier. Claim with recoverable leases and reconcile ambiguous sends without repeating an operation whose outcome is unknown. |
| C07 | Open | Refund an authenticated return destination on definitive carrier failure. Make refund intents durable, link them to the order, and reconcile broadcast response loss without constructing a second spend. Specify sender ownership, partial and late deposits, and insufficient refund-fee behavior. |
| C08 | Open | Web Vase /send accepts exact decimal and a valid network address, retains review state, shows destination and return host, asks for explicit send confirmation, and can return after successful broadcast. Specify return-origin trust and invalid-link behavior. |
| C09 | Open | Use one canonical lotus:<address>?amount=<xpi> grammar from checkout, QR, and paste. Flutter validates on cold and warm native intake, routes to the scanner-independent send screen, pre-fills exact base units, and preserves explicit send confirmation. Audit address families against each wallet and the chain adapter. |
| C10 | Open | Checkout shows Web Vase, native Vase, copy payment command and separate fields with QR, followed by lotus-connect/1 only after detection. Connection never initiates an automatic send. Test 320 px and first-load gzip under 80 kB. |
| C11 | Open | LearnGains exports one week's deck to the current learner, keeps offline answers queued for server-only grading, and switches distinct existing learner accounts by a local four-digit PIN. Scope caches, replay, service worker, speech, and UI state to the active learner, including on offline switching. |
| C12 | Open | Add Shona, Dari, and Pashto with direction-aware UI, on-device speech with no audio downloads, aggregate-only study group data, Discreet Mode, and pseudonymous verification. Reuse the existing payout flow and account/wallet model. |
| C13 | Open | Use fresh worktree branches for Lotus and LearnGains, a fresh top-up repo, and no more than three concurrent implementation workers. Run only isolated mock/regtest stacks. Ticket observed defects by persona, viewport and evidence, land through independent exact-head review, then rerun the full automated and exploratory gates. |


## Round 1 outcome

Two independent subagents using the inherited Codex model reviewed the same ledger and the same findings. Neither received the other's proposal. Both retained C03 and agreed on the substantive changes in C01, C02, and C04–C13. The consensus ledger is now in the master plan. Distance was 12 changed claims. Specific mechanism disagreements concerned whether to require cryptographic proof of refund address ownership and whether XPI_USD_OVERRIDE should surface in all operator or buyer UI. Disagreement 2 met tolerance. Preserve the refund designation concern for Round 2. No locks after one accepted iteration.

The active native SDK parser treats integers as atoms and does not accept decimal XPI. Flutter's live wallet uses Legacy XAddress and legacy transaction code. LearnGains also validates Legacy addresses and uses a Legacy payout path. Web Vase and Explorer use current Lotus. The owner scope decision for C09 is outstanding. This is severity 10.

Reloadly documents unique identifiers, report filtering, and async status. That evidence supports using a stable order ID and reconciling outcomes. Production credential or carrier transactions did not contribute evidence. OFAC states the comprehensive Syria program was revoked in 2025. The requested four-country destination policy is still enforced as written.

- [Reloadly top-up API](https://docs.reloadly.com/airtime/Top-ups)
- [Reloadly reports API](https://docs.reloadly.com/airtime/operators)
- [Reloadly carrier status and refunds](https://support.reloadly.com/demystifying-the-new-auto-refund-feature)
- [OFAC FAQ 1220](https://ofac.treasury.gov/faqs/1220)

## Round 2 common findings

| Claim | Perspective | Severity / evidence | Smallest fix to consider |
|---|---|---|---|
| C04–C05 | Chain integrity | 8 counterexample | Define exact inclusive/exclusive timing, database timestamp source, late outcomes and treatment of replacement outputs after a timely partial. Do not imply that depth makes delivery reversible. |
| C06 | Provider operations | 9 counterexample | Worker lease might expire while POST is still in flight. Persist dispatch-started before the POST. A successor lease can reconcile but cannot issue a second paid POST on ambiguous outcomes. |
| C07 | Anchor / mobile UX | 9 counterexample | Canonical links carry address and amount only. Neither HTTPS return nor native QR transfers a refund address back to the shop. A first-time manual payer needs an explicit recovery path without assuming sender identity from chain inputs or adding hidden handoff parameters. |
| C08 | Adversary | 8 counterexample | The existing worker/deployment may render only the root entry or cache entry URLs. Check an actual built deployment's /send fallback and ensure return tokens do not enter referrers, logs, analytics or service-worker state. |
| C09 | Anchor | 10 counterexample | Native Flutter and LearnGains payouts are on Legacy. The shared-asset acceptance gate remains open pending scope authorization. Even after approval, old integer QR meanings must remain unambiguous. |
| C11 | Learner-data isolation | 9 counterexample | A switch can leave one request already sent to the correct prior account. Epoch guards prevent device UI leaks, but replay ownership and uniqueness must be enforced by the server, and queued retries must retain the original identity. |
| C12 | Learner-data isolation | 8 counterexample | Minimum group size alone permits join/leave differencing. Freeze cohorts for a publication window, coarsen output, and suppress small changes or new groups until threshold and timing conditions hold. |
| C13 | Minimalist | 7 counterexample | LearnGains upstream and dirty local pilot both use migration version 0013 and edit the composer and router. Use a new version on the upstream base and a manual integration with both behaviors covered. |

## Author decision

Current Lotus is the sole active network for the initiative, including Flutter Vase and LearnGains payouts. The owner confirmed that LearnGains should never have been paying via Lotus Legacy. Preserve custody data and accounting history, disable Legacy send/payout paths in the touched flow, and require explicit ownership/accounting decisions for any real existing Legacy assets. The local pilot never pays through Legacy or converts assets. Intent updated by the author on December 4, 2026.

## Author scope extension and expanded findings

Round 2 accepts the current-Lotus scope update. The additional request broadens the storefront beyond telecom to strictly prepaid utility tokens, digital gift cards and travel eSIMs. All other checkout and payment invariants apply to all four catalogs.

| Claim | State | Initial design for independent review |
|---|---|---|
| C14 | Open | Add Airtime & Data, Utilities, Gift Cards and Travel eSIM tabs. Carry a closed category enum through lookup, quote, confirmation, outbox, receipt and reconciliation. Server-side USD and SKU terms are immutable per order. |
| C15 | Open | Utility provider must advertise and prove prepaid meter-token issuance for each supported biller and country. Validate account/meter before showing payment, use Reloadly plus deterministic mock, and show token only on the bearer receipt. |
| C16 | Open | Gift card provider offers allowlisted region-bound digital prepaid goods. Derive country from product restrictions and validate any requested region. Deliver redemption code on the secret receipt and use Reloadly plus deterministic mock. |
| C17 | Open | Pluggable eSIM provider delivers a QR and LPA activation code using one real adapter and a deterministic mock. Resolve physical coverage countries from provider catalog and reject any product that includes a blocked destination or lacks a verifiable coverage list. |
| C18 | Open | Use category-specific markup variables with generic MARKUP_BPS fallback. Use the same quote expiry and exact-atom formula. For eSIM a 2500 bps markup yields 20% gross margin before service or payment costs when measured over provider cost. |
| C19 | Open | Store codes encrypted with an environment-supplied managed key and versioned authenticated encryption. Sensitive delivery fields appear only in no-store/no-referrer/noindex receipt responses, never analytics, service workers, third-party QR libraries or structured logs. Customer recovery uses the bearer link without login. Refund only when fulfillment failure is definitive and no code has been issued. |
| C20 | Open | Enforce CU/KP/IR/SY on the authoritative destination or full coverage set at catalog, quote and dispatch, and reject cash-like or postpaid products. Exercise every tab and negative policy path in deterministic provider, SQL integration and mock-only Playwright tests. |

Findings for the new open claims. C15 severity 9 counterexample: a utility payment endpoint may settle debt and return no prepaid token. C16 severity 9 counterexample: a product can include regional or cash-equivalent restrictions absent from the user's country selector. C17 severity 9 counterexample: marketing region names do not enumerate countries and mixed-coverage packages can bypass a selected-country-only block. C19 severity 10 counterexample: a vendor HTTP success may precede code retrieval and a timed-out code read can lead to an erroneously issued XPI refund. C18 severity 7 argument: margin is a percentage of sale price while markup is a percentage of provider cost. C20 severity 8 counterexample: a provider catalog update can change admissibility between payment and dispatch. Potential minimum fixes are allowlisted verified product capabilities, fail-closed coverage and first-write provenance, protected fulfillment payloads, and a refund fence tied to terminal provider proof.

## Round 2 outcome

Independent revisions from the same inherited Codex model agreed on the half-open quote boundary, database observation times, the durable pre-submission fence, a payer-designated refund address before instructions are shown, the actual Web Vase route and cache checks, current-only scope, network-tagged payout state, serialized replay and frozen aggregate cohorts. The owner specified five-minute quote locking, so the optional 15-minute partial grace remains on the disputed list and the ledger retains one five-minute cutoff. One substantive disagreement met tolerance. C01–C03 and C10 had two accepted rounds with no change or, for C01–C02, two observations of the same post-Round-1 form have not yet occurred. C03 is locked. Round 2 changed C04–C09 and C11–C13. C14–C20 are an author scope update and enter open.

Independent source checks identified a first-review race in the dirty LearnGains pilot candidate. Separate valid tickets can both see no card-state row and both award credit. The ledger requires serialization on an existing learner/item guard and a test that makes both requests overlap. A migration must also segregate any existing untagged financial rows before enabling current-Lotus disbursements. Neither baseline proves the new settlement or replay rules.

The pinned Lotus registry admits a current-Lotus regtest and a qualified public testnet but does not identify an admitted current-Lotus mainnet. The test scope is the isolated regtest profile only. Live coverage, production profile admission, and production operations were outside all evidence gathered here.

## Vendor catalog evidence

Reloadly's Utilities API handles prepaid and postpaid billers through overlapping endpoints. A live catalog entry requires an explicitly qualified prepaid token-bearing biller. An accepted bill transaction without a retrievable meter token does not demonstrate fulfilled purchase. Gift Cards purchase and code retrieval are separate. Gift transactions may be pending after order submission, and a failed result can precede confirmed reversal. eSIM Access exposes an explicit coverage list, stable transaction ID, price fencing and subsequent allocation fetch. The mock and wire fixtures exercise these distinctions without touching vendor balances.

- [Reloadly Utilities API](https://docs.reloadly.com/utility-payments/Pay-Bill)
- [Reloadly Gift Cards orders and redemption](https://docs.reloadly.com/gift-cards/Orders/Order-Gift-Card)
- [eSIM Access API](https://docs.esimaccess.com/)

## Round 3 outcome

Independent expansion reviews converged on a server-selected typed offer, a verified prepaid meter token requirement, narrow closed-loop gift SKU scope, eSIM Access, exact category-specific price arithmetic, first encrypted delivery persistence, and policy revalidation at dispatch. The fresh convergence pass demonstrated an expiry race where a timely provisional output could mature after confirmed partials had already been refunded. The accepted fence is one transactionally locked order disposition and one allocation per outpoint, with no fulfillment after a refund-only decision. The 30-minute settlement observation cap only affects already timely outputs. The five-minute purchase deadline is unchanged. Gift card, utility and eSIM secret receipts now have a separate status-only wallet return capability. Both URLs retain the /r/ shape.

Two unresolved launch proofs stay in the acceptance map. The registered profiles do not admit a current-Lotus mainnet. A generic utility payment does not establish actual issuance and retrieval of a prepaid meter token for a named biller. The software can run against its isolated local fixtures and qualified current-Lotus regtest. A real vendor catalog must independently qualify before it can sell the affected SKU.

The accepted changes revised C05, C08, and C14–C20. Optional extra partial grace and restriction of mock refunds to a pre-existing wallet proof are disputed and rejected, consistent with the author's five-minute deadline and manual payment path. C01–C04, C06, C07 and C09–C13 have stabilized across consecutive accepted review scopes where unchanged. The next round checks the remaining open deltas for a fixed point.

## Round 4 outcome

The two revisions agreed on the ledger apart from one concrete severity-8 counterexample. With a 100-atom quote, payments of 70 and 40 require the second output to fund 30 atoms of principal and 10 atoms of reimbursement. A whole-output classification cannot represent this. C05 now allocates exact atoms in a single accounting operation and separately fences whole-UTXO spend reservations. The initial consensus on no change was reopened by that counterexample. The safety correction has a substantive distance of one, and the final scope is C05 plus its effect on C07.

## Round 5 and stop rule

Two independent revisions of the C05/C07 scope using the same inherited Codex model returned empty change sets. Disagreement was zero. The consensus delta was empty, and no unresolved severity 8+ finding remained in the mock/regtest design. The architecture reached the fixed-point stop rule. Stable claims outside the final scope remained unchanged. The last-modified C05 remains recorded as open to new counterexamples.

The master plan answers the local implementation criteria for catalog and destination eligibility, pricing and quote deadlines, finality, outbox and failure behavior, payer-designated refunds, same-phone wallet confirmation and return, current-Lotus funds, local learning and profile privacy, and exact-head QA. Evidence comprised repository source, two independent revision samples per decision round, official vendor behavior descriptions, baseline tests and the author's scope decisions. No vendor transactions or stakeholder testing ran. The external launch proofs in Round 3 remain outstanding. Local verification and independent implementation review are separate from this design stop.
