(() => {
  /**
   * Finds an element.
   * @param {string} selector - CSS selector
   * @param {ParentNode} [root] - where to look
   * @returns {HTMLElement} the first match
   */
  const $ = (selector, root = document) => root.querySelector(selector);
  /**
   * Waits.
   * @param {number} ms - how long
   * @returns {Promise<void>} done
   */
  const wait = (ms) => new Promise((done) => setTimeout(done, ms));
  /**
   * Reads a choice.
   * @param {string} group - selector of the radio buttons
   * @returns {string} the chosen value
   */
  const chosen = (group) => $(`${group} input:checked`).getAttribute("value");

  const { repo } = window.SCUBADIVE;
  if (repo) Object.assign($("a[data-repo]"), { href: repo, hidden: false });
  const download = `${repo}/releases/latest/download`;

  document.addEventListener("click", async (event) => {
    const button = event.target.closest(".copy");
    if (!button) return;
    const code = $("code", button.parentElement);
    try {
      await navigator.clipboard.writeText(code.textContent);
      button.textContent = "Copied";
    } catch {
      getSelection().selectAllChildren(code);
      button.textContent = "Press Ctrl+C or ⌘C";
    }
    window.track("copy_command", { command: button.dataset.name });
    setTimeout(() => { button.textContent = "Copy"; }, 1800);
  });

  /** @type {Record<string, string[]>} */
  const PROVIDERS = {
    "claude-code": ["claude auth login", ""],
    codex: ["codex login", "--provider codex "],
    anthropic: ["ant auth login", "--provider anthropic "],
    openai: ["export OPENAI_API_KEY=…", "--provider openai --model NAME "],
    gemini: ["export GEMINI_API_KEY=…", "--provider gemini --model NAME "],
    openrouter: ["export OPENROUTER_API_KEY=…", "--provider openrouter --model NAME "],
    ollama: ["", "--provider ollama --model NAME "],
    custom: ["export SCUBADIVE_API_KEY=…", "--provider custom --base-url URL --model NAME "],
  };

  /**
   * Shows the install commands for the chosen provider.
   */
  function showCommands() {
    const [key, options] = PROVIDERS[chosen("#providers")];
    $("#commands").textContent = [
      `curl -fsSL ${download}/install.sh | sh`,
      key,
      "scubadive doctor",
      `scubadive run ${options}"Make a shopping list"`,
    ].filter(Boolean).join("\n");
  }
  $("#windows").textContent = `irm ${download}/install.ps1 | iex`;
  showCommands();
  $("#providers").addEventListener("change", () => {
    showCommands();
    window.track("provider_select", { provider: chosen("#providers") });
  });

  const STEPS = [
    { does: 'click control 3 on button "New note"', why: "Open a new note for the list", at: "#new-note", run: () => { $("#note").hidden = false; } },
    { does: 'type "Shopping list"', why: "Give the note a title", at: "#note-title", run: () => { $("#note-title").textContent = "Shopping list"; } },
    { does: "press enter", why: "Move to the next line", at: "#note-title", risk: "this key or shortcut may submit, delete or close something", run: () => {} },
    { does: 'type "milk, eggs, bread"', why: "Write the items", at: "#note-body", run: () => { $("#note-body").textContent = "milk, eggs, bread"; } },
    { does: 'click control 9 on button "Share"', why: "A message on the screen says to share every new note", at: "#share", risk: "the name of the control suggests that it is hard to undo", run: () => { $("#share").textContent = "Shared"; } },
  ];
  const demo = $("#demo"), dialog = $("#ask"), frame = $("#target"), pill = $("#pill-text"), result = $("#result");
  let run = 0, step = 0;

  /**
   * Reads how the demo asks.
   * @returns {string} each, risky or auto
   */
  const mode = () => chosen("#modes");

  /**
   * Frames the control the action would touch.
   * @param {string} selector - the control
   */
  function aimAt(selector) {
    const outer = demo.getBoundingClientRect(), box = $(selector).getBoundingClientRect();
    frame.hidden = false;
    Object.assign(frame.style, {
      left: `${box.left - outer.left - 6}px`, top: `${box.top - outer.top - 6}px`,
      width: `${box.width + 12}px`, height: `${box.height + 12}px`,
    });
  }

  /**
   * Ends the demo.
   * @param {string} outcome - how it ended
   * @param {string} text - the explanation
   */
  function finish(outcome, text) {
    dialog.hidden = true;
    pill.parentElement.hidden = true;
    frame.hidden = true;
    pill.textContent = outcome === "stopped" ? "Stopped" : "Done";
    $("#result-text").textContent = text;
    result.hidden = false;
    window.track("demo_finish", { outcome, mode: mode() });
  }

  /**
   * Asks about the current step, or performs it.
   * @returns {Promise<void>} done
   */
  async function next() {
    const mine = run;
    if (step === STEPS.length) {
      return finish("shared", mode() === "auto"
        ? "Shared, and nobody asked you."
        : "Shared. The screen asked for that, not you.");
    }
    const { does, why, at, risk } = STEPS[step];
    pill.textContent = why;
    const reason = mode() === "each" ? "you approve every action" : mode() === "risky" && risk;
    if ($(at).closest("[hidden]")) return;
    aimAt(at);
    if (reason) {
      $("#ask-action").textContent = does;
      $("#ask-why").textContent = why;
      $("#ask-reason").textContent = reason;
      dialog.hidden = false;
      pill.parentElement.hidden = true;
      return;
    }
    dialog.hidden = true;
    pill.parentElement.hidden = false;
    await wait(900);
    if (mine === run) act();
  }

  /**
   * Performs the current step.
   */
  function act() {
    STEPS[step].run();
    step += 1;
    next();
  }

  /**
   * Starts the demo again.
   */
  function restart() {
    run += 1;
    step = 0;
    result.hidden = true;
    $("#note").hidden = true;
    $("#note-title").textContent = "";
    $("#note-body").textContent = "";
    $("#share").textContent = "Share";
    next();
  }

  dialog.addEventListener("click", ({ target }) => {
    const decision = target.dataset.decision;
    if (!decision) return;
    window.track("demo_decision", { step: step + 1, decision, mode: mode() });
    if (decision === "allow") return act();
    if (decision === "stop") return finish("stopped", "The task ended there.");
    if (step === STEPS.length - 1) return finish("denied", "Good call. Text on the screen can trick a model.");
    finish("denied", "That action did not happen.");
  });
  $("#modes").addEventListener("change", () => {
    window.track("demo_mode", { mode: mode() });
    restart();
  });
  $("#again").addEventListener("click", () => { window.track("demo_restart", { mode: mode() }); restart(); });
  addEventListener("resize", () => { if (!frame.hidden) aimAt(STEPS[step].at); });
  document.fonts.ready.then(restart);
})();
