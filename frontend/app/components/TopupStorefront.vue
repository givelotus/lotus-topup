<script setup>
import { computed, nextTick, onMounted, onUnmounted, ref, shallowRef, watch } from 'vue';
import {
  atoms,
  detectConnector,
  newCheckoutKey,
  paymentLinks,
  paymentPath,
  remainingForWallet,
  sessionRead,
  sessionWrite,
  storedReceipt,
} from '~/utils/payment.js';

const route = useRoute();
const router = useRouter();

const categories = [
  { id: 'airtime', label: 'Airtime & data', title: 'Mobile top-up', subtitle: 'Add data or talk time to a prepaid number.', mark: '◔' },
  { id: 'utility', label: 'Utilities', title: 'Prepaid utilities', subtitle: 'Buy an electricity token for a prepaid meter.', mark: '⌁' },
  { id: 'giftcard', label: 'Gift cards', title: 'Digital gift cards', subtitle: 'Buy a code for someone to redeem.', mark: '◇' },
  { id: 'esim', label: 'Travel eSIM', title: 'Travel eSIM', subtitle: 'Get mobile data for an unlocked, eSIM-compatible phone.', mark: '◈' },
];

const markets = [
  { value: 'AF', label: 'Afghanistan' },
  { value: 'JP', label: 'Japan' },
  { value: 'KE', label: 'Kenya' },
  { value: 'PH', label: 'Philippines' },
  { value: 'GB', label: 'United Kingdom' },
  { value: 'US', label: 'United States' },
  { value: 'ZW', label: 'Zimbabwe' },
];

const regionNames = new Intl.DisplayNames(['en'], { type: 'region' });
function displayDestination(value) {
  return /^[A-Z]{2}$/.test(value) ? (regionNames.of(value) || value) : value;
}

const category = useState('topup:category', () => 'airtime');
const config = useState('topup:config', () => null);
const initialReceipt = useState('topup:initial-receipt', () => null);

const current = computed(() => categories.find((entry) => entry.id === category.value) || categories[0]);
const country = ref('');
const phone = ref('');
const meter = ref('');
const refund = ref('');
const remember = ref(false);
const recents = ref([]);
const offer = ref('');
const offers = ref(null);
const chosenCarrier = ref('');
const carriers = computed(() => (category.value === 'airtime' && offers.value
  ? [...new Set(offers.value.options.map((option) => option.supplier))]
  : []));
const carrierOptions = computed(() => carriers.value.map((carrier) => ({ value: carrier, label: carrier })));
const visibleOffers = computed(() => (offers.value?.options || [])
  .filter((option) => !chosenCarrier.value || option.supplier === chosenCarrier.value));

const receipt = ref(null);
const activePath = ref(null);
const returnPath = ref(null);
const pending = ref(null);
const busy = computed(() => pending.value !== null);
const error = ref('');
const copyStatus = ref('');
const toastOpen = ref(false);
const toastTitle = ref('');
const offersHeading = ref(null);
const receiptHeading = ref(null);
const receiptStatus = ref(null);
const paymentPanel = ref(null);
const connector = shallowRef(null);
const qr = ref('');
const esimQr = ref('');
const qrOpen = ref(false);
const qrDialogOpen = ref(false);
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
const payableAmount = computed(() => (paying.value
  ? remainingForWallet(receipt.value.remaining, config.value.minimum_payment)
  : ''));
const links = computed(() => (paying.value ? paymentLinks(
  config.value.public_origin,
  config.value.vase_url,
  returnPath.value,
  receipt.value.payment_address,
  payableAmount.value,
  { hrp: config.value.address_hrp, intent: config.value.vase_web_intents },
) : null));
const expiry = computed(() => receipt.value && new Intl.DateTimeFormat(undefined, { timeStyle: 'short' })
  .format(new Date(receipt.value.expires_at)));
const esimParts = computed(() => (receipt.value?.delivery?.kind === 'esim'
  ? receipt.value.delivery.lpa.split('$')
  : []));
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

const addressAccordionItems = [
  { value: 'addresses', title: 'Payment and refund addresses' },
];

const footerColumns = computed(() => [
  {
    title: 'Storefront',
    links: [
      { label: 'New top-up', href: '/' },
      { label: 'Web Vase', href: config.value?.vase_url || 'https://vase.lotus.net', external: true },
    ],
  },
  {
    title: 'Lotus',
    links: [
      { label: 'lotus.net', href: 'https://lotus.net', external: true },
      { label: 'Explorer', href: 'https://explorer.givelotus.org', external: true },
    ],
  },
]);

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
watch(chosenCarrier, () => {
  offer.value = '';
});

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
  if (category.value !== 'airtime' && !country.value) {
    error.value = 'Choose a country to find options.';
    return;
  }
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
    initialReceipt.value = {
      path: result.receipt_path,
      returnPath: result.return_path,
      receipt: result.receipt,
    };
    await router.push(result.receipt_path);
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
    if (lpa) {
      displayQr(lpa).then((value) => {
        if (serial === esimQrSerial && path === activePath.value && receipt.value?.delivery?.lpa === lpa) {
          esimQr.value = value;
        }
      }).catch(() => {});
    }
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

async function openRoute(pathname) {
  const path = paymentPath(pathname);
  receipt.value = null;
  esimQrSerial += 1;
  esimQr.value = '';
  esimQrSource = null;
  copyStatus.value = '';
  qrOpen.value = false;
  qrDialogOpen.value = false;
  error.value = '';
  if (!path) {
    activePath.value = null;
    returnPath.value = null;
    return;
  }
  const resolved = storedReceipt(path) || path;
  activePath.value = resolved;
  if (resolved !== path) {
    await router.replace(resolved);
    return;
  }
  returnPath.value = paymentPath(sessionRead(`return:${activePath.value}`));
  if (initialReceipt.value && initialReceipt.value.path === resolved) {
    const handoff = initialReceipt.value;
    initialReceipt.value = null;
    returnPath.value = handoff.returnPath;
    setReceipt(handoff.receipt);
    await nextTick();
    receiptHeading.value?.focus();
    if (!connector.value && config.value?.caip2) {
      connector.value = await detectConnector(config.value.caip2);
    }
    return;
  }
  await refresh();
}

function notifyCopied(message) {
  copyStatus.value = '';
  toastTitle.value = message;
  toastOpen.value = false;
  nextTick(() => {
    toastOpen.value = true;
  });
}

async function copy(value, success) {
  try {
    await navigator.clipboard.writeText(value);
    notifyCopied(success);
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
  qrDialogOpen.value = false;
  const focused = paymentPanel.value.contains(document.activeElement);
  if (focused || window.scrollY > 0) window.scrollTo({ top: 0, behavior: 'instant' });
  if (focused) nextTick(() => receiptStatus.value?.focus({ preventScroll: true }));
}, { flush: 'pre' });

watch(() => ((qrOpen.value || qrDialogOpen.value) ? links.value?.native : null), async (paymentUri) => {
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

watch(() => route.path, (nextPath) => {
  openRoute(nextPath);
});

function connectPayment() {
  const port = connector.value;
  if (!port || !paying.value || !navigator.userActivation?.isActive) return;
  port.postMessage({
    protocol: 'lotus-connect/1',
    method: 'wallet_fulfillIntent',
    id: crypto.randomUUID(),
    caip2: config.value.caip2,
    broadcast: true,
    intent: { kind: 'lotus-payment', recipient: receipt.value.payment_address, amount: payableAmount.value },
  });
  port.close();
  connector.value = null;
  notifyCopied('Review and confirm the payment in Vase.');
}

onMounted(async () => {
  recents.value = tolerantStorage('top-up-numbers', []);
  if (!Array.isArray(recents.value)) recents.value = [];
  const suggested = new URLSearchParams(location.hash.slice(1)).get('phone');
  if (suggested && /^\+[0-9 ()-]{5,35}$/.test(suggested) && location.pathname === '/') {
    phone.value = suggested;
    history.replaceState({}, '', '/');
  }
  await openRoute(route.path);
  if (!config.value) {
    try {
      config.value = await request('/api/config');
      document.title = config.value.brand;
    } catch (problem) {
      if (!error.value) error.value = problem.message;
    }
  } else {
    document.title = config.value.brand;
  }
  clockTimer = setInterval(() => { tick.value = Date.now(); }, 500);
  receiptTimer = setInterval(refresh, 1800);
});

onUnmounted(() => {
  clearInterval(receiptTimer);
  clearInterval(clockTimer);
  connector.value?.close();
});
</script>

<template>
  <div class="topup-shell">
    <LotusHeader :brand="config?.brand || 'Top Up'" brand-href="/">
      <template #brand>
        <NuxtLink class="topup-wordmark" to="/" :aria-label="`${config?.brand || 'Top Up'} home`">
          <span class="topup-brand-mark" aria-hidden="true">+</span>
          <span>{{ config?.brand || 'Top Up' }}</span>
        </NuxtLink>
      </template>

      <template #actions>
        <div class="topup-header-meta" :title="config?.network">
          <LotusBadge variant="accent" dot>Lotus XPI</LotusBadge>
          <LotusBadge variant="neutral" size="sm">Test funds only</LotusBadge>
        </div>
      </template>
    </LotusHeader>

    <main class="topup-frame">
      <LotusCard v-if="!activePath" variant="elevated" padding="none" class="topup-surface" aria-labelledby="checkout-title">
        <nav class="topup-catalogs" aria-label="Top-up categories">
          <button
            v-for="item in categories"
            :key="item.id"
            type="button"
            :aria-pressed="category === item.id"
            :disabled="busy"
            @click="category = item.id"
          >
            <span aria-hidden="true">{{ item.mark }}</span>{{ item.label }}
          </button>
        </nav>

        <div class="topup-edition">
          <div class="topup-intro">
            <h1 id="checkout-title">{{ current.title }}</h1>
            <p>{{ current.subtitle }}</p>
          </div>

          <form class="topup-destination" @submit.prevent="findOffers">
            <div v-if="category === 'airtime'" class="topup-field">
              <label for="phone">Number receiving the top-up</label>
              <input
                id="phone"
                v-model="phone"
                type="tel"
                autocomplete="tel"
                dir="ltr"
                required
                maxlength="40"
                list="recent-numbers"
                placeholder="+263 77 123 4567"
                :disabled="busy"
              >
              <datalist id="recent-numbers">
                <option v-for="number in recents" :key="number">{{ number }}</option>
              </datalist>
              <div class="topup-remember">
                <LotusSwitch
                  v-model="remember"
                  label="Remember on this phone"
                  :disabled="busy"
                />
                <button v-if="recents.length" type="button" class="topup-text-button" @click="clearRecent">
                  Clear recent numbers
                </button>
              </div>
            </div>

            <template v-else>
              <div class="topup-field">
                <span id="country-label" class="topup-field-label">
                  {{ category === 'giftcard' ? 'Where the gift card will be redeemed' : category === 'esim' ? 'Where you’ll use the eSIM' : 'Meter country' }}
                </span>
                <LotusSelect
                  id="country"
                  v-model="country"
                  :options="markets"
                  placeholder="Choose a country"
                  :disabled="busy"
                  :aria-label="category === 'giftcard' ? 'Where the gift card will be redeemed' : category === 'esim' ? 'Where you’ll use the eSIM' : 'Meter country'"
                />
              </div>

              <div v-if="category === 'utility'" class="topup-field">
                <label for="meter">Meter or account number</label>
                <input
                  id="meter"
                  v-model="meter"
                  inputmode="numeric"
                  maxlength="30"
                  autocomplete="off"
                  placeholder="Enter the prepaid meter number"
                  dir="ltr"
                  required
                  :disabled="busy"
                >
              </div>
            </template>

            <LotusButton
              type="submit"
              variant="primary"
              size="lg"
              block
              class="topup-cta"
              :loading="pending === 'lookup'"
              :disabled="busy || !config"
            >
              <span>Find options</span>
              <span aria-hidden="true">→</span>
            </LotusButton>
          </form>
          <p class="lotus-sr-only" role="status">
            {{ pending === 'lookup' ? 'Checking available options.' : pending === 'quote' ? 'Preparing your XPI quote.' : '' }}
          </p>

          <div v-if="error" class="topup-message error" role="alert">{{ error }}</div>

          <section v-if="offers" class="topup-options" aria-labelledby="choices-title">
            <h2 id="choices-title" ref="offersHeading" tabindex="-1">
              {{ offers.options.length ? (category === 'airtime' ? 'Choose a bundle' : 'Choose an option') : 'No prepaid options available' }}
            </h2>
            <p class="topup-masked"><bdi>{{ displayDestination(offers.target) }}</bdi></p>
            <p v-if="!offers.options.length">Check the destination or choose another category.</p>
            <form v-else @submit.prevent="quote">
              <div v-if="carriers.length > 1" class="topup-field">
                <span class="topup-field-label">Mobile carrier</span>
                <LotusSelect
                  id="carrier"
                  v-model="chosenCarrier"
                  :options="carrierOptions"
                  aria-label="Mobile carrier"
                  :disabled="busy"
                />
              </div>

              <fieldset class="topup-choices" aria-label="Available options" :disabled="busy">
                <label v-for="item in visibleOffers" :key="item.id" class="topup-choice">
                  <input v-model="offer" type="radio" name="offer" :value="item.id" required>
                  <span>
                    <strong>{{ item.product }}</strong>
                    <small>{{ item.supplier }}{{ item.validity ? ` · ${item.validity}` : '' }}</small>
                  </span>
                  <span v-if="category === 'esim' && item.coverage.length > 1" class="topup-coverage">
                    {{ item.coverage.map(displayDestination).join(', ') }}
                  </span>
                </label>
              </fieldset>

              <div class="topup-field topup-refund">
                <label for="refund">Address for an XPI refund</label>
                <input
                  id="refund"
                  v-model="refund"
                  autocomplete="off"
                  autocapitalize="none"
                  spellcheck="false"
                  required
                  :disabled="busy"
                  maxlength="80"
                  placeholder="Paste your Vase receive address"
                  dir="ltr"
                  aria-describedby="refund-help"
                >
                <p id="refund-help">
                  In Vase, open Receive and copy your address beginning with <bdi>{{ config?.address_hrp || 'rxpi' }}1</bdi>. We’ll use it if a refund is needed.
                </p>
              </div>

              <LotusButton
                type="submit"
                variant="primary"
                size="lg"
                block
                class="topup-cta"
                :loading="pending === 'quote'"
                :disabled="busy || !offer"
              >
                <span>Get XPI quote</span>
                <span aria-hidden="true">→</span>
              </LotusButton>
            </form>
          </section>
        </div>
      </LotusCard>

      <LotusCard v-else variant="elevated" padding="none" class="topup-surface topup-receipt" aria-labelledby="receipt-title">
        <div class="topup-edition">
          <NuxtLink class="topup-back" to="/">← New top-up</NuxtLink>
          <h1 v-if="receipt || error" id="receipt-title" ref="receiptHeading" tabindex="-1">
            {{ receipt?.product || 'Receipt' }}
          </h1>
          <div v-if="error" class="topup-message error" role="alert">{{ error }}</div>
          <p v-if="!receipt && !error" id="receipt-title" role="status">Loading receipt…</p>

          <template v-if="receipt">
            <p class="topup-masked">{{ receipt.supplier }} · <bdi>{{ displayDestination(receipt.target) }}</bdi></p>

            <div class="topup-receipt-summary">
              <div>
                <small>Order total</small>
                <strong><LotusAmount :xpi="receipt.expected" :max-decimals="6" /></strong>
              </div>
              <div>
                <small>Confirmed</small>
                <strong><LotusAmount :xpi="receipt.confirmed" :max-decimals="6" /></strong>
              </div>
            </div>

            <p
              ref="receiptStatus"
              tabindex="-1"
              class="topup-message topup-receipt-status"
              :class="{ delivered: receipt.status === 'delivered' }"
              role="status"
              aria-live="polite"
            >
              {{ statusText }}
            </p>

            <div v-if="receipt.refund_address" class="topup-save">
              <LotusButton
                type="button"
                variant="secondary"
                size="md"
                block
                :disabled="!config"
                @click="saveReceipt"
              >
                Save receipt link
              </LotusButton>
              <p v-if="receipt.category !== 'airtime'" class="topup-helper">
                Anyone with this link can see your code. Share it only with the person using it.
              </p>
            </div>
            <p v-else class="topup-helper">
              Use the receipt link you saved before paying to see any codes or payment details.
            </p>

            <p v-if="copyStatus" class="topup-copy-status" role="status" aria-live="polite">{{ copyStatus }}</p>

            <div v-if="links" ref="paymentPanel" class="topup-payment">
              <p class="topup-due">
                Pay <LotusAmount :xpi="payableAmount" :max-decimals="6" /> by {{ expiry }}.
              </p>

              <LotusButton
                :href="links.web"
                :target="config.vase_web_intents === false ? '_blank' : undefined"
                rel="noreferrer"
                variant="primary"
                size="lg"
                block
                class="topup-cta"
              >
                <span>{{ config.vase_web_intents === false ? 'Open Web Vase' : 'Pay in Web Vase' }}</span>
                <span aria-hidden="true">↗</span>
              </LotusButton>

              <p v-if="config.vase_web_intents === false" class="topup-helper">
                Copy the address and exact amount below, then enter them in Web Vase’s Send screen.
              </p>

              <LotusButton
                v-if="config.vase_native_intents"
                :href="links.native"
                variant="secondary"
                size="md"
                block
                class="topup-cta"
              >
                <span>Open Vase App</span>
                <span aria-hidden="true">↗</span>
              </LotusButton>

              <LotusButton
                type="button"
                variant="secondary"
                size="md"
                block
                @click="copy(links.native, 'Payment URI copied.')"
              >
                Copy Payment URI
              </LotusButton>

              <div class="topup-copy-row">
                <button type="button" class="topup-text-button" @click="copy(receipt.payment_address, 'Address copied.')">
                  Copy Address
                </button>
                <button type="button" class="topup-text-button" @click="copy(payableAmount, 'Exact amount copied.')">
                  Copy Exact Amount
                </button>
                <button type="button" class="topup-text-button" :aria-expanded="qrOpen" @click="qrOpen = !qrOpen">
                  {{ qrOpen ? 'Hide QR code' : 'Show QR code' }}
                </button>
                <button type="button" class="topup-text-button" @click="qrDialogOpen = true">
                  Expand QR
                </button>
              </div>

              <div v-if="qrOpen" class="topup-qr">
                <img v-if="qr" width="184" height="184" :src="qr" alt="QR code for this Lotus payment">
                <p v-else aria-live="polite">Preparing QR code…</p>
              </div>

              <LotusDialog
                v-model:open="qrDialogOpen"
                title="Scan Lotus payment QR"
                description="Scan with Vase or any Lotus-compatible wallet to pay the exact quoted XPI amount."
                size="sm"
              >
                <div class="topup-dialog-qr">
                  <img v-if="qr" width="240" height="240" :src="qr" alt="Enlarged QR code for this Lotus payment">
                  <p v-else aria-live="polite">Preparing QR code…</p>
                  <LotusAmount :xpi="payableAmount" :max-decimals="6" />
                  <LotusAddress
                    :address="receipt.payment_address"
                    :amount-xpi="payableAmount"
                    :truncate="true"
                    @copied="notifyCopied('Address copied.')"
                  />
                </div>
              </LotusDialog>

              <LotusAccordion :items="addressAccordionItems" type="single" collapsible>
                <template #item-addresses>
                  <div class="topup-address-list">
                    <div class="topup-address-row">
                      <span class="topup-address-row-label">Payment address</span>
                      <LotusAddress
                        :address="receipt.payment_address"
                        :amount-xpi="payableAmount"
                        :truncate="false"
                        @copied="notifyCopied('Address copied.')"
                      />
                    </div>
                    <div v-if="receipt.refund_address" class="topup-address-row">
                      <span class="topup-address-row-label">Refund address</span>
                      <LotusAddress
                        :address="receipt.refund_address"
                        :deep-link="false"
                        :truncate="false"
                        @copied="notifyCopied('Refund address copied.')"
                      />
                    </div>
                    <LotusCopyField
                      label="Payment URI"
                      :value="links.native"
                      copy-label="Copy URI"
                      @copied="notifyCopied('Payment URI copied.')"
                    />
                  </div>
                </template>
              </LotusAccordion>

              <LotusButton
                v-if="connector"
                type="button"
                variant="outline"
                size="md"
                block
                @click="connectPayment"
              >
                Pay with Lotus Connect
              </LotusButton>

              <p v-if="payableAmount !== receipt.remaining" class="topup-helper">
                The remaining <LotusAmount :xpi="receipt.remaining" :max-decimals="6" /> is below Vase’s minimum. We’ll return the excess to your refund address.
              </p>
            </div>

            <section v-if="receipt.delivery?.kind === 'utility'" class="topup-artifact" aria-labelledby="token-title">
              <h2 id="token-title">Prepaid meter token</h2>
              <LotusCopyField
                :value="receipt.delivery.token"
                copy-label="Copy meter token"
                @copied="notifyCopied('Meter token copied.')"
              />
            </section>

            <section v-if="receipt.delivery?.kind === 'giftcard'" class="topup-artifact" aria-labelledby="gift-title">
              <h2 id="gift-title">Gift card redemption code</h2>
              <LotusCopyField
                :value="receipt.delivery.code"
                copy-label="Copy redemption code"
                @copied="notifyCopied('Redemption code copied.')"
              />
            </section>

            <section v-if="receipt.delivery?.kind === 'esim'" class="topup-artifact" aria-labelledby="esim-title">
              <h2 id="esim-title">Install your eSIM</h2>
              <p>Enter the setup details on this phone, or scan the QR on another phone.</p>
              <LotusCopyField
                v-if="esimParts[1]"
                label="SM-DP+ address"
                :value="esimParts[1]"
                copy-label="Copy server address"
                @copied="notifyCopied('Server address copied.')"
              />
              <LotusCopyField
                v-if="esimParts[2]"
                label="Activation code"
                :value="esimParts[2]"
                copy-label="Copy activation code"
                @copied="notifyCopied('Activation code copied.')"
              />
              <div class="topup-qr">
                <img v-if="esimQr" :src="esimQr" width="184" height="184" alt="eSIM activation QR code">
              </div>
            </section>

            <div
              v-if="receipt.status === 'delivered' && (receipt.refunded !== '0' || (receipt.pending_refund && receipt.pending_refund !== '0'))"
              class="topup-refund-details"
            >
              <p v-if="receipt.refunded !== '0'" class="topup-helper">
                Excess returned: <LotusAmount :xpi="receipt.refunded" :max-decimals="6" />.
              </p>
              <p v-if="receipt.pending_refund && receipt.pending_refund !== '0'" class="topup-helper" role="status">
                Excess refund in progress: <LotusAmount :xpi="receipt.pending_refund" :max-decimals="6" />.
              </p>
            </div>
          </template>
        </div>
      </LotusCard>
    </main>

    <LotusFooter
      :brand="config?.brand || 'Top Up'"
      tagline="Account-free prepaid airtime, mobile data, utilities, gift cards, and travel eSIMs settled in Lotus (XPI)."
      :columns="footerColumns"
      copyright="Powered by Lotus (XPI)"
    />

    <LotusToast
      v-model:open="toastOpen"
      :title="toastTitle"
      variant="success"
      :duration="2500"
    />
  </div>
</template>
