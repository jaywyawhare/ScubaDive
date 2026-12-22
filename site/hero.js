(() => {
  const canvas = document.querySelector("canvas");
  const hero = canvas.parentElement;
  const context = canvas.getContext("2d");
  const still = matchMedia("(prefers-reduced-motion: reduce)");
  const MAP = { width: 400, height: 514, window: [163.27, 308.2], across: [87, 2.7], up: [-2.32, -94.42] };
  const CURSOR = [[-0.26, 0.26], [0.28, 0.062], [0.042, -0.042], [-0.062, -0.28]];
  const COLORS = { water: 0xffe0361c, dot: 0xfffff6f3, cursor: 0xff1a7aff };
  const BUBBLES = [[0, 5], [0.17, 4], [0.3, 7], [0.45, 4], [0.6, 8], [0.74, 5], [0.88, 10]];
  /**
   * Keeps a number inside a range.
   * @param {number} x - the number
   * @param {number} [low] - smallest result
   * @param {number} [high] - largest result
   * @returns {number} the result
   */
  const clamp = (x, low = 0, high = 1) => Math.min(high, Math.max(low, x));
  /**
   * Rises gently from 0 to 1.
   * @param {number} from - where it starts
   * @param {number} to - where it ends
   * @param {number} x - the place
   * @returns {number} 0 to 1
   */
  const smooth = (from, to, x) => { const t = clamp((x - from) / (to - from)); return t * t * (3 - 2 * t); };

  let map = new Uint8ClampedArray(0), noise = map, frame = 0, last = 0, born = 0, onScreen = true;
  /** @type {Scene} */
  let scene;
  const light = { x: 0.86, y: 0.06 };
  const aim = { ...light };

  /**
   * Loads an image.
   * @param {string} url - its address
   * @returns {Promise<Uint8ClampedArray<ArrayBuffer>>} its pixels
   */
  async function pixels(url) {
    const image = new Image();
    image.src = url;
    await image.decode();
    const sheet = new OffscreenCanvas(image.width, image.height).getContext("2d", { willReadFrequently: true });
    sheet.drawImage(image, 0, 0);
    return sheet.getImageData(0, 0, image.width, image.height).data;
  }

  /**
   * Computes the brightness of the water surface.
   * @param {number} x - column
   * @param {number} y - row
   * @returns {number} 0 to 1
   */
  function ripple(x, y) {
    /**
     * Reads the noise.
     * @param {number} i - column
     * @param {number} j - row
     * @returns {number} 0 to 1
     */
    const at = (i, j) => noise[(((j * 7) & 63) * 64 + ((i * 13) & 63)) * 4] / 255;
    const i = Math.floor(x), j = Math.floor(y);
    const u = smooth(0, 1, x - i), v = smooth(0, 1, y - j);
    return (at(i, j) * (1 - u) + at(i + 1, j) * u) * (1 - v) + (at(i, j + 1) * (1 - u) + at(i + 1, j + 1) * u) * v;
  }

  /**
   * Computes everything that only depends on the size of the hero.
   */
  function layout() {
    const { width, height } = hero.getBoundingClientRect();
    const cell = width * height > 2.2e6 ? 3 : 2;
    const w = Math.ceil(width / cell), h = Math.ceil(height / cell);
    const wide = width > 860;
    const size = wide ? Math.min(h * 1.1, w * 0.56) : Math.min(w * 0.98, h * 0.58);
    const scale = MAP.width / size;
    const left = wide ? w * 0.97 - size : (w - size) / 2;
    const top = h - (MAP.height / scale) * 0.95;
    canvas.width = w;
    canvas.height = h;
    canvas.style.width = `${w * cell}px`;
    canvas.style.height = `${h * cell}px`;
    const text = hero.querySelector(".pitch").getBoundingClientRect().bottom / height - hero.getBoundingClientRect().top / height;
    const water = new Float32Array(w * h);
    const center = (left + size * 0.5) / w;
    const rays = [[-0.62, 0.03, 0.5], [-0.4, 0.05, 0.75], [-0.14, 0.035, 0.6], [0.1, 0.055, 0.8], [0.34, 0.04, 0.5], [0.58, 0.06, 0.4]];
    for (let y = 0; y < h; y++) {
      const v = y / h;
      for (let x = 0; x < w; x++) {
        const u = x / w;
        let ray = 0;
        for (const [angle, spread, strength] of rays) {
          const offset = (u - center - (v + 0.25) * angle * 0.75) / (spread * (0.5 + v));
          ray += strength * Math.exp(-offset * offset);
        }
        const surface = clamp(1 - v / 0.17) ** 1.5 * (0.35 + 0.9 * ripple(x / 14, y / 14) ** 2);
        const glow = 0.42 * Math.exp(-(((u - center) / 0.3) ** 2) - ((v + 0.05) / 0.55) ** 2);
        const clear = wide ? smooth(0.4, 0.95, u) : smooth(text, text + 0.3, v) * 0.6;
        const dx = (x - left) / size - 0.5, dy = (y - top) / size - 0.815;
        const shade = 1 - 0.8 * smooth(0.5, 0.34, Math.hypot(dx * 1.15, dy));
        water[y * w + x] = (0.52 * ray * clamp(1 - v * 0.95) ** 1.5 + surface * 0.6 + glow) * clear * shade;
      }
    }
    const image = context.createImageData(w, h);
    scene = { w, h, text, size, scale, left, top, wide, water, image, out: new Uint32Array(image.data.buffer) };
  }

  /**
   * Tells whether the cursor covers a point of the glass.
   * @param {number} u - across
   * @param {number} v - up
   * @returns {boolean} true if it does
   */
  function covered(u, v) {
    let inside = false;
    for (let i = 0, j = 3; i < 4; j = i++) {
      const [a, b] = CURSOR[i], [c, d] = CURSOR[j];
      if (b > v !== d > v && u < ((c - a) * (v - b)) / (d - b) + a) inside = !inside;
    }
    return inside;
  }

  /**
   * Lights the helmet and dithers the picture.
   * @param {number} now - time in ms
   */
  function draw(now) {
    const { w, h, text, size, scale, left, top, wide, water, out } = scene;
    const power = still.matches ? 1 : smooth(0, 1400, now - born);
    const lightX = light.x * w, lightY = light.y * h, reach = size * 0.42;
    const [ax, ay] = MAP.across, [ux, uy] = MAP.up, det = ax * uy - ux * ay;
    const eyeX = left + MAP.window[0] / scale, eyeY = top + MAP.window[1] / scale;
    const far = Math.hypot(lightX - eyeX, lightY - eyeY) || 1;
    const lean = Math.min(0.1, far / size) / far;
    const lookX = (lightX - eyeX) * lean, lookY = (eyeY - lightY) * lean;
    for (let y = 0; y < h; y++) {
      const my = Math.floor((y - top) * scale);
      const shown = power * (wide ? 1 : smooth(text, text + 0.08, y / h));
      for (let x = 0; x < w; x++) {
        const i = y * w + x;
        let lum = water[i] * power;
        const mx = Math.floor((x - left) * scale);
        if (mx >= 0 && my >= 0 && mx < MAP.width && my < MAP.height) {
          const n = (my * MAP.width + mx) * 4, s = n + MAP.width * MAP.height * 4;
          const alpha = map[s + 2] / 255;
          if (alpha > 0.02) {
            if (map[n + 2] > 240) {
              const rx = mx - MAP.window[0], ry = my - MAP.window[1];
              if (covered((rx * uy - ry * ux) / det - lookX, (ry * ax - rx * ay) / det - lookY)) {
                out[i] = COLORS.cursor;
                continue;
              }
            }
            const nx = map[n] / 127.5 - 1, ny = map[n + 1] / 127.5 - 1;
            const nz = Math.sqrt(Math.max(0, 1 - nx * nx - ny * ny));
            let lx = lightX - x, ly = y - lightY, lz = reach;
            const length = Math.hypot(lx, ly, lz);
            lx /= length; ly /= length; lz /= length;
            const facing = Math.max(0, nx * lx + ny * ly + nz * lz);
            const shine = Math.max(0, (nx * lx + ny * ly + nz * (lz + 1)) / Math.hypot(lx, ly, lz + 1));
            const glass = map[n + 2] > 170;
            const occlusion = map[s + 1] / 255;
            const metal = map[s] / 255 + (glass ? 0 : 0.78 * facing * facing * (0.2 + 0.8 * occlusion)) + (glass ? 0.25 : 0.75) * shine ** 40;
            const tone = clamp((metal - 0.07) * 1.22) ** 1.1 * shown;
            lum = lum * (1 - alpha) + tone * alpha;
          }
        }
        out[i] = lum > (noise[((y & 63) * 64 + (x & 63)) * 4] + 2) / 258 ? COLORS.dot : COLORS.water;
      }
    }
    if (wide) bubbles(now, power);
    context.putImageData(scene.image, 0, 0);
  }

  /**
   * Draws the air beside the helmet.
   * @param {number} now - time in ms
   * @param {number} power - brightness, 0 to 1
   */
  function bubbles(now, power) {
    const { w, h, out } = scene;
    if (power < 0.5) return;
    for (const [phase, radius] of BUBBLES) {
      const rise = (phase + (still.matches ? 0 : now / 26000)) % 1;
      const r = radius * (0.6 + rise * 0.5);
      const cx = w * 0.955 + Math.sin(rise * 18 + phase * 9) * 5, cy = h * (0.98 - rise * 0.84);
      for (let y = Math.floor(cy - r - 1); y <= cy + r + 1; y++) {
        for (let x = Math.floor(cx - r - 1); x <= cx + r + 1; x++) {
          if (x < 0 || y < 0 || x >= w || y >= h) continue;
          const distance = Math.hypot(x - cx, y - cy);
          const shine = Math.hypot(x - cx + r * 0.35, y - cy + r * 0.35) < r * 0.22;
          if (distance < r + 0.5) out[y * w + x] = distance > r - 0.6 || shine ? COLORS.dot : COLORS.water;
        }
      }
    }
  }

  /**
   * Runs the picture while the hero is on screen.
   * @param {number} now - time in ms
   */
  function loop(now) {
    frame = onScreen && !document.hidden ? requestAnimationFrame(loop) : 0;
    if (now - last < 32) return;
    last = now;
    light.x += (aim.x - light.x) * 0.16;
    light.y += (aim.y - light.y) * 0.16;
    draw(now);
  }

  /**
   * Starts the picture again.
   */
  const wake = () => { frame ||= requestAnimationFrame(loop); };

  hero.addEventListener("pointermove", (event) => {
    const box = canvas.getBoundingClientRect();
    aim.x = (event.clientX - box.left) / box.width;
    aim.y = (event.clientY - box.top) / box.height;
  });

  Promise.all([pixels("helmet-map.png"), pixels("noise.png")]).then((files) => {
    [map, noise] = files;
    layout();
    born = performance.now();
    new ResizeObserver(() => { layout(); draw(performance.now()); }).observe(hero);
    new IntersectionObserver(([entry]) => { onScreen = entry.isIntersecting; if (onScreen) wake(); }).observe(hero);
    document.addEventListener("visibilitychange", wake);
    wake();
  });
})();
