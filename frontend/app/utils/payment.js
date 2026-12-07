const tokenPath = /^\/r\/[A-Za-z0-9_-]{43}$/;
const paymentAddress = /^(?:rxpi|txpi)1[qpzry9x8gf2tvdw0s3jn54khce6mua7l]{61}$/;
const decimalPattern = /^(?:0|[1-9][0-9]{0,12})(?:\.[0-9]{1,6})?$/;
const units = 1_000_000n;
const maxPayment = 1n << 62n;

export function paymentPath(path) {
  return typeof path === 'string' && tokenPath.test(path) ? path : null;
}

export function atoms(amount) {
  if (typeof amount !== 'string' || !decimalPattern.test(amount)) return 0n;
  const [whole, fraction = ''] = amount.split('.');
  return BigInt(whole) * units + BigInt(fraction.padEnd(6, '0'));
}

export function paymentLinks(origin, vase, path, address, amount, { hrp = 'rxpi', intent = true } = {}) {
  const exact = atoms(amount);
  if (!paymentPath(path) || !paymentAddress.test(address) || !address.startsWith(`${hrp}1`)
    || exact <= 0n || exact > maxPayment) {
    throw new Error('Invalid payment link.');
  }
  const payment = new URL(intent ? '/send' : '/live.html', vase);
  if (intent) {
    const status = new URL(path, origin).href;
    payment.search = new URLSearchParams({ to: address, amount, return: status }).toString();
  }
  return { web: payment.href, native: `lotus:${address}?amount=${amount}` };
}

export function newCheckoutKey() {
  const bytes = crypto.getRandomValues(new Uint8Array(32));
  return btoa(String.fromCharCode(...bytes)).replaceAll('+', '-').replaceAll('/', '_').replaceAll('=', '');
}

export function remainingForWallet(remaining, floor) {
  return atoms(remaining) < atoms(floor) ? floor : remaining;
}

export function sessionRead(key) {
  try { return sessionStorage.getItem(key); } catch { return null; }
}

export function sessionWrite(key, value) {
  try { sessionStorage.setItem(key, value); } catch { /* Direct receipt remains available. */ }
}

export function storedReceipt(path) {
  const safePath = paymentPath(path);
  return safePath && paymentPath(sessionRead(`status:${safePath}`));
}

export function capabilityFor(response, caip2) {
  return response?.protocol === 'lotus-connect/1' && response.type === 'handshake-ack'
    && response.fixtureOnly === false && response.explicitConfirmation === true
    && response.supportedChains?.length === 1 && response.supportedChains[0] === caip2
    && response.methods?.includes('wallet_fulfillIntent') === true;
}

export function detectConnector(caip2) {
  return new Promise((resolve) => {
    if (!globalThis.MessageChannel) { resolve(null); return; }
    const channel = new MessageChannel();
    let timer;
    const finish = (result) => {
      clearTimeout(timer);
      channel.port1.onmessage = null;
      if (result === null) channel.port1.close();
      resolve(result);
    };
    channel.port1.onmessage = ({ data }) => {
      finish(capabilityFor(data, caip2) ? channel.port1 : null);
    };
    timer = setTimeout(() => finish(null), 600);
    window.postMessage({ protocol: 'lotus-connect/1', type: 'handshake-init', requestedChains: [caip2] },
      location.origin, [channel.port2]);
  });
}
