# Lotus Top Up

A white-label, account-free storefront for prepaid airtime, mobile data, utilities, closed-loop gift cards, and travel eSIMs. Checkout uses current Lotus (XPI) and works with the Web Vase handoff, a native Vase payment link, or an exact payment URI and QR code.

## Run locally

```sh
docker compose up --build
```

Open **http://localhost:4173**. Compose uses a private Postgres database, deterministic providers and a database-backed mock chain. Its test price is **0.25 USD per XPI**. The storefront does not inject payments unless a fixture key is explicitly configured. To change the published port, set both `TOPUP_PORT` and `PUBLIC_ROOT_DOMAIN` and allow that origin in Vase. A Web Vase instance at **http://127.0.0.1:4181** handles the URL handoff and must allow the return origin **http://localhost:4173**.

The optional regtest adapter checks a specific isolated current Lotus node, disables mock injection, and still uses mock providers. Use a fresh database and supply the following values before starting the binary.

| Environment variable | Value |
| --- | --- |
| `CHAIN_MODE` | `regtest` |
| `LOTUS_REGTEST_RPC_URL` | Dedicated fixture RPC origin, such as `http://127.0.0.1:12604` |
| `LOTUS_REGTEST_CHRONIK_URL` | Matching fixture Chronik origin, such as `http://127.0.0.1:18442` |
| `LOTUS_REGTEST_BLOCK_ONE` | Block-one identifier in RPC byte order |
| `LOTUS_REGTEST_RPC_USER` and `LOTUS_REGTEST_RPC_PASSWORD` | Disposable fixture credentials |
| `DATABASE_URL` and `CHECKOUT_KEY` | Dedicated fixture database and hex-encoded 32-byte installation key |
| `XPI_USD_OVERRIDE` | Exact positive fixture USD rate. Required for an offline lab using local test funds. |

Fund the public refund reserve address printed on boot from the same regtest instance before running native refund scenarios.

## Run against public testnet

Run a dedicated current-Lotus node synced to `wss://testnet.lotus.net:11605/p2p/ws` with native Chronik enabled. Keep RPC and Chronik on loopback or a private container network. Set `LOTUS_TESTNET_RPC_URL`, `LOTUS_TESTNET_CHRONIK_URL`, `LOTUS_TESTNET_RPC_USER`, and `LOTUS_TESTNET_RPC_PASSWORD` for that node. For a node running on the Docker host, use `http://host.docker.internal:<port>`. The shop verifies the canonical `lotus-v2-public-testnet-2` genesis, block-one checkpoint, native signing chain ID and Chronik profile. The adapter requires a connected, synced testnet node and gives testnet orders their own database and address derivation.

```sh
TOPUP_PORT=42735 PUBLIC_ROOT_DOMAIN=http://localhost:42735 \
  docker compose -p lotus-topup-testnet-shop -f docker-compose.yml -f docker-compose.testnet.yml up --build
```

Use a Vase receive address beginning with `txpi1`. The default hosted wallet opens in a separate tab for manual Send. Copy the shop’s payment address and exact amount into the wallet. The payment URI and QR are also available for compatible testnet wallets. A Web Vase instance with the checkout intent route can use `VASE_WEB_INTENTS=true` and its own trusted return allowlist. Testnet uses mock fulfillment. Fund the printed testnet refund reserve before testing refunds.

## White-label settings

| Environment variable | Setting |
| --- | --- |
| `BRAND_NAME` | Name displayed in checkout, page title, and installation manifest, default `Top Up` |
| `PUBLIC_ROOT_DOMAIN` | Exact HTTPS origin, or explicit loopback HTTP fixture |
| `VASE_WEB_URL` | Exact Web Vase origin. Its return allowlist must contain the storefront origin. |
| `VASE_NATIVE_INTENTS` | Show Open Vase App for builds that support the storefront’s network. Defaults to `false` on public testnet and `true` on regtest and mock. The payment URI and QR are always available. |
| `TOPUP_PROVIDER` | `mock` for the admitted test profiles |
| `MARKUP_BPS` | Default markup applied to cost, from 0 through 10000 basis points |
| `MARKUP_BPS_AIRTIME`, `MARKUP_BPS_UTILITY`, `MARKUP_BPS_GIFTCARD`, `MARKUP_BPS_ESIM` | Category overrides. eSIM falls back to 2500 bps if neither override nor the generic value is set. |
| `PRICE_ORACLE_URL` | Explorer price endpoint, default `https://explorer.givelotus.org/v1/explorer/price` |
| `XPI_USD_OVERRIDE` | Explicit fixed price mode. Remove it outside the default Compose fixture to read Explorer. |
| `CHECKOUT_KEY` | Persisted 32-byte key, required when launching the binary directly. Compose generates a private local key in its own volume automatically. |
| `CONFIRMATIONS` | Required canonical confirmation depth, default 2, range 1 through 100 |

The same installation key must be retained with the database. It protects receipt capabilities and encrypted delivery. Back up the key and avoid logging either receipt token. Use independently random configuration and database credentials for each hosted installation.

The production adapters implement the Reloadly airtime, utility and gift card APIs and eSIM Access. A live gift SKU needs explicit closed-loop and single-code qualification. Products requiring a separate PIN do not reach checkout. Running with paid providers is disabled while the current Lotus production profile is unadmitted. A live utility SKU additionally needs evidence for prepaid-only vending, meter verification, no arrears collection and secret token retrieval from that provider. The storefront contains no cash-out or fiat transfer path.

## Test

Set `DATABASE_URL` to a disposable local Postgres fixture with permission to create temporary databases. The Rust unit and integration suites both include database-backed cases.

```sh
npm --prefix frontend ci
npm --prefix frontend run build
npm --prefix frontend test
cargo test --locked
```

Run the browser suite against the isolated Compose stack with its mock route enabled. Use the same randomly generated key at Compose start and in the Playwright process.

```sh
export MOCK_CHAIN_KEY="$(openssl rand -hex 24)"
docker compose up -d --build --wait
npm --prefix frontend exec -- playwright install chromium
npm --prefix frontend run test:e2e
```

The browser suite covers all four catalogs, mobile and desktop receipts, partial payment, provider refusal, protected receipt artifacts, and blocked destinations. The separate native integration lab exercises the actual Web and Flutter wallets and chain.

## Settlement

Only canonical, adequately confirmed current-Lotus payments are eligible for fulfillment. A five-minute quote can accumulate more than one payment, and canonical replacements retain their own first observation. Postgres claims provider and refund work durably. The application saves acceptance and its provider reference before requesting any activation or redemption code. Following an ambiguous eSIM Access response, the application can replay the committed request with the original transaction ID for up to five minutes from dispatch. It never changes the transaction ID, SKU, quantity or price. Other uncertain purchases are reconciled using the original provider report. The wallet return token grants status only. Delivery details require the separate secret receipt link.

A refund is made in XPI to the address chosen before payment. A prepared refund has a committed transaction ID and exact transaction bytes. A retry uses those same bytes. If an input reorgs before signing and persistence, the application releases the unprepared reservation and recalculates the refund for remaining canonical inputs. Confirmed refunds are checked for 24 hours. A lost confirmation or unavailable chain observation returns the refund to a pending state until it can be verified again. Release readiness requires a durable resolution path for irrecoverably invalidated prepared refunds and eSIM orders still unresolved after the replay window.

## License

The original storefront is available under either [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE). The pinned [Lotus Rust SDK subset](vendor/lotus-rust/UPSTREAM.md) retains its upstream MIT license. [Design and acceptance criteria](docs/MASTER_PLAN.md)
