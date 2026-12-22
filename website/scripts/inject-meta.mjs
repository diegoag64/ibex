#!/usr/bin/env bun
// Both the animated landing page and Exact3 output use the metadata below.
import { mkdirSync, copyFileSync, existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';

const ROOT = resolve(import.meta.dir, '..');
const DIST = join(ROOT, 'dist');
const SITE_URL = 'https://ibex.expo.dev';
const TITLE = 'Ibex — The fastest JIT-less TypeScript VM, made for pairing with Rust';
const DESCRIPTION =
  'Ibex is an open source, embeddable, JIT-less TypeScript and JavaScript VM written in Rust by Expo — #1 JIT-less VM on v8-v7 with zero-copy Rust ↔ TS data sharing.';
const OG_IMAGE_URL = `${SITE_URL}/og-image.png`;

const read = (file) => readFileSync(join(ROOT, file), 'utf8');
const escape = Bun.escapeHTML;

function benchmarkMarkup(assets) {
  const metrics = JSON.parse(read('boundary-benchmarks.json'));
  const icons = { 'v8-jitless': 'nodejs', node: 'nodejs', 'jsc-jitless': 'jsc', quickjs: 'javascript' };
  function row({ id, name, label, barPath, isIbex }, chart, index) {
    const icon = isIbex ? 'ibex-head' : (icons[id] ?? id);
    assets.add(icon + '.svg');
    const image = `<img class="engine-icon" src="assets/${escape(icon)}.svg" alt="">`;
    if (chart === 'jit') {
      return `<div class="jit-engine">${image}<div>${escape(name)}</div><strong>${escape(label)}</strong></div>`;
    }
    return `<div style="--row-delay:${index * 75}ms" data-testid="${chart}-row-${escape(id)}" class="${chart === 'v8' ? 'v8-row' : 'boundary-row'} ${isIbex ? 'boundary-ibex' : ''}">
      <div class="engine-name">${image}<span>${escape(name)}</span></div>
      <svg aria-hidden="true" viewBox="0 0 1000 12" preserveAspectRatio="none" class="score-bar">
        <path d="M0 0H1000V12H0Z" fill="var(--track)"/>
        <path d="${escape(barPath)}" fill="var(--${isIbex ? 'green' : 'bar'})"/>
      </svg><span class="score">${escape(label)}</span></div>`;
  }
  const rows = (metric) => metric.rows.map((r, i) => row(r, 'boundary', i)).join('');
  return {
    v8: JSON.parse(read('v8-v7-jitless.json'))
      .map((r, i) => row(r, 'v8', i))
      .join(''),
    jit: JSON.parse(read('v8-v7-jit.json'))
      .map((r) => row(r, 'jit'))
      .join(''),
    tabs: metrics
      .map(
        ({ key, title }, i) =>
          `<button type="button" class="metric-tab" role="tab" id="btab-${escape(key)}" data-testid="btab-${escape(key)}" aria-selected="${i === 0}" tabindex="${i ? -1 : 0}" aria-controls="boundary-results">${escape(title)}</button>`,
      )
      .join(''),
    panel: `<div id="boundary-results" data-testid="boundary-results" class="boundary-results" role="tabpanel" tabindex="0" aria-labelledby="btab-${escape(metrics[0].key)}">
      ${metrics.map((m, i) => `<div data-tab="btab-${escape(m.key)}" data-detail="${escape(m.detail)}" ${i ? 'hidden' : ''}>${rows(m)}</div>`).join('')}
    </div>`,
    detail: escape(metrics[0].detail),
  };
}
function renderContract(parts) {
  // Match literal content in Contract order. Dynamic chart fields come from JSON above.
  const contract = read('app.contract').split(/^[ \t]*head\(/m)[1];
  if (!contract) throw new Error('Missing head() in app.contract');
  const fields = [
    ...contract.matchAll(
      /\b(?:(text|h2|h3)\(\s*|(href|title|description)=)("(?:[^"\\]|\\.)+")(, markup="markdown")?/g,
    ),
  ];
  const html = read('landing/index.html').replace(/{{(\w+)}}/g, (_, key) => {
    if (Object.hasOwn(parts, key)) return parts[key];
    const [, tag, attr, raw, markdown] = fields.shift() ?? [];
    const kind = markdown ? 'markdown' : (tag ?? attr);
    if (kind !== key)
      throw new Error(`Expected {{${kind}}} for ${raw}, found {{${key}}} in landing/index.html`);
    const value = JSON.parse(raw);
    if (!markdown) return escape(value);
    return Bun.markdown
      .html(value, { noHtml: true })
      .trim()
      .replace(/^<p>|<\/p>$/g, '')
      .replaceAll('<a href=', '<a target="_blank" rel="external noopener" href=');
  });
  if (fields.length) throw new Error('Missing landing slots for ' + fields[0][0]);
  return html;
}
function buildLanding() {
  const assets = new Set(['ATTRIBUTION.txt', 'EXPO-ICONS-LICENSE.txt']);
  const html = renderContract({
    hero: read('landing/hero.svg'),
    footer: read('landing/footer.svg'),
    ...benchmarkMarkup(assets),
  });
  mkdirSync(join(DIST, 'assets'), { recursive: true });
  for (const file of assets) copyFileSync(join(ROOT, 'assets', file), join(DIST, 'assets', file));
  for (const file of ['app.js', 'style.css'])
    copyFileSync(join(ROOT, 'landing', file), join(DIST, file));
  writeFileSync(join(DIST, 'index.html'), html);
  writeFileSync(join(DIST, '404.html'), html.replace('<head>', '<head><base href="/">'));
}

if (process.argv.includes('--landing')) buildLanding();

if (!existsSync(join(DIST, 'index.html'))) {
  throw new Error(`Missing ${join(DIST, 'index.html')}; run exact --static-web build first`);
}

copyFileSync(join(ROOT, 'assets', 'og-image.png'), join(DIST, 'og-image.png'));
const head = readFileSync(join(ROOT, 'assets', 'ibex-head.svg'), 'utf8');
writeFileSync(join(DIST, 'favicon.svg'), head);
writeFileSync(
  join(DIST, 'favicon-dark.svg'),
  head.replace(/"(black|white)"/g, (_, color) => (color === 'black' ? '"white"' : '"black"')),
);
for (const file of ['robots.txt', 'sitemap.xml', 'llms.txt']) {
  copyFileSync(join(ROOT, 'static', file), join(DIST, file));
}

const softwareJsonLd = {
  '@context': 'https://schema.org',
  '@type': 'SoftwareSourceCode',
  name: 'Ibex',
  alternateName: 'Ibex by Expo',
  url: `${SITE_URL}/`,
  image: OG_IMAGE_URL,
  description: DESCRIPTION,
  codeRepository: 'https://github.com/expo/ibex',
  sameAs: ['https://github.com/expo/ibex'],
  license: 'https://opensource.org/licenses/MIT',
  softwareVersion: '0.1.1',
  programmingLanguage: ['Rust', 'TypeScript', 'JavaScript', 'C'],
  runtimePlatform: ['iOS', 'Android', 'macOS', 'Linux', 'WebAssembly'],
  author: {
    '@type': 'Organization',
    name: 'Expo',
    url: 'https://expo.dev',
  },
  publisher: {
    '@type': 'Organization',
    name: 'Expo',
    url: 'https://expo.dev',
  },
};

const faqJsonLd = {
  '@context': 'https://schema.org',
  '@type': 'FAQPage',
  mainEntity: [
    {
      '@type': 'Question',
      name: 'What is Ibex?',
      acceptedAnswer: {
        '@type': 'Answer',
        text: 'Ibex is an embeddable, JIT-less TypeScript and JavaScript VM written in Rust with a small C dispatch kernel. It compiles TypeScript directly to compact .ibc bytecode or native AOT code and shares structured data directly with Rust without JSON serialization.',
      },
    },
    {
      '@type': 'Question',
      name: 'Who makes Ibex?',
      acceptedAnswer: {
        '@type': 'Answer',
        text: 'Ibex is an open source project built by Expo (https://expo.dev) to power Exact (https://exact.expo.dev/) across iOS, Android, macOS, and the web, as well as standalone Rust and TypeScript tooling.',
      },
    },
    {
      '@type': 'Question',
      name: 'How does Ibex compare to Hermes, QuickJS, and Bun?',
      acceptedAnswer: {
        '@type': 'Answer',
        text: 'On Apple M5 Ultra running the standard v8-v7 suite, Ibex AOT scores 6,882 and the Ibex interpreter scores 6,552 — ahead of Hermes (5,191), V8 JIT-less (4,587), JSC JIT-less (3,255), and QuickJS (2,963). Bun uses a full multi-tier JIT (93,038 on v8-v7) with a ~96 MiB binary, whereas Ibex stays ~2.7–2.8 MiB stripped without a JIT and transfers 10,000 Rust ↔ TS objects in 197 µs push / 58.3 µs pull (up to 28× faster than V8).',
      },
    },
    {
      '@type': 'Question',
      name: 'Does Ibex work on iOS without a JIT?',
      acceptedAnswer: {
        '@type': 'Answer',
        text: 'Yes. Ibex has no JIT by design, so .ibc bytecode runs on iOS with full App Store compliance and supports dynamic over-the-air updates. Build-time native AOT (--aot and .ibx.ts) can also be linked ahead of time into iOS binaries.',
      },
    },
    {
      '@type': 'Question',
      name: 'How do I embed Ibex in a Rust project?',
      acceptedAnswer: {
        '@type': 'Answer',
        text: 'Add the ibex-vm and ibex-value crates from github.com/expo/ibex to your Cargo.toml, compile your TypeScript to .ibc at build time with ibex3c, and load the bytecode into a Vm with explicit heap and fuel limits. Add ibex-seam when you want zero-copy RowWriter, ArrayView, or serde bridging across the Rust ↔ TS boundary.',
      },
    },
    {
      '@type': 'Question',
      name: 'Is Ibex ready for production at v0.1.1?',
      acceptedAnswer: {
        '@type': 'Answer',
        text: 'Ibex is pre-1.0 (currently standalone-v0.1.1), passes 99.98% of strict ES2024 on tc39/test262, and backs its core security invariants with Verus, Lean 4, CBMC, and Z3 proofs. Bytecode and Rust APIs may still change before 1.0, and untrusted guest code should always be paired with an outer OS/process sandbox.',
      },
    },
    {
      '@type': 'Question',
      name: 'What license is Ibex under?',
      acceptedAnswer: {
        '@type': 'Answer',
        text: 'Ibex is open source under the MIT license, with full source code and benchmark harnesses published at github.com/expo/ibex.',
      },
    },
  ],
};

const safeJsonLd = (obj) => JSON.stringify(obj).replaceAll('<', '\\u003c');

const socialTags = [
  `<link rel="canonical" href="${SITE_URL}/">`,
  `<link rel="icon" type="image/svg+xml" href="favicon.svg" media="(prefers-color-scheme: light)">`,
  `<link rel="icon" type="image/svg+xml" href="favicon-dark.svg" media="(prefers-color-scheme: dark)">`,
  `<meta property="og:type" content="website">`,
  `<meta property="og:site_name" content="Ibex by Expo">`,
  `<meta property="og:url" content="${SITE_URL}/">`,
  `<meta property="og:title" content="${TITLE}">`,
  `<meta property="og:description" content="${DESCRIPTION}">`,
  `<meta property="og:image" content="${OG_IMAGE_URL}">`,
  `<meta property="og:image:type" content="image/png">`,
  `<meta property="og:image:width" content="1200">`,
  `<meta property="og:image:height" content="630">`,
  `<meta property="og:image:alt" content="Ibex mascot and wordmark — The fastest JIT-less TypeScript VM, made for pairing with Rust">`,
  `<meta name="twitter:card" content="summary_large_image">`,
  `<meta name="twitter:title" content="${TITLE}">`,
  `<meta name="twitter:description" content="${DESCRIPTION}">`,
  `<meta name="twitter:image" content="${OG_IMAGE_URL}">`,
  `<meta name="twitter:image:alt" content="Ibex mascot and wordmark — The fastest JIT-less TypeScript VM, made for pairing with Rust">`,
  `<script type="application/ld+json">${safeJsonLd(softwareJsonLd)}</script>`,
  `<script type="application/ld+json">${safeJsonLd(faqJsonLd)}</script>`,
].join('');

for (const file of ['index.html', '404.html']) {
  const path = join(DIST, file);
  if (!existsSync(path)) continue;
  let html = readFileSync(path, 'utf8');
  html = html.replace('<link rel="icon" href="data:,">', '');
  if (!html.includes('</head>')) {
    throw new Error(`${file} is missing </head>`);
  }
  html = html.replace('</head>', `${socialTags}</head>`);
  writeFileSync(path, html);
}

console.log(
  'Injected OpenGraph, Twitter Card, JSON-LD, favicon, and copied robots.txt, sitemap.xml, llms.txt into dist/',
);
