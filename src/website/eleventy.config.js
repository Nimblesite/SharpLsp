import { HtmlBasePlugin, RenderPlugin } from "@11ty/eleventy";
import syntaxHighlight from "@11ty/eleventy-plugin-syntaxhighlight";
import techdoc from "eleventy-plugin-techdoc";
import markdownIt from "markdown-it";
import { existsSync, lstatSync, readdirSync, readFileSync, unlinkSync, writeFileSync } from "fs";
import { dirname, join } from "path";
import { fileURLToPath } from "url";
import { chapterList, videoFigure, videoPlayer } from "./video-figure.js";

const __dirname = dirname(fileURLToPath(import.meta.url));
const pluginLayouts = join(__dirname, "node_modules/eleventy-plugin-techdoc/templates/layouts");
const pluginPages = join(__dirname, "node_modules/eleventy-plugin-techdoc/templates/pages");
const localLayouts = join(__dirname, "src/_includes/layouts");
const localOverrides = join(__dirname, "src/_includes/overrides");
const outputDir = join(__dirname, "_site");

function removeOutputSymlinks(directory) {
  if (!existsSync(directory)) {
    return;
  }

  for (const entry of readdirSync(directory)) {
    const path = join(directory, entry);
    const stat = lstatSync(path);
    if (stat.isSymbolicLink()) {
      unlinkSync(path);
    } else if (stat.isDirectory()) {
      removeOutputSymlinks(path);
    }
  }
}

// Techdoc 0.2 registers virtual templates without an override hook. Keep the
// site-owned sources durable and copy only the templates the plugin registers.
for (const file of ["base.njk", "blog.njk", "docs.njk"]) {
  const local = join(localLayouts, file);
  if (existsSync(local)) {
    writeFileSync(join(pluginLayouts, file), readFileSync(local, "utf-8"));
  }
}

// Patch the virtual pages from stable, site-owned override files. Never delete
// or move these sources: repeated builds must produce identical output.
// [WEB-DESIGN-MEDIA-DISCOVERY] robots.txt and the sitemap are the site's own:
// crawlers may fetch /assets/, and the sitemap lists every video.
for (const [target, source] of [
  ["blog/index.njk", "blog-index.njk"],
  ["blog/tags.njk", "tags-index.njk"],
  ["blog/tags-pages.njk", "tags-pages.njk"],
  ["blog/categories.njk", "categories-index.njk"],
  ["blog/categories-pages.njk", "categories-pages.njk"],
  ["robots.txt.njk", "robots.txt.njk"],
  ["sitemap.njk", "sitemap.njk"],
]) {
  const local = join(localOverrides, source);
  if (existsSync(local)) {
    writeFileSync(join(pluginPages, target), readFileSync(local, "utf-8"));
  }
}

export default function (eleventyConfig) {
  eleventyConfig.on("eleventy.before", () => {
    removeOutputSymlinks(outputDir);
  });

  eleventyConfig.addPlugin(techdoc, {
    site: {
      name: "SharpLsp",
      url: "https://sharplsp.dev",
      description: "A complete open-source C# and F# development experience for every editor.",
      stylesheet: "/assets/css/styles.css",
    },
    features: {
      blog: true,
      docs: true,
      darkMode: true,
      i18n: true,
    },
    i18n: {
      defaultLanguage: 'en',
      languages: ['en', 'zh', 'ja'],
    },
  });

  eleventyConfig.addPlugin(HtmlBasePlugin);
  // `{% renderFile %}` pulls in docs that live beside their code, such as the
  // Zed extension's README on /docs/zed/.
  eleventyConfig.addPlugin(RenderPlugin);
  // Build-time Prism highlighting for fenced code (csharp, fsharp, xml, json, bash).
  // Code blocks are dark in both themes, so prose.css colours one token palette.
  eleventyConfig.addPlugin(syntaxHighlight);

  // Mermaid fences must reach the browser as `<pre class="mermaid">`: the runtime in
  // base.njk only renders that shape, and markdown-it's default fence emits
  // `<pre><code class="language-mermaid">`. The source is HTML-escaped, so a diagram can
  // never inject markup — `textContent` decodes the entities back for mermaid verbatim.
  eleventyConfig.amendLibrary("md", (mdLib) => {
    const renderFence = mdLib.renderer.rules.fence;
    mdLib.renderer.rules.fence = (tokens, index, options, env, self) => {
      const token = tokens[index];
      if (token.info.trim().split(/\s+/)[0] !== "mermaid") {
        return renderFence(tokens, index, options, env, self);
      }
      return `<pre class="mermaid">${mdLib.utils.escapeHtml(token.content)}</pre>\n`;
    };
  });

  // The Zed README renders on GitHub and, through `{% renderFile %}`, on /docs/zed/.
  // Its images use repo-relative paths so GitHub shows them; here they map onto the
  // site's own /assets/ folder.
  const repoAssets = "../../website/src/assets/";
  eleventyConfig.amendLibrary("md", (mdLib) => {
    const renderImage = mdLib.renderer.rules.image;
    mdLib.renderer.rules.image = (tokens, index, options, env, self) => {
      const src = tokens[index].attrGet("src") ?? "";
      if (src.startsWith(repoAssets)) tokens[index].attrSet("src", `/assets/${src.slice(repoAssets.length)}`);
      return renderImage(tokens, index, options, env, self);
    };
  });

  // Renders GitHub release notes (Markdown) on the /releases/ page. Raw HTML is
  // disabled so untrusted content carried in auto-generated notes (PR titles,
  // contributor handles) can never inject markup; linkify turns bare URLs into
  // links.
  const releaseNotesMd = markdownIt({ html: false, linkify: true, breaks: false });
  eleventyConfig.addFilter("releaseNotes", (body) =>
    body ? releaseNotesMd.render(body) : "",
  );

  // Compute accurate reading time per article instead of a hardcoded label.
  eleventyConfig.addFilter("readingTime", (html, lang = "en") => {
    const text = (html ?? "").replace(/<[^>]+>/g, " ").replace(/\s+/g, " ").trim();
    const minutes =
      lang === "ja" || lang === "zh"
        ? Math.max(1, Math.round(text.replace(/\s+/g, "").length / 450))
        : Math.max(1, Math.round((text ? text.split(" ").length : 0) / 220));
    if (lang === "ja") return `読了時間 ${minutes} 分`;
    if (lang === "zh") return `阅读约 ${minutes} 分钟`;
    return `${minutes} min read`;
  });

  // package.json overrides chokidar with 4.0.3: chokidar 3 depends on braces,
  // whose GHSA-vfj7-8cjw-p6xm has no patched release. chokidar 4 cannot follow
  // the globs Eleventy 3 watches, so `--serve` watches every source file by
  // path instead (a newly created file needs a restart). Drop this when
  // Eleventy itself moves to chokidar 4+.
  for (const entry of readdirSync("src", { recursive: true, withFileTypes: true })) {
    if (entry.isFile()) eleventyConfig.addWatchTarget(`${entry.parentPath}/${entry.name}`);
  }

  // [WEB-DESIGN-MEDIA] `{% video "<id>" %}` renders a video from src/_data/videos.json
  // in the page's language, with its VideoObject structured data.
  eleventyConfig.addShortcode("video", function (id, options) {
    return videoFigure(id, this.ctx?.lang ?? "en", options);
  });
  // [WEB-DESIGN-MEDIA-DISCOVERY] The bare player a video's embed page is made of.
  eleventyConfig.addShortcode("videoPlayer", (id, lang) => videoPlayer(id, lang));
  // [WEB-DESIGN-MEDIA-CHAPTERS] `{% chapters "<id>" %}` lists a chaptered film's steps.
  eleventyConfig.addShortcode("chapters", function (id) {
    return chapterList(id, this.ctx?.lang ?? "en");
  });

  eleventyConfig.addPassthroughCopy("src/assets");
  eleventyConfig.addPassthroughCopy("src/favicon.ico");
  eleventyConfig.addPassthroughCopy("src/favicon.svg");
  eleventyConfig.addPassthroughCopy("src/favicon-16x16.png");
  eleventyConfig.addPassthroughCopy("src/favicon-32x32.png");
  eleventyConfig.addPassthroughCopy("src/apple-touch-icon.png");
  eleventyConfig.addPassthroughCopy("src/android-chrome-192x192.png");
  eleventyConfig.addPassthroughCopy("src/android-chrome-512x512.png");

  // Build a map of author name -> author page data, keyed by the author's title field
  eleventyConfig.addCollection("authorsByName", (api) => {
    const map = {};
    api.getFilteredByGlob("src/author/*.md").forEach((page) => {
      if (page.data.title) map[page.data.title] = page.data;
    });
    return map;
  });

  eleventyConfig.addCollection("authorsByNameByLang", (api) => {
    const map = {};
    const pages = [
      ...api.getFilteredByGlob("src/author/*.md"),
      ...api.getFilteredByGlob("src/*/author/*.md"),
    ];
    pages.forEach((page) => {
      const pageLang = page.data.lang || "en";
      if (page.data.title) map[`${pageLang}:${page.data.title}`] = page.data;
      if (page.data.authorSlug) map[`${pageLang}:${page.data.authorSlug}`] = page.data;
    });
    return map;
  });

  eleventyConfig.addTransform("nimblesite-footer", function (content) {
    if (!this.page.outputPath?.endsWith(".html")) {
      return content;
    }
    const year = new Date().getFullYear();
    const original = `&copy; ${year} SharpLsp`;
    const replacement = `&copy; ${year} <a href="https://nimblesite.co">NIMBLESITE</a>`;
    return content.replace(original, replacement);
  });

  return {
    dir: { input: "src", output: "_site" },
    markdownTemplateEngine: "njk",
    pathPrefix: "/",
  };
}
