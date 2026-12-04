<script setup>
import { computed, nextTick, onMounted, onUnmounted, ref, shallowRef, watch } from 'vue';
import {
  atoms, detectConnector, newCheckoutKey, paymentLinks, paymentPath, remainingForWallet,
  sessionRead, sessionWrite, storedReceipt,
} from './payment.js';

const categories = [
  { id: 'airtime', label: 'Airtime & data', title: 'Mobile top-up', subtitle: 'Add data or talk time to a prepaid number.', mark: '◔' },
  { id: 'utility', label: 'Utilities', title: 'Prepaid utilities', subtitle: 'Buy an electricity token for a prepaid meter.', mark: '⌁' },
  { id: 'giftcard', label: 'Gift cards', title: 'Digital gift cards', subtitle: 'Buy a code for someone to redeem.', mark: '◇' },
  { id: 'esim', label: 'Travel eSIM', title: 'Travel eSIM', subtitle: 'Get mobile data for an unlocked, eSIM-compatible phone.', mark: '◈' },
];
const markets = [
  ['AF', 'Afghanistan'], ['JP', 'Japan'], ['KE', 'Kenya'], ['PH', 'Philippines'],
  ['GB', 'United Kingdom'], ['US', 'United States'], ['ZW', 'Zimbabwe'],
];

const regionNames = new Intl.DisplayNames(['en'], { type: 'region' });
function displayDestination(value) {
  return /^[A-Z]{2}$/.test(value) ? (regionNames.of(value) || value) : value;
}

const category = ref('airtime');
const current = computed(() => categories.find((entry) => entry.id === category.value));
const country = ref('');
const phone = ref('');
const meter = ref('');
const refund = ref('');
const remember = ref(false);
const recents = ref([]);
const offer = ref('');
const offers = ref(null);
const chosenCarrier = ref('');
const carriers = computed(() => category.value === 'airtime' && offers.value
  ? [...new Set(offers.value.options.map((option) => option.supplier))] : []);
const visibleOffers = computed(() => (offers.value?.options || [])
  .filter((option) => !chosenCarrier.value || option.supplier === chosenCarrier.value));
const config = ref(null);
const receipt = ref(null);
const activePath = ref(null);
const returnPath = ref(null);
const pending = ref(null);
const busy = computed(() => pending.value !== null);
const error = ref('');
const copyStatus = ref('');
const offersHeading = ref(null);
const receiptHeading = ref(null);
const receiptStatus = ref(null);
const paymentPanel = ref(null);
const connector = shallowRef(null);
const qr = ref('');
const esimQr = ref('');
const qrOpen = ref(false);
const tick = ref(Date.now());
const expiresLocally = ref(0);
let lookupSerial = 0;
let receiptTimer;
let clockTimer;
let qrSerial = 0;
let esimQrSerial = 0;
let esimQrSource = null;
let submitKey = null;
let lastInput = null;

const paying = computed(() => receipt.value?.payment_address && config.value && returnPath.value
  && expiresLocally.value > tick.value && atoms(receipt.value.remaining) > 0);
const payableAmount = computed(() => paying.value
  ? remainingForWallet(receipt.value.remaining, config.value.minimum_payment) : '');
const links = computed(() => paying.value ? paymentLinks(
  config.value.public_origin, config.value.vase_url, returnPath.value, receipt.value.payment_address, payableAmount.value,
  { hrp: config.value.address_hrp, intent: config.value.vase_web_intents },
) : null);
const expiry = computed(() => receipt.value && new Intl.DateTimeFormat(undefined, { timeStyle: 'short' })
  .format(new Date(receipt.value.expires_at)));
const esimParts = computed(() => receipt.value?.delivery?.kind === 'esim'
  ? receipt.value.delivery.lpa.split('$') : []);
const statusText = computed(() => {
  if (!receipt.value) return '';
  const { status, seen, expected, remaining, refunded } = receipt.value;
  switch (status) {
    case 'awaiting_payment':
      return expiresLocally.value <= tick.value ? 'The payment window closed.' : 'Waiting for payment.';
    case 'partial':
      return expiresLocally.value <= tick.value
        ? 'The payment window closed. We’re checking the payment received.'
        : `Received ${seen} of ${expected} XPI. Send ${remaining} XPI to the same address before ${expiry.value}.`;
    case 'confirming': return 'Payment seen. Waiting for confirmation.';
    case 'processing': return 'Payment confirmed. Waiting for delivery.';
    case 'pending_code': return 'The provider accepted your order. Your code is being prepared.';
    case 'delivered': return 'Zap. Delivered.';
    case 'expired': return 'The quote expired. Start a new top-up for a fresh price.';
    case 'refund_pending': return 'Your XPI refund is in progress.';
    case 'refunded': return `${refunded} XPI refunded.`;
    default: return 'We’re checking this order. Keep your receipt link.';
  }
});

function tolerantStorage(key, fallback) {
  try { return JSON.parse(localStorage.getItem(key) ?? 'null') ?? fallback; } catch { return fallback; }
}

function clearRecent() {
  recents.value = [];
  remember.value = false;
  try { localStorage.removeItem('top-up-numbers'); } catch {}
}

function rememberNumber() {
  if (!remember.value || category.value !== 'airtime') return;
  recents.value = [phone.value.trim(), ...recents.value.filter((number) => number !== phone.value.trim())].slice(0, 4);
  try { localStorage.setItem('top-up-numbers', JSON.stringify(recents.value)); } catch {}
}

function resetOffers() {
  lookupSerial += 1;
  offers.value = null;
  offer.value = '';
  chosenCarrier.value = '';
  error.value = '';
  pending.value = null;
  submitKey = null;
  lastInput = null;
}

watch([category, phone, meter, country], resetOffers, { flush: 'sync' });

function destination() {
  return {
    category: category.value,
    country: category.value === 'airtime' ? null : country.value || null,
    phone: category.value === 'airtime' ? phone.value.trim() : null,
    meter: category.value === 'utility' ? meter.value.trim() : null,
  };
}

async function request(path, body) {
  const response = await fetch(path, {
    method: body === undefined ? 'GET' : 'POST',
    ...(body === undefined ? {} : { headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) }),
    credentials: 'omit',
    referrerPolicy: 'no-referrer',
    cache: 'no-store',
  });
  if (!response.ok) {
    let message = 'The service couldn’t complete this request. Try again.';
    try { message = (await response.json()).error || message; } catch {}
    throw new Error(message);
  }
  return response.json();
}

async function findOffers() {
  if (busy.value) return;
  if (category.value === 'airtime' && /^\+(53|850|98|963)/.test(phone.value.replace(/[ ()-]/g, ''))) {
    error.value = 'This destination is unavailable.';
    return;
  }
  const serial = ++lookupSerial;
  pending.value = 'lookup';
  error.value = '';
  try {
    const list = await request('/api/offers', destination());
    if (lookupSerial !== serial) return;
    rememberNumber();
    offers.value = list;
    chosenCarrier.value = carriers.value[0] || '';
    offer.value = '';
  } catch (problem) {
    if (lookupSerial === serial) error.value = problem.message;
    return;
  } finally {
    if (lookupSerial === serial) pending.value = null;
  }
  await nextTick();
  if (lookupSerial !== serial || !offersHeading.value) return;
  offersHeading.value.focus({ preventScroll: true });
  offersHeading.value.scrollIntoView({ block: 'nearest' });
}

async function quote() {
  if (busy.value || !offer.value) return;
  const serial = ++lookupSerial;
  pending.value = 'quote';
  error.value = '';
  const input = { target: destination(), offer: offer.value, refund_address: refund.value.trim() };
  const currentInput = JSON.stringify(input);
  if (currentInput !== lastInput || !submitKey) {
    submitKey = newCheckoutKey();
    lastInput = currentInput;
  }
  try {
    const result = await request('/api/orders', { ...input, idempotency_key: submitKey });
    if (lookupSerial !== serial) return;
    if (!paymentPath(result.return_path) || !paymentPath(result.receipt_path)) {
      throw new Error('The receipt wasn’t valid. Try the same checkout again.');
    }
    sessionWrite(`status:${result.return_path}`, result.receipt_path);
    sessionWrite(`return:${result.receipt_path}`, result.return_path);
    activePath.value = result.receipt_path;
    returnPath.value = result.return_path;
    history.pushState({}, '', result.receipt_path);
    setReceipt(result.receipt);
    await nextTick();
    receiptHeading.value?.focus();
    if (!connector.value) connector.value = await detectConnector(config.value.caip2);
  } catch (problem) {
    if (lookupSerial === serial) error.value = problem.message;
  } finally {
    if (lookupSerial === serial) pending.value = null;
  }
}

function setReceipt(next) {
  receipt.value = next;
  if (paymentPath(next.return_path) && activePath.value) {
    returnPath.value = next.return_path;
    sessionWrite(`status:${next.return_path}`, activePath.value);
    sessionWrite(`return:${activePath.value}`, next.return_path);
  }
  expiresLocally.value = Date.now() + next.expires_in_seconds * 1000;
  const lpa = next.delivery?.kind === 'esim' ? next.delivery.lpa : null;
  if (lpa !== esimQrSource) {
    esimQrSource = lpa;
    esimQr.value = '';
    const serial = ++esimQrSerial;
    const path = activePath.value;
    if (lpa) displayQr(lpa).then((value) => {
      if (serial === esimQrSerial && path === activePath.value && receipt.value?.delivery?.lpa === lpa) {
        esimQr.value = value;
      }
    }).catch(() => {});
  }
}

async function refresh() {
  const path = activePath.value;
  if (!path) return;
  try {
    const next = await request(`/api/receipts/${path.slice(3)}`);
    if (path !== activePath.value) return;
    setReceipt(next);
    error.value = '';
  } catch (problem) {
    if (path === activePath.value) error.value = problem.message;
  }
}

async function openRoute() {
  const path = paymentPath(location.pathname);
  receipt.value = null;
  esimQrSerial += 1;
  esimQr.value = '';
  esimQrSource = null;
  copyStatus.value = '';
  qrOpen.value = false;
  error.value = '';
  if (!path) {
    activePath.value = null;
    returnPath.value = null;
    return;
  }
  activePath.value = storedReceipt(path) || path;
  if (activePath.value !== path) history.replaceState({}, '', activePath.value);
  returnPath.value = paymentPath(sessionRead(`return:${activePath.value}`));
  await refresh();
}

async function copy(value, success) {
  try {
    await navigator.clipboard.writeText(value);
    copyStatus.value = success;
  } catch {
    copyStatus.value = 'Copy unavailable. Select the displayed text to copy it.';
  }
}

function saveReceipt() {
  const path = paymentPath(activePath.value);
  if (!path || !config.value || !receipt.value?.refund_address) return;
  return copy(new URL(path, config.value.public_origin).href, 'Receipt link copied.');
}

async function displayQr(value) {
  const { default: encoder } = await import('qrcode');
  return encoder.toDataURL(value, { errorCorrectionLevel: 'M', margin: 2, scale: 4 });
}

watch(() => Boolean(links.value), (payable, previouslyPayable) => {
  if (payable || !previouslyPayable || !paymentPanel.value) return;
  const focused = paymentPanel.value.contains(document.activeElement);
  // The QR and address details can make the page longer than the settled receipt.
  // Return to the receipt before removing those controls so the viewport won't clamp
  // to the end of the shorter page with the new payment result below the fold.
  if (focused || window.scrollY > 0) window.scrollTo({ top: 0, behavior: 'instant' });
  if (focused) nextTick(() => receiptStatus.value?.focus({ preventScroll: true }));
}, { flush: 'pre' });

watch(() => qrOpen.value ? links.value?.native : null, async (paymentUri) => {
  const serial = ++qrSerial;
  qr.value = '';
  if (!paymentUri) return;
  try {
    const code = await displayQr(paymentUri);
    if (serial === qrSerial) qr.value = code;
  } catch {
    copyStatus.value = 'QR code unavailable. You can copy the payment link instead.';
  }
});

function connectPayment() {
  const port = connector.value;
  if (!port || !paying.value || !navigator.userActivation?.isActive) return;
  port.postMessage({
    protocol: 'lotus-connect/1', method: 'wallet_fulfillIntent', id: crypto.randomUUID(),
    caip2: config.value.caip2, broadcast: true,
    intent: { kind: 'lotus-payment', recipient: receipt.value.payment_address, amount: payableAmount.value },
  });
  port.close();
  connector.value = null;
  copyStatus.value = 'Review and confirm the payment in Vase.';
}

onMounted(async () => {
  recents.value = tolerantStorage('top-up-numbers', []);
  if (!Array.isArray(recents.value)) recents.value = [];
  const suggested = new URLSearchParams(location.hash.slice(1)).get('phone');
  if (suggested && /^\+[0-9 ()-]{5,35}$/.test(suggested) && location.pathname === '/') {
    phone.value = suggested;
    history.replaceState({}, '', '/');
  }
  await openRoute();
  try {
    config.value = await request('/api/config');
    document.title = config.value.brand;
  } catch (problem) { if (!error.value) error.value = problem.message; }
  clockTimer = setInterval(() => { tick.value = Date.now(); }, 500);
  receiptTimer = setInterval(refresh, 1800);
  window.addEventListener('popstate', openRoute);
});

onUnmounted(() => {
  clearInterval(receiptTimer);
  clearInterval(clockTimer);
  connector.value?.close();
  window.removeEventListener('popstate', openRoute);
});
</script>

<template>
  <header class="masthead">
    <a class="wordmark" href="/" :aria-label="`${config?.brand || 'Top Up'} home`"><span class="brand-mark" aria-hidden="true">+</span>{{ config?.brand || 'Top Up' }}</a>
    <span class="currency" :title="config?.network">Lotus <strong>XPI</strong><small>Test funds only</small></span>
  </header>

  <main class="frame">
    <section v-if="!activePath" class="surface" aria-labelledby="checkout-title">
      <nav class="catalogs" aria-label="Top-up categories">
        <button v-for="item in categories" :key="item.id" type="button"
          :aria-pressed="category === item.id" :disabled="busy"
          @click="category = item.id">
          <span aria-hidden="true">{{ item.mark }}</span>{{ item.label }}
        </button>
      </nav>

      <div class="edition">
        <div class="intro">
          <h1 id="checkout-title">{{ current.title }}</h1>
          <p>{{ current.subtitle }}</p>
        </div>
        <form class="destination" @submit.prevent="findOffers">
          <div v-if="category === 'airtime'" class="field">
            <label for="phone">Number receiving the top-up</label>
            <input id="phone" v-model="phone" type="tel" autocomplete="tel" dir="ltr" required
              maxlength="40" list="recent-numbers" placeholder="+263 77 123 4567" :disabled="busy">
            <datalist id="recent-numbers"><option v-for="number in recents" :key="number">{{ number }}</option></datalist>
            <div class="remember">
              <label><input v-model="remember" type="checkbox" :disabled="busy"> Remember on this phone</label>
              <button v-if="recents.length" type="button" class="text-button" @click="clearRecent">Clear recent numbers</button>
            </div>
          </div>
          <template v-else>
            <div class="field">
              <label for="country">{{ category === 'giftcard' ? 'Where the gift card will be redeemed' : category === 'esim' ? 'Where you’ll use the eSIM' : 'Meter country' }}</label>
              <select id="country" v-model="country" required :disabled="busy">
                <option disabled value="">Choose a country</option>
                <option v-for="[id, label] in markets" :key="id" :value="id">{{ label }}</option>
              </select>
            </div>
            <div v-if="category === 'utility'" class="field">
              <label for="meter">Meter or account number</label>
              <input id="meter" v-model="meter" inputmode="numeric" maxlength="30" autocomplete="off"
                placeholder="Enter the prepaid meter number" dir="ltr" required :disabled="busy">
            </div>
          </template>
          <button class="button primary checkout-action" type="submit" :disabled="!config"
            :aria-disabled="busy" :data-pending="pending === 'lookup'">
            Find options <span class="action-mark" aria-hidden="true"><span>→</span></span>
          </button>
        </form>
        <p class="visually-hidden" role="status">{{ pending === 'lookup' ? 'Checking available options.' : pending === 'quote' ? 'Preparing your XPI quote.' : '' }}</p>

        <div v-if="error" class="message error" role="alert">{{ error }}</div>

        <section v-if="offers" class="options" aria-labelledby="choices-title">
          <h2 id="choices-title" ref="offersHeading" tabindex="-1">{{ offers.options.length ? (category === 'airtime' ? 'Choose a bundle' : 'Choose an option') : 'No prepaid options available' }}</h2>
          <p class="masked"><bdi>{{ displayDestination(offers.target) }}</bdi></p>
          <p v-if="!offers.options.length">Check the destination or choose another category.</p>
          <form v-else @submit.prevent="quote">
            <div v-if="carriers.length > 1" class="field">
              <label for="carrier">Mobile carrier</label>
              <select id="carrier" v-model="chosenCarrier" :disabled="busy" @change="offer = ''">
                <option v-for="carrier in carriers" :key="carrier">{{ carrier }}</option>
              </select>
            </div>
            <fieldset class="choices" aria-label="Available options" :disabled="busy">
              <label v-for="item in visibleOffers" :key="item.id" class="choice">
                <input v-model="offer" type="radio" name="offer" :value="item.id" required>
                <span><strong>{{ item.product }}</strong><small>{{ item.supplier }}{{ item.validity ? ` · ${item.validity}` : '' }}</small></span>
                <span v-if="category === 'esim' && item.coverage.length > 1" class="coverage">{{ item.coverage.map(displayDestination).join(', ') }}</span>
              </label>
            </fieldset>
            <div class="field refund">
              <label for="refund">Address for an XPI refund</label>
              <input id="refund" v-model="refund" autocomplete="off" autocapitalize="none" spellcheck="false"
                required :disabled="busy" maxlength="80" placeholder="Paste your Vase receive address" dir="ltr"
                aria-describedby="refund-help">
              <p id="refund-help">In Vase, open Receive and copy your address beginning with <bdi>{{ config?.address_hrp || 'rxpi' }}1</bdi>. We’ll use it if a refund is needed.</p>
            </div>
            <button class="button primary checkout-action" type="submit" :disabled="!offer"
              :aria-disabled="busy" :data-pending="pending === 'quote'">
              Get XPI quote <span class="action-mark" aria-hidden="true"><span>→</span></span>
            </button>
          </form>
        </section>
      </div>
    </section>

    <section v-else class="surface receipt" aria-labelledby="receipt-title">
      <div class="edition">
        <a class="back" href="/">← New top-up</a>
        <h1 v-if="receipt || error" id="receipt-title" ref="receiptHeading" tabindex="-1">{{ receipt?.product || 'Receipt' }}</h1>
        <div v-if="error" class="message error" role="alert">{{ error }}</div>
        <p v-if="!receipt && !error" id="receipt-title" role="status">Loading receipt…</p>
        <template v-if="receipt">
          <p class="masked">{{ receipt.supplier }} · <bdi>{{ displayDestination(receipt.target) }}</bdi></p>
          <div class="receipt-summary">
            <div><small>Order total</small><strong><bdi>{{ receipt.expected }} XPI</bdi></strong></div>
            <div><small>Confirmed</small><strong><bdi>{{ receipt.confirmed }} XPI</bdi></strong></div>
          </div>
          <p ref="receiptStatus" tabindex="-1" class="message receipt-status"
            :class="{ delivered: receipt.status === 'delivered' }" role="status" aria-live="polite">{{ statusText }}</p>

          <div v-if="receipt.refund_address" class="save">
            <button type="button" class="button secondary"
              @click="saveReceipt" :disabled="!config">Save receipt link</button>
            <p v-if="receipt.category !== 'airtime'" class="helper">
              Anyone with this link can see your code. Share it only with the person using it.
            </p>
          </div>
          <p v-else class="helper">Use the receipt link you saved before paying to see any codes or payment details.</p>

          <p class="copy-status" role="status" aria-live="polite">{{ copyStatus }}</p>
          <div v-if="links" ref="paymentPanel" class="payment">
            <p class="due">Pay <bdi>{{ payableAmount }} XPI</bdi> by {{ expiry }}.</p>
            <a class="button primary" :href="links.web" :target="config.vase_web_intents === false ? '_blank' : undefined"
              rel="noreferrer">{{ config.vase_web_intents === false ? 'Open Web Vase' : 'Pay in Web Vase' }} <span aria-hidden="true">↗</span></a>
            <p v-if="config.vase_web_intents === false" class="helper">Copy the address and exact amount below, then enter them in Web Vase’s Send screen.</p>
            <a v-if="config.address_hrp !== 'txpi'" class="button secondary" :href="links.native">Open Vase App <span aria-hidden="true">↗</span></a>
            <button type="button" class="button secondary" @click="copy(links.native, 'Payment URI copied.')">Copy Payment URI</button>
            <div class="copy-row">
              <button type="button" class="text-button" @click="copy(receipt.payment_address, 'Address copied.')">Copy Address</button>
              <button type="button" class="text-button" @click="copy(payableAmount, 'Exact amount copied.')">Copy Exact Amount</button>
              <button type="button" class="text-button" :aria-expanded="qrOpen" @click="qrOpen = !qrOpen">{{ qrOpen ? 'Hide QR code' : 'Show QR code' }}</button>
            </div>
            <div v-if="qrOpen" class="qr">
              <img v-if="qr" width="184" height="184" :src="qr" alt="QR code for this Lotus payment">
              <p v-else aria-live="polite">Preparing QR code…</p>
            </div>
            <details>
              <summary>Payment and refund addresses</summary>
              <dl class="literal-list">
                <dt>Payment address</dt><dd><bdi>{{ receipt.payment_address }}</bdi></dd>
                <dt>Refund address</dt><dd><bdi>{{ receipt.refund_address }}</bdi></dd>
                <dt>Payment URI</dt><dd><bdi>{{ links.native }}</bdi></dd>
              </dl>
            </details>
            <button v-if="connector" type="button" class="button secondary" @click="connectPayment">Pay with Lotus Connect</button>
            <p v-if="payableAmount !== receipt.remaining" class="helper">The remaining <bdi>{{ receipt.remaining }} XPI</bdi> is below Vase’s minimum. We’ll return the excess to your refund address.</p>
          </div>

          <section v-if="receipt.delivery?.kind === 'utility'" class="artifact" aria-labelledby="token-title">
            <h2 id="token-title">Prepaid meter token</h2>
            <code><bdi>{{ receipt.delivery.token }}</bdi></code>
            <button type="button" class="button secondary" @click="copy(receipt.delivery.token, 'Meter token copied.')">Copy meter token</button>
          </section>
          <section v-if="receipt.delivery?.kind === 'giftcard'" class="artifact" aria-labelledby="gift-title">
            <h2 id="gift-title">Gift card redemption code</h2>
            <code><bdi>{{ receipt.delivery.code }}</bdi></code>
            <button type="button" class="button secondary" @click="copy(receipt.delivery.code, 'Redemption code copied.')">Copy redemption code</button>
          </section>
          <section v-if="receipt.delivery?.kind === 'esim'" class="artifact" aria-labelledby="esim-title">
            <h2 id="esim-title">Install your eSIM</h2>
            <p>Enter the setup details on this phone, or scan the QR on another phone.</p>
            <dl class="literal-list">
              <dt>SM-DP+ address</dt><dd><bdi>{{ esimParts[1] }}</bdi></dd>
              <dt>Activation code</dt><dd><bdi>{{ esimParts[2] }}</bdi></dd>
            </dl>
            <div class="copy-row">
              <button type="button" class="text-button" @click="copy(esimParts[1], 'Server address copied.')">Copy server address</button>
              <button type="button" class="text-button" @click="copy(esimParts[2], 'Activation code copied.')">Copy activation code</button>
            </div>
            <div class="qr"><img v-if="esimQr" :src="esimQr" width="184" height="184" alt="eSIM activation QR code"></div>
          </section>
          <div v-if="receipt.status === 'delivered' && (receipt.refunded !== '0' || (receipt.pending_refund && receipt.pending_refund !== '0'))" class="refund-details">
            <p v-if="receipt.refunded !== '0'" class="helper">Excess returned: <bdi>{{ receipt.refunded }} XPI</bdi>.</p>
            <p v-if="(receipt.pending_refund && receipt.pending_refund !== '0')" class="helper" role="status">Excess refund in progress: <bdi>{{ receipt.pending_refund }} XPI</bdi>.</p>
          </div>
        </template>
      </div>
    </section>
  </main>
</template>
