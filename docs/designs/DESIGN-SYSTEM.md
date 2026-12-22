# [WEB-DESIGN] Design System

## [WEB-DESIGN-PRINCIPLES] Principles

- Use strong type hierarchy, whitespace, borders, and restrained surfaces to organize content.
- Use green as the only brand accent. Do not use purple, gradients, glows, decorative noise, or competing accent colors.
- Keep shadows functional and infrequent: menus and major product imagery only.
- Name classes for what an element is, minimize class count, and reuse existing components.
- Store colors and shared dimensions in custom properties. Component rules consume tokens rather than hardcoded colors.

## [WEB-DESIGN-CSS] CSS Architecture

The site has three CSS layers, loaded in this order:

1. [`styles.css`](../../src/website/src/assets/css/styles.css) — tokens, reset/base rules, navigation, buttons, shared headings, and footer.
2. [`pages.css`](../../src/website/src/assets/css/pages.css) — homepage, blog index, releases, grids, cards, and page-specific composition.
3. [`prose.css`](../../src/website/src/assets/css/prose.css) — long-form docs, blog posts, release notes, and documentation navigation.

Shared primitives belong in `styles.css`; page composition belongs in `pages.css`; rendered Markdown and its supporting article/docs components belong in `prose.css`. Do not duplicate rules across layers.

## [WEB-DESIGN-COLOR] Color

Light and dark themes use the same semantic tokens. `data-theme="dark"` on `<html>` supplies the dark values and `color-scheme` informs browser controls.

| Token | Light | Dark | Purpose |
|---|---:|---:|---|
| `--color-bg` | `#f6f7f7` | `#0d110f` | Page canvas |
| `--color-surface` | `#ffffff` | `#131916` | Cards and menus |
| `--color-surface-subtle` | `#eef0ef` | `#19211d` | Quiet grouping and hover states |
| `--color-surface-strong` | `#dee1e0` | `#25302a` | Stronger neutral surface |
| `--color-text` | `#161c19` | `#f1f4f2` | Primary text |
| `--color-muted` | `#58625d` | `#aab4af` | Supporting text |
| `--color-soft` | `#78827d` | `#87938d` | De-emphasized text |
| `--color-border` | `#d4dad7` | `#28332d` | Standard dividers |
| `--color-border-strong` | `#aeb8b3` | `#46554d` | Emphasized boundaries |
| `--color-primary` | `#0f7f49` | `#49d491` | Links, focus, labels, primary actions |
| `--color-primary-hover` | `#09663a` | `#84d6ae` | Primary hover state |
| `--color-primary-soft` | `#dcefe5` | `#183a29` | Selected and quiet accent surfaces |
| `--color-on-primary` | `#ffffff` | `#07110b` | Text on primary |
| `--color-code` | `#101613` | `#080c0a` | Code-block surface |
| `--color-code-text` | `#e7ece9` | `#e7ece9` | Code-block text |

## [WEB-DESIGN-TYPE] Typography and Icons

Use system fonts only. The UI stack is `-apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, "Helvetica Neue", Arial, sans-serif`; the code stack is `"SFMono-Regular", "Cascadia Code", "Liberation Mono", Consolas, monospace`.

Body copy is `1rem/1.65`. Display headings use responsive `clamp()` sizing, tight negative letter spacing, and compact line height. Long-form prose uses a more relaxed `1.78` line height.

Do not request web fonts or external icon fonts. Use existing local assets, text symbols, or small accessible inline SVGs with `currentColor` for interface icons.

## [WEB-DESIGN-SPACING] Spacing and Shape

Spacing follows a 4px base scale:

| Token | Value |
|---|---:|
| `--space-1` | `0.25rem` |
| `--space-2` | `0.5rem` |
| `--space-3` | `0.75rem` |
| `--space-4` | `1rem` |
| `--space-6` | `1.5rem` |
| `--space-8` | `2rem` |
| `--space-12` | `3rem` |
| `--space-16` | `4rem` |

Radii are `0.35rem`, `0.65rem`, and `1rem` through `--radius-sm`, `--radius-md`, and `--radius-lg`. Prefer borders over elevation. `--shadow-sm` and `--shadow-lg` are neutral shadows, never colored glows.

## [WEB-DESIGN-LAYOUT] Layout

| Context | Token | Limit |
|---|---|---:|
| Main shell | `--max-width` | `1120px` |
| Docs and article frame | `--content-width` | `56rem` |
| Long-form reading measure | `--reading-width` | `46rem` |
| Docs sidebar | `--sidebar-width` | `16rem` |
| Site header | `--header-height` | `4rem` |

Main page sections center within the shell and retain fluid side gutters. Article titles, media, code, and tables use the full editorial frame; paragraphs, lists, quotes, and secondary headings use the narrower reading measure. The docs sidebar collapses below `1024px` so it never crushes the prose column. Images are responsive by default, and wide code blocks, diagrams, and tables scroll within their own bounds rather than widening the page.

## [WEB-DESIGN-HERO] Home Hero

The home hero is one screen. On desktop it fills the viewport below the header, no more and no less: a compact copy column sits beside the product film within the centered main shell, with equal outer gutters around the combined composition. The film is capped so it stays above the fold. The headline is one short sentence plus the accent line, at most `3.25rem`, and never taller than a third of the viewport. Below `1024px` the copy stacks above the film at full width.

## [WEB-DESIGN-DOCS-NAV] Docs Navigation

The docs sidebar groups pages by what the reader is doing. The groups are declared once, in `navigation.json` (`docs`), with their labels in `i18n.json` (`docs.groups`):

| Group | Pages |
|---|---|
| Set up | Getting Started, Tutorial, Editor Setup, Zed, Configuration |
| Write code | F# Language Support, C# 14, Blazor & Razor, Code Completions, Hover & Quick Info, Go to Definition, Diagnostics, Refactoring & Code Actions, Fix All & Rule Enforcement |
| Project tools | Debugging, Context Menus, NuGet Package Manager, Profiler, Profiling F#, Fix a Memory Leak |
| For contributors | Architecture, Contributing |

- Every docs page appears in exactly one group, in every language, and links stay within the page's language.
- F# leads "Write code".
- Pages for people building SharpLsp, not using it, go in "For contributors". That group comes last, below a rule, as a disclosure that stays folded unless the current page is in it.
- The current page is marked `aria-current="page"`.
- At and below `1024px` the sidebar is an off-canvas drawer:
  - its full-width menu control sticks under the header as the reader scrolls;
  - the drawer opens directly beneath that control and reaches the bottom of the screen;
  - every entry is a 44px touch target;
  - Escape, or a tap beside the drawer, closes it.

## [WEB-DESIGN-COMPONENTS] Components

Primary and secondary actions use `.button` with `.primary` or `.secondary`; `.nav-button` shares the same control geometry. Controls have a minimum height of `2.75rem` (44px), a visible border or fill, and a clear hover/focus state.

Cards use a neutral surface, one-pixel border, restrained radius, and content-driven spacing. Hover may strengthen the border but must not add movement or spectacle. Grids use `minmax(0, 1fr)` where content could otherwise overflow.

## [WEB-DESIGN-PROSE] Prose Contract

Every documentation page, blog post, and other long-form rendered body must use the `.prose` wrapper. Markdown typography must never rely on unscoped element selectors.

Within `.prose`:

- headings, paragraphs, lists, links, quotes, media, tables, and code receive the canonical reading styles;
- links are visibly underlined and use `--color-primary`;
- inline code and code blocks remain visually distinct and horizontally safe;
- tables are scrollable, and media never exceeds the content width;
- article callouts, author metadata, related content, and docs navigation use the supporting rules in `prose.css`.

Page-level grids and marketing card styles must not leak into `.prose`. Do not recreate prose styling in templates or `pages.css`.

## [WEB-DESIGN-MEDIA] Product Media

Screenshots and video of a SharpLsp feature show the real extension, never a mock-up.

- **Capture.** Product films are shot by `src/website/tools/video/` (its README says how). Every shot runs on `kit/set.mjs`'s `onSet`: an isolated VS Code (its own user-data and extensions directories, never the user's editor) running the packaged VSIX against a real .NET demo from `demos/`. A set marked `headless` is shot the same way with no window on screen (`kit/headless.mjs`), on Microsoft's VS Code server. Each film is a folder of its own, `films/<name>/`, holding only its words, timings and edits (`film.mjs`, and `narration.json` when narrated); all shared code is in `kit/`. A walkthrough's `film.mjs` is a list of scenes that the entry point `film.mjs` shoots as real-time clips and publishes through the one film camera ([WEB-DESIGN-MEDIA-CAMERA]); `kit/acts/` tells the shared stories (the CPU and memory loops, the language features, the Solution Explorer), so each film supplies only its words, its demo and its edits. The profiler films run on the C# Storefront demo and its F# twin, FsStorefront; the language films run on `Shop.slnx`, both in one solution, and show F# before C#. Every F# claim the docs make is shown on F# code. Every feature page's still, and every figure in the launch post, is shot the same way by `films/doc-stills/`; no page shows a capture from any other source. The composited one-minute film, `films/profiler/`, goes through the same entry point: its `film.mjs` names its own shoot (`capture.mjs`, stills and screencasts) and its own publish (`render.mjs`, which steps `film.html` frame by frame into the site's assets).
- **Lessons.** A lesson teaches one feature end to end: a narrated slide film (`kit/lesson/`) that names the shortcut, explains where the feature's results come from, shows each step on real footage, shows the code before and after, explains what happens underneath, and recaps. Its footage is cut from the feature's published walkthrough, cropped clear of the walkthrough's step caption, so it never shows a mocked editor, and a fast-forwarded stretch keeps its speed badge. Slides are typography and diagrams only; code shown on a slide is text, never a drawing of the editor. Each slide holds until its lines are spoken, and each item appears as the line naming it starts. New lessons start from `templates/lesson/`; `films/refactoring-lesson/` is the reference. The docs page the lesson teaches leads with it, follows its steps in prose with code to try, and keeps the walkthrough as the one-take recording.
- **Honesty.** Footage plays in real time unless the frame says otherwise: every fast-forwarded stretch carries an on-screen speed marker, and captions name time-lapses. Motion graphics (title cards, camera moves, highlights, the cursor) frame the footage but never alter what the editor shows.
- **Privacy.** No frame may show a user name, home directory or hostname. The demo runs from a neutral temporary path, and the editor runs on a copy-on-write clone of the .NET install under that path, with its login-shell environment off, so every path it prints is neutral. A terminal appears only where the feature runs in one (F# Interactive, a build task, a contributor's command line), and a shell terminal starts with no profile and a bare `$ ` prompt.
- **Formats.**
  - Films ship as H.264 MP4 and VP9 WebM with a WebP poster.
  - Prefer H.264 MP4 before WebM: Windows Chrome/Edge may accept VP9 but fail during decoding, without trying the next source. Playback tests must verify advancing time and decoded frames, pause, seek and resume on installed Windows Chrome and Edge as well as desktop and phone browser projects.
  - Stills ship as WebP, 2400px wide, with `width` and `height` set.
  - Marketing pages may autoplay a film only when it is muted and looping; docs pages use controls and are never muted.
  - Every autoplaying video pauses and shows its controls under `prefers-reduced-motion: reduce`.
  - Every video ships a WebP poster, the films and the recordings alike.
- **Narration.** A walkthrough may be narrated (`kit/sound/`). Its reviewed script (`films/<name>/narration.json`) is spoken by Kokoro-82M through `kokoro-js` on the capturing machine, never by a speech service or the operating system's voices, whose licences forbid publishing. Each line starts just after its scene's cut, and a scene holds its last frame until its line ends. The music is an original score synthesised from code (`kit/sound/score.mjs` for walkthroughs, the quicker `kit/sound/drive.mjs` for lessons), so no film carries licensed or sampled music, and it ducks under the voice. A narrated film ships AAC in its MP4 and Opus in its WebM, plays unmuted with controls, and carries WebVTT captions in every site language (`<id>.<lang>.vtt`, the page's own language shown by default), listed under `captions` in the catalogue.
- **One catalogue.** Every video on the site is declared once in `src/website/src/_data/videos.json`: encodings, size, length, upload date, the `page` that explains it, and its label and caption in each language. Every video also ships a 1200x630 JPEG social card, `<id>-card.jpg`, cut from its poster frame by `kit/encode.mjs`. Pages place a video with the `{% video "<id>" %}` shortcode (`src/website/video-figure.js`) and never repeat `<video>` markup. The shortcode renders in the page's language and emits a schema.org `VideoObject` whose name is the player's label, so search results describe exactly what a reader hears.
- **Placement.** A video goes wherever a page talks about what it shows: the home page (the profiler film autoplaying in the hero, the CPU recording in the profiler section), every docs page with a feature to show (its own narrated walkthrough, after the page's introduction; the profiler docs add both recordings, the F# language page the F# profiling walkthrough too), and every blog post that discusses the profiler or the editor experience, in every language the page is published in. The Zed page has no film: Zed is a native application, and filming it would mean recording the real desktop.

## [WEB-DESIGN-MEDIA-CAMERA] Film Camera

Every walkthrough is cut through one camera, `kit/zoom.mjs` in `src/website/tools/video/`, so the films move alike and no film keys a camera move by hand.

- **Track.** While a clip records, the workbench samples twenty times a second where the film's pointer and the editor's text cursor are, and every widget the editor has open beside them: a hover, the completion list and its details, signature help, a peek, the rename box, a code-action or context menu, a dialog, the Settings editor and the Problems panel. A widget is framed once it has stayed open a moment, and the palette only when a film dwells on it. Each step caption is logged with its time (`kit/track.mjs`). The shoot saves the track beside its clip.
- **Framing.** A clip opens on the whole workbench. The camera then pushes in on the pointer or the text cursor, whichever moved last, framed where it comes to rest rather than along the way it glides or jumps, together with every open widget and everything that happens in the next 1.5 seconds, as close as 2× and never past the workbench's edge. It holds while the action stays in frame, and moves when the action leaves it. After two quiet seconds with nothing open, it pulls back to the whole workbench when the quiet lasts at least 2.5 seconds longer.
- **Motion.** Every move eases in and out over 0.8 seconds, starting 0.35 seconds before the action it frames. Fast-forwarded footage is paced so its moves look the same on screen.
- **Sharpness.** Each frame of the cut is cropped from the 3200×2000 footage and scaled to the film's 1920-pixel width, so the deepest zoom loses no detail.
- **Captions.** The step caption and speed badge are laid over the cut after the camera (`kit/captions.mjs`), in the same place in every frame, so the camera never moves or crops them. The camera keeps what it frames clear of their band at the foot of the frame.
- **Poster.** A film's poster is a frame of the cut as it plays, camera and caption included.

## [WEB-DESIGN-MEDIA-CHAPTERS] Film Chapters

A film marks the runs of its cut that show one step of the VS Code tutorial ([TUTORIAL-STEPS]), so the tutorial panel ([TUTORIAL-PANEL]) plays a step's own run, not the whole film from a guessed second.

- **Marks.** A scene names its step with `chapter` (`scene(clip, n, text, act, { chapter })`): a step key such as `FSharp.Hover`, or the action alone (`SolutionExplorer`) when both languages share the shot. Consecutive scenes with one mark make one chapter; a mark on scenes apart fails the film. The scene's step caption titles the chapter.
- **Track.** Publishing writes `<id>.chapters.vtt` beside the video (`kit/chapters.mjs`, through `kit/vtt.mjs`, the one WebVTT writer captions use too): one cue per chapter, its identifier the mark, timed in the cut with every hold before it. A film with no marks publishes no track.
- **The tutorial's film.** `films/vscode-tutorial/` is shot for the panel: one shot per tutorial step, F# first, each doing exactly what its step asks, so every step has a chapter of one film, framed by the camera ([WEB-DESIGN-MEDIA-CAMERA]).
- **On the site.** A chaptered film is catalogued with `"chapters": true`. Its player carries the track as `<track kind="chapters">`, and `{% chapters "<id>" %}` lists the chapters: each one's start, linked to the film's watch page at that second (`?t=`), and its step's title as the VS Code walkthrough shows it in the page's language (`walkthrough.<Language>.<Action>.title` in the extension's `package.nls*.json`; a step both languages share takes the F# title). The docs Tutorial page (`/docs/tutorial/`, Set up group) leads with `vscode-tutorial` and lists its chapters.

## [WEB-DESIGN-MEDIA-DISCOVERY] Video Search and Sharing

Every catalogued video can be found in Google's video results and plays in social previews. The rules follow Google's [video SEO best practices](https://developers.google.com/search/docs/appearance/video), [VideoObject structured data](https://developers.google.com/search/docs/appearance/structured-data/video) and [video sitemaps](https://developers.google.com/search/docs/crawling-indexing/sitemaps/video-sitemaps).

- **Watch pages.** Google only shows a video in video results from a page where it is the main content, and a docs page is not one. Each video therefore has a watch page per site language at `/videos/<id>/` (`/<lang>/videos/<id>/`), generated from the catalogue. It holds the video's label as the title and heading, the player, a link to the `page` that explains it, and the narration's transcript, read from its captions. It is dated by its video's upload, in its `datePublished` and its sitemap `lastmod`, never by a build. Docs and article figures link to their video's watch page.
- **Embed pages.** `/videos/<id>/embed/` is the bare player and nothing else (`noindex`). It is the `embedUrl` in structured data, the `player_loc` in the sitemap, and the `twitter:player` an X card frames.
- **Structured data.** Every figure's `VideoObject` carries `name`, `description`, `thumbnailUrl` (the WebP poster, the one thumbnail per video everywhere), `contentUrl` (the MP4), `embedUrl`, `uploadDate` with its time zone, `duration`, `width` and `height`, which must match the real files. A watch page adds `transcript` and a `SeekToAction` whose `?t=<seconds>` deep link starts the film at that second (`custom.js`), so Google can offer key moments.
- **Sitemap.** `sitemap.xml` lists every page, including every docs page, and every watch page carries a `<video:video>` entry: thumbnail, title, description, content and player locations, duration in seconds and publication date. It is the site's own template (`overrides/sitemap.njk`).
- **Crawling.** `robots.txt` never disallows `/assets/`: Google must fetch video files and thumbnails, and X, LinkedIn and Slack read the generic `User-agent: *` group before fetching card images and videos.
- **Social previews.** A docs page previews the first catalogued video whose `page` it is, and a watch page previews its own video. The preview uses:
  - `og:image` and `twitter:image`: the 1200x630 card, with its alt text;
  - `og:video`: the MP4, with its type and size, for networks that play it inline;
  - an X `player` card: the embed page, with the MP4 as its stream.

  A watch page is `og:type` `video.other`, with `video:duration` and `video:release_date`. A page without a film shares the site's `og-image.png`, with its alt text.
- **Docs metadata.** Every docs page has its own `description` in every language, and its `<title>` ends in `| SharpLsp`.

## [WEB-DESIGN-RESPONSIVE] Responsive Behavior

Design mobile-first: content order, meaning, and actions must work in a single column without hover. `768px` is the primary responsive boundary; at and below it:

- navigation becomes an explicit menu with stacked links and actions;
- multi-column workflows, reasons, releases, blog cards, and language sections collapse to one column;
- featured posts return to normal card flow;
- primary action rows stack to full-width controls where needed;
- the docs sidebar becomes an off-canvas drawer opened by a sticky full-width menu control ([WEB-DESIGN-DOCS-NAV]);
- prose and shell gutters reduce to `1rem`.

At `380px`, proof items become one column and dense release metadata stacks. New components must remain usable at 320px without horizontal page overflow.

## [WEB-DESIGN-ACCESSIBILITY] Accessibility

- Preserve semantic HTML, logical heading order, and meaningful link/control labels.
- Preserve the skip link and the `3px` `:focus-visible` outline with a `3px` offset.
- Interactive targets must be at least 44px in the constrained dimension and remain keyboard operable.
- Do not communicate state by color alone. Maintain readable contrast in both themes.
- Decorative SVGs are hidden from assistive technology; meaningful images and icons require accessible text.
- Honor `prefers-reduced-motion`; essential information must never depend on animation or hover.
