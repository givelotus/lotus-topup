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
