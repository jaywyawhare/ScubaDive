(() => {
  /**
   * Finds an element.
   * @param {string} id - its id
   * @returns {HTMLElement} the element
   */
  const $ = (id) => document.getElementById(id);
  const secret = location.hash.slice(1) || sessionStorage.getItem("secret") || "";
  if (location.hash) {
    sessionStorage.setItem("secret", secret);
    history.replaceState(null, "", location.pathname);
  }
  /** @type {{ success: boolean, text: string } | null} */
  let result = null;
  /** @type {any} */
  let view = {};

  /**
   * Calls the computer.
   * @param {string} path - what to get
   * @param {unknown} [said] - an answer to send
   * @returns {Promise<Response>} the reply
   */
  const call = (path, said) =>
    fetch(path, {
      method: said === undefined ? "GET" : "POST",
      body: said === undefined ? undefined : JSON.stringify(said),
      headers: { authorization: `Bearer ${secret}` },
      cache: "no-store",
    });

  /**
   * Sends an answer, then shows the new state.
   * @param {unknown} said - "Allow", "Deny", "Stop" or { Text }
   * @returns {Promise<void>} done
   */
  const say = async (said) => {
    await call("/say", said);
    await refresh();
  };

  /**
   * Shows the state.
   * @param {any} next - what the computer reports
   */
  const show = (next) => {
    view = next;
    if (view.running) result = null;
    if (view.result) result = view.result;
    $("dot").className = view.running ? "on" : "";
    $("status").textContent = view.running ? view.status : result ? "Done" : "Ready";
    const card = view.approve
      ? { title: view.approve.action, detail: `${view.approve.why ? `The model says: ${view.approve.why}\n` : ""}Asking because ${view.approve.reason}.` }
      : view.question
        ? { title: view.question, detail: "Answer below." }
        : result && { title: result.text, detail: "" };
    $("card").hidden = !card;
    if (card) {
      $("title").textContent = card.title;
      $("title").className = result && !view.approve && !view.question && !result.success ? "problem" : "";
      $("detail").textContent = card.detail;
    }
    $("choices").hidden = !view.approve;
    $("stop").hidden = !view.running;
    /** @type {HTMLInputElement} */ ($("text")).placeholder = view.question ? "Your answer" : view.running ? "Tell it something" : "What should I do?";
  };

  /**
   * Reads the state once.
   * @returns {Promise<void>} done
   */
  const refresh = async () => {
    try {
      const reply = await call("/state");
      if (reply.status === 401) return show({ running: false, result: { success: false, text: "Scan the code on your computer again." } });
      show(await reply.json());
    } catch {
      $("status").textContent = "Not connected";
    }
  };

  /**
   * Reads the state every second.
   * @returns {Promise<void>} never
   */
  const follow = async () => {
    for (;;) {
      await refresh();
      await new Promise((done) => setTimeout(done, 1000));
    }
  };

  /**
   * Shows the screen while the page is visible.
   * @returns {Promise<void>} never
   */
  const watch = async () => {
    const shot = /** @type {HTMLImageElement} */ ($("shot"));
    for (;;) {
      let wait = 2000;
      if (!document.hidden) {
        try {
          const reply = await call("/screen");
          if (reply.ok) {
            const old = shot.src;
            shot.src = URL.createObjectURL(await reply.blob());
            await shot.decode().catch(() => {});
            if (old) URL.revokeObjectURL(old);
            wait = view.running ? 300 : 1500;
          }
        } catch {}
      }
      await new Promise((done) => setTimeout(done, wait));
    }
  };

  $("form").addEventListener("submit", (event) => {
    event.preventDefault();
    const input = /** @type {HTMLInputElement} */ ($("text"));
    const text = input.value.trim();
    if (!text) return;
    input.value = "";
    input.blur();
    say({ Text: text });
  });
  $("allow").addEventListener("click", () => say("Allow"));
  $("deny").addEventListener("click", () => say("Deny"));
  $("stop").addEventListener("click", () => say("Stop"));
  follow();
  watch();
})();
