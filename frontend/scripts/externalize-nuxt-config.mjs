import { createHash } from 'node:crypto';
import { readFileSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';

const distDir = resolve(import.meta.dirname, '..', 'dist');
const htmlFiles = ['index.html', '200.html', '404.html'];
const inlineScriptPattern = /<script>(window\.__NUXT__=[\s\S]*?)<\/script>/;

for (const file of htmlFiles) {
  const htmlPath = resolve(distDir, file);
  let html;
  try {
    html = readFileSync(htmlPath, 'utf8');
  } catch {
    continue;
  }
  const match = html.match(inlineScriptPattern);
  if (!match) continue;
  const scriptContent = match[1];
  const hash = createHash('sha256').update(scriptContent).digest('hex').slice(0, 10);
  const assetName = `nuxt-config.${hash}.js`;
  writeFileSync(resolve(distDir, 'assets', assetName), scriptContent, 'utf8');
  const updated = html.replace(
    inlineScriptPattern,
    `<script src="/assets/${assetName}"></script>`,
  );
  writeFileSync(htmlPath, updated, 'utf8');
}
