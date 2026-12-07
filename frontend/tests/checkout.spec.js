import { createHash, randomUUID } from 'node:crypto';
import { expect, test } from '@playwright/test';

const refund = 'rxpi1q80z6tf5zlwd794z4dpe28fehp3qdt2lg8q3jz3mzacmrqw20vseqh8ljwgym';
const chainKey = process.env.MOCK_CHAIN_KEY;
const sizes = [
  { width: 1440, height: 900 }, { width: 768, height: 900 },
  { width: 390, height: 844 }, { width: 320, height: 568 },
];
const catalogs = [
  { button: 'Airtime & data', product: '500 MB mobile data', phone: '+263 77 123 4567', kind: 'airtime' },
  { button: 'Utilities', product: '$5 prepaid electricity', country: 'KE', meter: '4825170931', kind: 'utility' },
  { button: 'Gift cards', product: '$10 Apple Gift Card', country: 'US', kind: 'giftcard' },
  { button: 'Travel eSIM', product: '1 GB travel data', country: 'JP', kind: 'esim' },
];

const marketLabels = {
  AF: 'Afghanistan',
  JP: 'Japan',
  KE: 'Kenya',
  PH: 'Philippines',
  GB: 'United Kingdom',
  US: 'United States',
  ZW: 'Zimbabwe',
};

async function selectCountry(page, code) {
  await page.getByRole('combobox', { name: /country|redeemed|use the eSIM/i }).click();
  await page.getByRole('option', { name: marketLabels[code] || code, exact: true }).click();
}

async function fillQuote(page, options) {
  await page.getByRole('button', { name: options.button, exact: true }).click();
  if (options.phone) await page.getByLabel('Number receiving the top-up').fill(options.phone);
  if (options.country) await selectCountry(page, options.country);
  if (options.meter) await page.getByLabel('Meter or account number').fill(options.meter);
  await page.getByRole('button', { name: 'Find options' }).click();
  await page.getByRole('radio', { name: new RegExp(options.product.replaceAll('$', '\\$')) }).check();
  await page.getByLabel('Address for an XPI refund').fill(refund);
  const order = page.waitForResponse((response) => response.url().endsWith('/api/orders'));
  await page.getByRole('button', { name: 'Get XPI quote' }).click();
  const response = await order;
  expect(response.ok()).toBeTruthy();
  const checkout = await response.json();
  await expect(page.getByRole('heading', { level: 1 })).toHaveText(options.product);
  return checkout;
}

async function trackReceiptLayout(page) {
  await page.setViewportSize({ width: 320, height: 568 });
  await page.addInitScript(() => {
    window.receiptShift = 0;
    new PerformanceObserver((items) => {
      for (const item of items.getEntries()) {
        if (!item.hadRecentInput) window.receiptShift += item.value;
      }
    }).observe({ type: 'layout-shift', buffered: true });
  });
}

async function positionInPaymentDetails(page) {
  await page.getByRole('button', { name: 'Show QR code' }).click();
  await expect(page.getByRole('img', { name: 'QR code for this Lotus payment' })).toBeVisible();
  await page.getByText('Payment and refund addresses', { exact: true }).click();
  await expect.poll(() => page.evaluate(() => window.scrollY)).toBeGreaterThan(0);
  // The browser excludes shifts close to input; observe asynchronous updates past that window.
  await page.waitForTimeout(650);
  return page.evaluate(() => window.receiptShift);
}

async function expectStableReceipt(page, baseline) {
  await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  expect((await page.evaluate(() => window.receiptShift)) - baseline).toBeLessThanOrEqual(0.02);
}

function atomic(value) {
  const [whole, fraction = ''] = value.split('.');
  return Number(whole) * 1_000_000 + Number(fraction.padEnd(6, '0'));
}

async function injection(request, address, amount, { confirmations = 2, canonical = true, txid } = {}) {
  const id = txid ?? createHash('sha256').update(randomUUID()).digest('hex');
  const response = await request.post('/api/mock/payments', {
    headers: { 'X-Mock-Chain-Key': chainKey },
    data: { address, txid: id, vout: 0, atoms: amount, confirmations, canonical },
  });
  expect(response.status()).toBe(204);
  return id;
}

for (const [index, tab] of catalogs.entries()) {
  test(`${tab.button} checkout, delivery, and receipt refresh`, async ({ page, request, browser }) => {
    if (!chainKey) throw new Error('Run with the mock Compose fixture and export MOCK_CHAIN_KEY.');
    await page.setViewportSize(sizes[index]);
    const flaws = [];
    page.on('pageerror', (error) => flaws.push(error.message));
    page.on('console', (message) => { if (message.type() === 'error') flaws.push(message.text()); });
    page.on('response', (response) => { if (response.status() >= 400) flaws.push(`HTTP ${response.status()}`); });
    await page.goto('/');
    const result = await fillQuote(page, tab);
    const a = page.getByRole('link', { name: /Pay in Web Vase/ });
    await expect(a).toBeVisible();
    const href = new URL(await a.getAttribute('href'));
    expect(href.pathname).toBe('/send');
    expect(href.searchParams.get('return')).toBe(new URL(result.return_path, page.url()).href);
    expect(href.searchParams.get('return')).not.toContain(result.receipt_path);
    const native = `lotus:${result.receipt.payment_address}?amount=${result.receipt.expected}`;
    await expect(page.getByRole('link', { name: /Open Vase App/ })).toHaveAttribute('href', native);
    await expect(page.getByRole('button', { name: 'Pay with Lotus Connect' })).toHaveCount(0);
    await page.getByRole('button', { name: 'Show QR code' }).click();
    await expect(page.getByRole('img', { name: 'QR code for this Lotus payment' })).toHaveAttribute('src', /^data:image\/png;base64,/);
    await page.getByRole('button', { name: 'Copy Payment URI' }).click();
    expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(native);
    await page.getByRole('button', { name: 'Copy Address' }).click();
    expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(result.receipt.payment_address);
    await page.getByRole('button', { name: 'Copy Exact Amount' }).click();
    expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(result.receipt.expected);
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBeTruthy();
    await injection(request, result.receipt.payment_address, atomic(result.receipt.expected));
    await expect(page.getByText('Zap. Delivered.')).toBeVisible();
    const heading = {
      airtime: null, utility: 'Prepaid meter token', giftcard: 'Gift card redemption code', esim: 'Install your eSIM',
    }[tab.kind];
    if (heading) await expect(page.getByRole('heading', { name: heading })).toBeVisible();
    const posted = await page.reload();
    expect(posted.headers()['cache-control']).toBe('no-store');
    expect(posted.headers()['referrer-policy']).toBe('no-referrer');
    await expect(page.getByText('Zap. Delivered.')).toBeVisible();
    if (heading) await expect(page.getByRole('heading', { name: heading })).toBeVisible();
    const privateBookmark = new URL(result.receipt_path, page.url()).href;
    await page.getByRole('button', { name: 'Save receipt link' }).click();
    expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(privateBookmark);
    expect(privateBookmark).not.toBe(href.searchParams.get('return'));
    const separate = await browser.newContext();
    try {
      const status = await separate.newPage();
      await status.goto(new URL(result.return_path, page.url()).href);
      await expect(status.getByText('Zap. Delivered.')).toBeVisible();
      await expect(status.getByRole('button', { name: 'Save receipt link' })).toHaveCount(0);
      if (heading) await expect(status.getByRole('heading', { name: heading })).toHaveCount(0);
    } finally {
      await separate.close();
    }
    expect(flaws).toEqual([]);
  });
}

test('partial payment, mempool confirmation and refund keep a stable 320 px receipt', async ({ page, request }) => {
  await trackReceiptLayout(page);
  await page.goto('/');
  const result = await fillQuote(page, { ...catalogs[0], phone: '+263 77 123 9999' });
  const baseline = await positionInPaymentDetails(page);
  const address = result.receipt.payment_address;
  const atoms = atomic(result.receipt.expected);
  await injection(request, address, 1_000_000);
  await expect(page.getByText(/Received 1 of/)).toBeVisible();
  await expect(page.getByRole('link', { name: /Open Vase App/ })).toHaveAttribute('href', `lotus:${address}?amount=${String((atoms - 1_000_000) / 1_000_000)}`);
  const txid = await injection(request, address, atoms - 1_000_000, { confirmations: 0 });
  await expect(page.getByText('Payment seen. Waiting for confirmation.')).toBeVisible();
  await injection(request, address, atoms - 1_000_000, { confirmations: 2, txid });
  await expect(page.getByText(`${result.receipt.expected} XPI refunded.`)).toBeVisible();
  await expectStableReceipt(page, baseline);
});

test('utility token delivery preserves the 320 px receipt layout with open payment details', async ({ page, request }) => {
  await trackReceiptLayout(page);
  await page.goto('/');
  const quote = await fillQuote(page, catalogs[1]);
  const baseline = await positionInPaymentDetails(page);
  const paid = atomic(quote.receipt.expected);
  const txid = await injection(request, quote.receipt.payment_address, paid, { confirmations: 0 });
  await expect(page.getByText('Payment seen. Waiting for confirmation.')).toBeVisible();
  await expectStableReceipt(page, baseline);
  await injection(request, quote.receipt.payment_address, paid, { txid });
  await expect(page.getByRole('heading', { name: 'Prepaid meter token' })).toBeVisible();
  await expectStableReceipt(page, baseline);
});

test('all four destination blocks apply at the server and reach an inline browser state', async ({ page, request }) => {
  await page.goto('/');
  for (const phone of ['+53 52861234', '+8501912345678', '+989121234567', '+963944123456']) {
    await page.getByLabel('Number receiving the top-up').fill(phone);
    await page.getByRole('button', { name: 'Find options' }).click();
    await expect(page.getByRole('alert')).toHaveText('This destination is unavailable.');
    const response = await request.post('/api/offers', { data: { category: 'airtime', phone } });
    expect(response.status()).toBe(422);
  }
  for (const category of ['utility', 'giftcard', 'esim']) {
    for (const country of ['CU', 'KP', 'IR', 'SY']) {
      const response = await request.post('/api/offers', { data: { category, country, meter: '3532219' } });
      expect(response.status()).toBe(422);
    }
  }
});

test('second eSIM receipt cannot display the first eSIM QR', async ({ page, request }) => {
  await page.goto('/');
  const tab = catalogs[3];
  const first = await fillQuote(page, tab);
  await injection(request, first.receipt.payment_address, atomic(first.receipt.expected));
  const qr = page.getByRole('img', { name: 'eSIM activation QR code' });
  await expect(qr).toBeVisible();
  const firstSrc = await qr.getAttribute('src');
  await page.goBack();
  await expect(page.getByRole('heading', { name: 'Travel eSIM' })).toBeVisible();
  await selectCountry(page, 'KE');
  const second = await fillQuote(page, { ...tab, country: 'KE' });
  await injection(request, second.receipt.payment_address, atomic(second.receipt.expected));
  await expect(qr).toBeVisible();
  await expect(qr).not.toHaveAttribute('src', firstSrc);
});

test('the checkout stays stable on a slow 320 px lookup and compresses the initial app', async ({ page, request }) => {
  await page.setViewportSize({ width: 320, height: 568 });
  await page.addInitScript(() => {
    window.checkoutShift = 0;
    new PerformanceObserver((items) => {
      for (const item of items.getEntries()) {
        if (!item.hadRecentInput) window.checkoutShift += item.value;
      }
    }).observe({ type: 'layout-shift', buffered: true });
  });
  const lookupReady = Promise.withResolvers();
  let lookupCount = 0;
  await page.route('**/api/offers', async (route) => {
    lookupCount += 1;
    await lookupReady.promise;
    await route.continue();
  });
  await page.goto('/');
  const module = await page.locator('script[type="module"]').getAttribute('src');
  const shell = await request.get(module, { headers: { 'Accept-Encoding': 'gzip' } });
  expect(shell.headers()['content-encoding']).toBe('gzip');
  await page.getByLabel('Number receiving the top-up').fill('+263771234567');
  const submit = page.getByRole('button', { name: 'Find options' });
  await submit.click();
  try {
    await expect(submit).toBeDisabled();
    await expect(submit).toHaveCSS('opacity', '1');
    await submit.evaluate((button) => button.form.requestSubmit());
  } finally {
    lookupReady.resolve();
  }
  const heading = page.getByRole('heading', { name: 'Choose a bundle' });
  await expect(heading).toBeInViewport();
  await expect(heading).toBeFocused();
  expect(lookupCount).toBe(1);
  expect(await page.evaluate(() => window.checkoutShift)).toBeLessThanOrEqual(0.02);
});

test('Afghanistan gift card checkout keeps both button labels steady during requests', async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 568 });
  await page.goto('/');
  await page.getByRole('button', { name: 'Gift cards', exact: true }).click();
  await selectCountry(page, 'AF');

  async function checkPending(path, selector, label, status) {
    const release = Promise.withResolvers();
    let requestCount = 0;
    await page.route(path, async (route) => {
      requestCount += 1;
      await release.promise;
      await route.continue();
    });
    const button = page.locator(selector);
    const response = page.waitForResponse(path);
    try {
      await button.click();
      await expect(button).toBeDisabled();
      await expect(button).toHaveAccessibleName(label);
      await expect(button).toHaveText(`${label} →`);
      await expect(button).toHaveCSS('opacity', '1');
      await expect(page.getByRole('status')).toHaveText(status);
      await button.evaluate((element) => element.form.requestSubmit());
    } finally {
      release.resolve();
    }
    expect((await response).ok()).toBeTruthy();
    expect(requestCount).toBe(1);
  }

  await checkPending('**/api/offers', '.destination button[type="submit"]', 'Find options', 'Checking available options.');
  await page.getByRole('radio', { name: /local retail voucher/ }).check();
  await page.getByLabel('Address for an XPI refund').fill(refund);
  await checkPending('**/api/orders', '.options button[type="submit"]', 'Get XPI quote', 'Preparing your XPI quote.');
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('$5 local retail voucher');
});

test('airtime clears hidden country and commits only a verified carrier correction', async ({ page, request }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Utilities', exact: true }).click();
  await selectCountry(page, 'KE');
  await page.getByRole('button', { name: 'Airtime & data', exact: true }).click();
  await page.getByLabel('Number receiving the top-up').fill('+263 77 123 7770');
  const lookup = page.waitForRequest((item) => item.url().endsWith('/api/offers'));
  await page.getByRole('button', { name: 'Find options' }).click();
  expect((await lookup).postDataJSON().country).toBeNull();
  const brand = page.getByRole('combobox', { name: 'Mobile carrier' });
  await expect(brand).toContainText('Econet');
  await brand.click();
  await expect(page.getByRole('option')).toHaveText(['Econet', 'NetOne']);
  await page.getByRole('option', { name: 'NetOne', exact: true }).click();
  await page.getByRole('radio', { name: /500 MB mobile data.*NetOne/ }).check();
  await page.getByLabel('Address for an XPI refund').fill(refund);
  await page.getByRole('button', { name: 'Get XPI quote' }).click();
  await expect(page.getByText(/NetOne.*ZW/)).toBeVisible();

  for (const [country, error] of [
    ['IR', 'This destination is unavailable.'],
    ['KE', 'The phone number does not match the selected country.'],
  ]) {
    const response = await request.post('/api/offers', {
      data: { category: 'airtime', phone: '+263771237770', country },
    });
    expect(response.status()).toBe(422);
    expect((await response.json()).error).toBe(error);
  }
});
