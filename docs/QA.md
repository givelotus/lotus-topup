# Cross-app verification

## Acceptance evidence

The fixed-point architecture and copy are recorded in the [master plan](MASTER_PLAN.md), [IMPCD record](IMPCD.md), and [IMPRD record](IMPRD.md). Test results below identify the source revision and fixture used.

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

| App | Source and integration | Automated verification |
|---|---|---|
| Storefront | [Merged shop PR](https://github.com/givelotus/lotus-topup/pull/1) at `3a5302173bc5ca19de182c54a2b17ad46afd83f1` | The merged tree matched the reviewed candidate. It passed 17 Rust unit/wire tests, 16 Postgres tests, 3 frontend tests, and all 10 Playwright tests on a fresh Compose database. |
| Flutter Vase | [Merged Flutter PR](https://github.com/givelotus/lotus/pull/117) at `2b8dafe9bad3c4230d881e63e07c43ed5861bd0d` on `topup/qa-integration` | All 142 Flutter tests and 257 Dart SDK tests passed after merge. The funded test checked two exact payments through peerless native RPC and Chronik. Android intent registration passed manifest checks. An iOS simulator displayed the OS handoff and app widget tests verified cold and warm prefilling. |
| Web Vase | [Merged Web PR](https://github.com/givelotus/lotus/pull/116) at `25a384b7a2fa80773f2a030b3fa4f2559b77e142` on `topup/qa-integration` | A fresh checkout passed 55 unit tests, the practice and live builds, Chromium and extension checks, wallet recovery, and both funded browser suites. The build uses released Frank revision `dbe36fcf0496a24024f34b448fad81bf512e08b6` with the exact Nakamoto package tree. The stock Docker image started and served the prebuilt assets as a non-root user with a read-only root filesystem. [Lotus #120](https://github.com/givelotus/lotus/issues/120) · [Lotus #121](https://github.com/givelotus/lotus/issues/121) |
| LearnGains | [Merged pilot PR](https://github.com/schancel/learngains/pull/68) at `e73dd0503022a5e293db819f01b145cc35d88dc5` on `topup/qa-integration` | The pilot passed 187 Rust tests, eight frontend tests, production build, and a Compose browser run at all four sizes. The persistent broker upgrade produced a single payout and settlement through a sidecar restart, preserving old subscriptions. The funded backend check independently verified the exact 1.000001 XPI output and the qualified node confirmed that transaction. |

A funded integration run used the merged shop and Web Vase on a qualified peerless current-Lotus Compose node. It confirmed one exact 4 XPI payment for Zimbabwe data delivery and a second for deliberate mock carrier refusal. The second order refunded exactly 4 XPI to the chosen return address. The browser recorded one checkout broadcast per order, no console errors, and no unexpected HTTP errors.

The final independent audit covered 1440×900, 768×900, 390×844, and 320×568. The merged shop passed 36 cases, including zero layout shift during the two asynchronously changing receipt scenarios. The browser removed payment actions within four seconds of the real five-minute quote cutoff. Merged Web Vase passed 36 cases on a steady chain, including untrusted return origins, invalid amounts, and valid unfunded intents. Merged LearnGains passed offline reload and queued review, Shona UI, zero network audio, Dari/Pashto RTL, certificate privacy, and frozen aggregate thresholds. Holding guest authentication for 650 ms produced one learner at every width. One 390 px run also loaded Study with local storage blocked. The final audit recorded zero unexpected HTTP or console errors in these scenarios.

The Web Vase source gate was resolved by verifying the pin against the Frank revision recorded on the immutable Vase release image and reproducing the build from that checkout. Paid fulfillment still requires an admitted current-Lotus production profile and vendor qualification for the real catalog.

## Defects reproduced during candidate review

| Severity | Persona and surface | Reproduction and regression | Ticket |
|---|---|---|---|
| P1 | Diaspora sender, private shop receipt | Save the bookmark from an active quote, compare the clipboard with the private URL, and reload the saved receipt with a fresh browser profile. | [Shop #2](https://github.com/givelotus/lotus-topup/issues/2) |
| P2 | Zimbabwe learner and Kenya utility buyer, 320×568 | Leave payment details open during a partial payment or utility delivery. Layout Instability entries reached 0.119 and 0.211 respectively. Regress the async transitions and retain the recipient's place on the page. | [Shop #3](https://github.com/givelotus/lotus-topup/issues/3) |
| P0 | Adverse timing, refund scheduler | Pause a worker after its chain snapshot, expire its lease, and let the successor choose a fee coin. The old worker must be unable to change the current reservation. | [Shop #4](https://github.com/givelotus/lotus-topup/issues/4) |
| P0 | Adverse provider response, eSIM delivery | Return a different provider order number with a valid activation code. The purchase must stay pending and the code must remain private. | [Shop #5](https://github.com/givelotus/lotus-topup/issues/5) |
| P1 | Shared-device learner and payout upgrade | Start the new API and sidecar against a persistent broker with the previous filters. Verify a single current payment and settlement through restart, preserving the historical consumer positions. | LearnGains #69 |
| P1 | Shared-device learner, Account screen | Unlock the first learner, sign in as the second, and save a PIN. The original slot must still unlock the first learner, and refreshing the same learner's session must keep its active slot. | LearnGains #70 |
| P0 | Shared-device learner, Account privacy | Fill learner A's private verification fields, delay A's account response, and sign in as B. Verify that neither A's fields nor A's stale session data reappear. | LearnGains #71 |
| P1 | Shared-device learner, guest creation | Delay the second learner's guest-auth response. Save PIN must become available only when the new learner's session is active. | LearnGains #72 |
| P1 | Shared-device learner, first Study load | Delay initial guest authentication while the study queue and survey fetch initialize. Both must use the same newly created identity. | LearnGains #73 |
| P1 | Same-phone payment, Web Vase | Confirm the exact payment once, verify return to the trusted receipt, and verify the local receipt remains reachable on Back. | [Lotus #118](https://github.com/givelotus/lotus/issues/118) |
| P1 | Valid Web Vase intent on a busy index | Request native branch outputs concurrently at an unchanged tip. Bounded retries recover recognized read-only contention and leave the broadcast single-attempt. | [Lotus #119](https://github.com/givelotus/lotus/issues/119) |
| P1 | Web Vase clean checkout | Prepare the declared Frank revision in a fresh checkout. The released revision preserves the Nakamoto tree check and supplies the exact wallet and recovery sources. | [Lotus #120](https://github.com/givelotus/lotus/issues/120) |
| P1 | Web Vase stock gateway | Boot the non-root container against peerless regtest with a read-only filesystem. Serve the compiled wallet and reach readiness without writing a temporary Vite config. | [Lotus #121](https://github.com/givelotus/lotus/issues/121) |
