import { existsSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { defineNuxtConfig } from 'nuxt/config';

const distDir = fileURLToPath(new URL('./dist', import.meta.url));
const localLotusUi = fileURLToPath(new URL('../../lotus/web/lotus-ui', import.meta.url));
const lotusUiLayer: string | [string, { install: boolean }] = existsSync(localLotusUi)
  ? localLotusUi
  : ['github:givelotus/lotus/web/lotus-ui#5a463aa6541eba43e95e3873674d99f965fb11df', { install: false }];

export default defineNuxtConfig({
  extends: [lotusUiLayer],
  compatibilityDate: '2025-07-15',
  ssr: false,
  devtools: { enabled: false },
  experimental: {
    entryImportMap: false,
  },
  css: ['~/assets/css/main.css'],
  app: {
    buildAssetsDir: '/assets/',
    head: {
      htmlAttrs: { lang: 'en' },
      title: 'Top Up',
      meta: [
        { charset: 'utf-8' },
        { name: 'viewport', content: 'width=device-width, initial-scale=1' },
        { name: 'referrer', content: 'no-referrer' },
        { name: 'theme-color', content: '#f6f3f8' },
        {
          name: 'description',
          content:
            'Buy prepaid airtime, mobile data, utilities, gift cards and travel eSIMs with Lotus.',
        },
      ],
      link: [
        { rel: 'manifest', href: '/manifest.webmanifest' },
        { rel: 'icon', type: 'image/png', href: '/icon-192.png' },
      ],
    },
  },
  nitro: {
    output: {
      publicDir: distDir,
    },
    devProxy: {
      '/api': {
        target: 'http://127.0.0.1:4173/api',
        changeOrigin: true,
      },
    },
  },
  typescript: {
    strict: false,
  },
});
