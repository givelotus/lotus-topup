import assert from 'node:assert/strict';
import test from 'node:test';
import { atoms, capabilityFor, paymentLinks, paymentPath, remainingForWallet } from '../app/utils/payment.js';

const address = 'rxpi1p' + 'a'.repeat(60);
const path = '/r/' + 'a'.repeat(43);

test('canonical wallet links carry only exact decimal and status receipt URL', () => {
  const links = paymentLinks('http://localhost:4173', 'http://127.0.0.1:4181', path, address, '1.000001');
  const url = new URL(links.web);
  assert.equal(url.origin, 'http://127.0.0.1:4181');
  assert.equal(url.pathname, '/send');
  assert.equal(url.searchParams.get('return'), 'http://localhost:4173' + path);
  assert.equal(url.searchParams.get('amount'), '1.000001');
  assert.equal(url.searchParams.get('to'), address);
  assert.equal(links.native, `lotus:${address}?amount=1.000001`);
  for (const invalid of ['', '-1', '1e6', '0.0000001', '0', 'NaN']) {
    assert.throws(() => paymentLinks('http://localhost:4173', 'http://127.0.0.1:4181', path, address, invalid));
  }
  assert.equal(paymentPath(path + '?return=javascript:alert(1)'), null);
  assert.equal(paymentPath('//elsewhere.invalid/r/' + 'a'.repeat(43)), null);
});

test('amount comparison is exact and handles a sub-floor final partial', () => {
  assert.equal(atoms('4.000001'), 4_000_001n);
  assert.equal(atoms('00.1'), 0n);
  assert.equal(remainingForWallet('0.545999', '0.546'), '0.546');
  assert.equal(remainingForWallet('0.546001', '0.546'), '0.546001');
});

test('public testnet uses txpi and opens the hosted wallet without a checkout intent', () => {
  const testnet = address.replace(/^rxpi/, 'txpi');
  const makeLinks = (receiver, options) =>
    paymentLinks('http://localhost:4173', 'https://wallet.lotus.net', path, receiver, '1.000001', options);
  assert.deepEqual(makeLinks(testnet, { hrp: 'txpi', intent: false }), {
    web: 'https://wallet.lotus.net/live.html',
    native: `lotus:${testnet}?amount=1.000001`,
  });
  assert.throws(() => makeLinks(address, { hrp: 'txpi' }));
  assert.throws(() => makeLinks(testnet));
  assert.equal(new URL(makeLinks(testnet, { hrp: 'txpi' }).web).pathname, '/send');
});

test('connector appears only with positive current payment and confirmation capability', () => {
  const response = {
    protocol: 'lotus-connect/1', type: 'handshake-ack', fixtureOnly: false,
    explicitConfirmation: true, supportedChains: ['chain'], methods: ['wallet_fulfillIntent'],
  };
  assert.equal(capabilityFor(response, 'chain'), true);
  for (const changes of [
    { fixtureOnly: true }, { explicitConfirmation: false }, { methods: [] },
    { type: 'handshake-error' }, { supportedChains: ['other'] },
  ]) assert.equal(capabilityFor({ ...response, ...changes }, 'chain'), false);
});
