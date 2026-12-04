# Cross-app verification

## Acceptance evidence

The fixed-point architecture and copy are recorded in the [master plan](MASTER_PLAN.md), [IMPCD record](IMPCD.md), and [IMPRD record](IMPRD.md). This record distinguishes the unchanged baseline from candidate and merged results.

| App | Baseline source | Baseline result |
|---|---|---|
| Web Vase | Lotus `96925400b514eea6f376e98d7e232aebf595779a` | 49 Node tests passed with the exact prepared Nakamoto artifact. Fresh live-source reconstruction was not verified. |
| Flutter Vase | Lotus `96925400b514eea6f376e98d7e232aebf595779a` | 128 Flutter tests passed. |
| LearnGains | `aee294e8654fd74e5edce7bac34e413628081fa3` | 178 Rust tests passed, including the sponsor integration with isolated Postgres. Frontend production build passed. |
| Storefront | New repository | No baseline implementation. |

## Exploratory matrix

| Persona | Viewports | Required observations |
|---|---|---|
| Zimbabwe student | 390×844 and 320×568, also responsive sanity at 768×900 and 1440×900 | Carrier recognition, exact link and confirmed return, browser-local recents, partial recovery, quote expiry, offline Shona deck and PIN switch. |
| Afghan shared-device learner | 390×844 and 320×568, also responsive sanity at 768×900 and 1440×900 | Dari and Pashto direction and mixed-direction fields, first-paint discreet view and pseudonymous verification, eligible Afghanistan telecom bundle. |
| Diaspora sender | All four viewports | Philippine and Kenya phone flows, QR payload parsing, receipt bookmark reload, eSIM country coverage and one-phone manual install, eligible gift code, utility meter token. |
| Adverse input | All four viewports | Country controls per catalog, rejected return URLs and amounts, one charge under concurrent submission, compensation after definite provider failure, secret receipt vs status-only return, current-Lotus-only routing, no console exceptions or unexpected HTTP errors. |

Run against separate local fixture databases and fresh browser profiles. Capture route, input, browser viewport, screenshot or response evidence, reproduction, severity and exact commit for each defect. Deliberately rejected requests are recorded as expected responses. Count unexpected responses separately. Include actual browser interaction for drafts, permissions, payment buttons, clipboard, receipt reload, focus and RTL. Associate post-merge evidence with the exact integrated revisions.

## Production isolation

Existing default branches automatically trigger production delivery. Merge reviewed integration PRs into dedicated non-default branches for this mock-only initiative. The new shop must not run production fulfillment without an admitted current-Lotus production profile and verified vendor terms for each enabled product.

## Candidate and merged results

Candidate runs and the independent post-merge browser audit are pending.

## Defects reproduced during candidate review

| Severity | Persona and surface | Reproduction and regression | Ticket |
|---|---|---|---|
| P1 | Diaspora sender, private shop receipt | Save the bookmark from an active quote, compare the clipboard with the private URL, and reload the saved receipt with a fresh browser profile. | [Shop #2](https://github.com/givelotus/lotus-topup/issues/2) |
| P2 | Zimbabwe learner and Kenya utility buyer, 320×568 | Leave payment details open during a partial payment or utility delivery. Layout Instability entries reached 0.119 and 0.211 respectively. Regress the async transitions and retain the recipient's place on the page. | [Shop #3](https://github.com/givelotus/lotus-topup/issues/3) |
| P0 | Adverse timing, refund scheduler | Pause a worker after its chain snapshot, expire its lease, and let the successor choose a fee coin. The old worker must be unable to change the current reservation. | [Shop #4](https://github.com/givelotus/lotus-topup/issues/4) |
| P0 | Adverse provider response, eSIM delivery | Return a different provider order number with a valid activation code. The purchase must stay pending and the code must remain private. | [Shop #5](https://github.com/givelotus/lotus-topup/issues/5) |
| P1 | Shared-device learner and payout upgrade | Start the new API and sidecar against a persistent broker with the previous filters. Verify a single current payment and settlement through restart, preserving the historical consumer positions. | LearnGains #69 |
| P1 | Shared-device learner, Account screen | Unlock the first learner, sign in as the second, and save a PIN. The original slot must still unlock the first learner, and refreshing the same learner's session must keep its active slot. | LearnGains #70 |
