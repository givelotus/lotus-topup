export default defineNuxtPlugin(() => {
  if ('serviceWorker' in navigator && globalThis.isSecureContext) {
    navigator.serviceWorker.register('/sw.js').catch(() => {});
  }
});
