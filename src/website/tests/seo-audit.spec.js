// End-to-end SEO, structured-data, social-card, and console-error checks
// covering [WEB-DESIGN-MEDIA-DISCOVERY] and the website-audit checklist.
import { test, expect } from '@playwright/test';
import { SITE } from './media.js';

async function loadSchemaNodes(page, path) {
  const response = await page.goto(path);
  expect(response?.status(), `${path} returns 200`).toBe(200);
  return page.locator('script[type="application/ld+json"]').evaluateAll((scripts) =>
    scripts.flatMap((script) => {
      const parsed = JSON.parse(script.textContent);
      return parsed['@graph'] ?? [parsed];
    }),
  );
}

const byType = (nodes, type) => nodes.find((node) => node['@type'] === type);
const metaValue = (page, key) => page.locator(`meta[property="${key}"], meta[name="${key}"]`).getAttribute('content');

test.describe('SEO, structured data, and social cards', () => {
  test('homepage exposes Organization, SoftwareApplication, BreadcrumbList, and zero console errors', async ({ page }) => {
    const errors = [];
    page.on('pageerror', (err) => errors.push(err.message));
    page.on('console', (msg) => {
      if (msg.type() === 'error') errors.push(msg.text());
    });

    const nodes = await loadSchemaNodes(page, '/');
    const software = byType(nodes, 'SoftwareApplication');
    expect(software?.applicationCategory).toBe('DeveloperApplication');
    expect(software?.offers?.price).toBe('0');
    expect(byType(nodes, 'Organization')?.name).toBe('SharpLsp');
    expect(byType(nodes, 'BreadcrumbList')?.itemListElement).toHaveLength(1);
    expect(await metaValue(page, 'twitter:site')).toBe('@SharpLspDev');
    expect(errors, 'no runtime or console errors on homepage').toEqual([]);
  });

  test('new blog post exposes complete BlogPosting, FAQPage, 3-level breadcrumbs, and hero social card in every language', async ({ page }) => {
    const hero = `${SITE}/assets/images/blog/fix-all-rule-enforcement-smaller-faster-dotnet-lsp.webp`;
    for (const prefix of ['', '/ja', '/zh']) {
      const nodes = await loadSchemaNodes(page, `${prefix}/blog/fix-all-rule-enforcement-smaller-faster-dotnet-lsp/`);
      const posting = byType(nodes, 'BlogPosting');
      expect(posting).toMatchObject({ headline: expect.any(String), image: hero, publisher: { '@id': `${SITE}/#organization` } });
      expect(posting.datePublished).toBeTruthy();
      expect(posting.dateModified).toBeTruthy();
      expect(byType(nodes, 'FAQPage')?.mainEntity).toHaveLength(5);
      expect(byType(nodes, 'BreadcrumbList')?.itemListElement).toHaveLength(3);

      for (const [key, expected] of [
        ['og:type', 'article'],
        ['og:image', hero],
        ['og:image:type', 'image/webp'],
        ['twitter:card', 'summary_large_image'],
      ]) {
        expect(await metaValue(page, key), `${prefix} ${key}`).toBe(expected);
      }
      expect(await metaValue(page, 'article:published_time')).toBeTruthy();
    }
  });

  test('taxonomy pages use CollectionPage schema and distinct titles from each other', async ({ page }) => {
    const titles = [];
    for (const path of ['/blog/tags/diagnostics/', '/blog/categories/diagnostics/']) {
      const nodes = await loadSchemaNodes(page, path);
      expect(byType(nodes, 'CollectionPage'), `${path} is CollectionPage`).toBeTruthy();
      expect(byType(nodes, 'BlogPosting'), `${path} is not BlogPosting`).toBeUndefined();
      titles.push(await page.title());
    }
    expect(titles[0], 'tag and category pages have unique titles').not.toBe(titles[1]);
  });

  test('docs pages expose TechArticle schema and 3-level localized breadcrumbs', async ({ page }) => {
    for (const [prefix, docsPath] of [['', '/docs/'], ['/ja', '/ja/docs/'], ['/zh', '/zh/docs/']]) {
      const nodes = await loadSchemaNodes(page, `${prefix}/docs/fix-all/`);
      expect(byType(nodes, 'TechArticle')).toMatchObject({ headline: expect.any(String), publisher: { '@id': `${SITE}/#organization` } });
      const crumbs = byType(nodes, 'BreadcrumbList')?.itemListElement;
      expect(crumbs).toHaveLength(3);
      expect(crumbs[1].item).toBe(`${SITE}${docsPath}`);
    }
  });
});
