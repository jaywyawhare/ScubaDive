(() => {
  const { umamiId, umamiScript } = window.SCUBADIVE;
  /** @type {Parameters<Track>[]} */
  const waiting = [];

  /**
   * Sends an event to Umami, or holds it until Umami has loaded.
   * @param {string} name - the event
   * @param {Record<string, string | number>} data - its details
   */
  window.track = (name, data) => {
    if (window.umami) window.umami.track(name, data);
    else if (umamiId && waiting.length < 50) waiting.push([name, data]);
  };

  if (umamiId) {
    const script = document.createElement("script");
    script.src = umamiScript;
    script.defer = true;
    Object.assign(script.dataset, { websiteId: umamiId, performance: "true", errors: "true", doNotTrack: "true" });
    script.onload = () => waiting.splice(0).forEach((event) => window.track(...event));
    document.head.append(script);
  }

  document.addEventListener("click", (event) => {
    const link = event.target.closest("a[href]");
    if (link) window.track("link_click", { label: link.textContent.trim().slice(0, 80), to: link.getAttribute("href") });
  });

  const sections = new IntersectionObserver((entries) => {
    for (const { isIntersecting, target } of entries) {
      if (!isIntersecting) continue;
      sections.unobserve(target);
      window.track("section_view", { section: target.id });
    }
  }, { rootMargin: "-40% 0px -40% 0px" });
  document.querySelectorAll("section[id]").forEach((section) => sections.observe(section));

  const depths = [25, 50, 75, 100];
  addEventListener("scroll", () => {
    const seen = ((scrollY + innerHeight + 2) / document.documentElement.scrollHeight) * 100;
    while (depths.length && seen >= depths[0]) window.track("scroll_depth", { percent: depths.shift() });
  }, { passive: true });

  let visibleSince = document.hidden ? null : performance.now();
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) {
      visibleSince = performance.now();
    } else if (visibleSince !== null) {
      window.track("time_on_page", { seconds: Math.round((performance.now() - visibleSince) / 1000) });
      visibleSince = null;
    }
  });
})();
