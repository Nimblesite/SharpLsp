// The tutorial panel's webview script. Implements [TUTORIAL-PANEL]: it renders
// each PanelView the extension posts, in place, and swaps the film only when
// the current step's film changes, so a tick never restarts the playing film.
// @ts-check
(function () {
  const vscode = acquireVsCodeApi();
  /** @type {string} */
  let playing = '';

  /** @param {string} tag @param {string} text @param {string} [className] */
  function element(tag, text, className) {
    const node = document.createElement(tag);
    node.textContent = text;
    if (className) node.className = className;
    return node;
  }

  /** @param {HTMLElement} root @param {Node[]} children */
  function replaceChildren(root, children) {
    root.replaceChildren(...children);
  }

  function renderLanguages(view) {
    const buttons = view.languages.map((language) => {
      const button = element('button', `${language.label} ${language.done}/${language.total}`);
      button.dataset.language = language.kind;
      button.setAttribute('aria-pressed', String(language.selected));
      return button;
    });
    replaceChildren(document.getElementById('languages'), buttons);
  }

  function renderSteps(view) {
    const items = view.steps.map((step) => {
      const item = element('li', `${step.done ? '✓' : '○'} ${step.title}`, 'step');
      item.dataset.done = String(step.done);
      if (step.current) item.setAttribute('aria-current', 'step');
      return item;
    });
    replaceChildren(document.getElementById('steps'), items);
  }

  /** The origins the extension allows films from, written into the page by panel.ts. */
  const filmOrigins = (document.body.dataset.filmOrigins || '').split(' ').filter(Boolean);

  /** `raw` as a URL on an allowed film origin, or '' for anything else. */
  /** @param {unknown} raw */
  function filmUrl(raw) {
    try {
      const url = new URL(String(raw));
      return filmOrigins.includes(url.origin) ? url.href : '';
    } catch {
      return '';
    }
  }

  /** The film's URL, opened at its chapter with a media fragment. */
  function filmSource(film) {
    const video = filmUrl(film.video);
    const start = Number(film.start);
    return video && start > 0 ? `${video}#t=${start}` : video;
  }

  /** Tell the extension how the film fared, so a failure is logged, never silent. */
  /** @param {'loading' | 'ready' | 'error'} state @param {HTMLVideoElement} video */
  function report(state, video) {
    const error = video.error;
    vscode.postMessage({
      type: 'film',
      state,
      src: video.currentSrc || video.src,
      detail: error ? `MediaError ${error.code}: ${error.message}` : '',
      muted: video.muted,
    });
  }

  /**
   * Whether the viewer turned the sound on. VS Code lets a film autoplay only muted until
   * the viewer clicks in the panel; from then on every film plays with its narration.
   */
  let soundOn = false;

  /** Show "Sound on" while the shown film is muted. */
  /** @param {HTMLVideoElement | undefined} video */
  function renderSound(video) {
    document.getElementById('sound').hidden = !video || !video.muted;
  }

  function turnSoundOn() {
    soundOn = true;
    const video = document.querySelector('#film video');
    if (!(video instanceof HTMLVideoElement)) return;
    video.muted = false;
    video.play().catch(() => undefined);
    report('ready', video);
  }

  /** Waits before each reload of a film that failed, in ms: one dropped request is not offline. */
  const RETRY_DELAYS = [500, 2000, 5000];

  /** Load the failed `video` again, until the retries run out and the panel says so. */
  /** @param {HTMLVideoElement} video @param {number} failures how often it failed before */
  function retryFilm(video, failures) {
    const delay = RETRY_DELAYS[failures];
    report(delay === undefined ? 'error' : 'loading', video);
    if (delay === undefined) document.getElementById('offline').removeAttribute('hidden');
    else setTimeout(() => video.isConnected && video.load(), delay);
  }

  function filmElement(film) {
    const video = document.createElement('video');
    Object.assign(video, {
      controls: true,
      autoplay: true,
      muted: !soundOn,
      loop: true,
      playsInline: true,
    });
    video.crossOrigin = 'anonymous';
    video.poster = filmUrl(film.poster);
    video.src = filmSource(film);
    const captions = filmUrl(film.captions);
    if (captions) {
      video.append(
        Object.assign(document.createElement('track'), {
          kind: 'captions',
          srclang: 'en',
          label: 'English',
          src: captions,
          default: true,
        }),
      );
    }
    video.addEventListener('loadedmetadata', () => report('ready', video));
    video.addEventListener('volumechange', () => renderSound(video));
    let failures = 0;
    video.addEventListener('error', () => retryFilm(video, failures++));
    return video;
  }

  function renderFilm(current) {
    const source = current ? filmSource(current.film) : '';
    // A step whose film has no usable URL still differs from "no step": it shows the fallback.
    const key = current ? `film:${source}` : '';
    if (key === playing) return;
    playing = key;
    const offline = document.getElementById('offline');
    offline.toggleAttribute('hidden', !current || Boolean(source));
    const video = source ? filmElement(current.film) : undefined;
    replaceChildren(document.getElementById('film'), video ? [video] : []);
    renderSound(video);
    if (video) report('loading', video);
    else if (current) {
      const detail = 'the step names no film URL on an allowed origin';
      vscode.postMessage({ type: 'film', state: 'error', src: '', detail, muted: true });
    }
  }

  function renderCurrent(view) {
    const current = view.current;
    document.getElementById('title').textContent = current ? current.title : 'All done';
    document.getElementById('instruction').textContent = current
      ? current.instruction
      : 'You have carried out every step in the live editor.';
    document.getElementById('open-file').hidden = !(current && current.opensFile);
    renderFilm(current);
  }

  window.addEventListener('message', (event) => {
    // The extension's messages arrive from the webview's own origin; nothing else may drive it.
    if (event.origin !== window.origin) return;
    if (event.data && event.data.type === 'view') {
      renderLanguages(event.data.view);
      renderSteps(event.data.view);
      renderCurrent(event.data.view);
    }
  });

  document.addEventListener('click', (event) => {
    const target = event.target instanceof Element ? event.target.closest('button') : null;
    if (!target) return;
    if (target.dataset.language)
      vscode.postMessage({ type: 'language', language: target.dataset.language });
    if (target.id === 'open-file') vscode.postMessage({ type: 'openFile' });
    if (target.id === 'sound') turnSoundOn();
  });

  vscode.postMessage({ type: 'ready' });
})();
