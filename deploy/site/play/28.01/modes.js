const sizes = ["solo", "duo", "trio", "squad"];
const names = { solo: "Solo", duo: "Duos", trio: "Trios", squad: "Squads" };

export class LobbyModes {
  constructor(storage = null) {
    try { this.storage = storage || globalThis.localStorage; } catch { this.storage = null; }
    this.user = null;
    this.size = "squad";
    this.fill = false;
    this.zeroBuild = false;
    this.ranked = false;
  }

  restore(user) {
    this.user = typeof user === "string" ? user : null;
    this.size = "squad";
    this.fill = false;
    this.zeroBuild = false;
    this.ranked = false;
    try {
      const saved = JSON.parse(this.storage?.getItem(this.key()) || "null");
      if (saved?.schema === 1 && sizes.includes(saved.size) && typeof saved.fill === "boolean"
          && (saved.zeroBuild === undefined || typeof saved.zeroBuild === "boolean")) {
        this.size = saved.size;
        this.fill = saved.size !== "solo" && saved.fill;
        this.zeroBuild = saved.zeroBuild === true;
        this.ranked = saved.size === "solo" && saved.ranked === true;
      }
    } catch {}
  }

  key() {
    return `retrora.winterfest.lobby-mode.${encodeURIComponent(this.user || "")}`;
  }

  select(size) {
    if (!sizes.includes(size)) throw new Error("Choose Solo, Duos, Trios or Squads.");
    this.size = size;
    if (size !== "solo") this.ranked = false;
    if (size === "solo") this.fill = false;
    this.save();
  }

  selectExperience(zeroBuild, ranked) {
    this.zeroBuild = zeroBuild;
    this.ranked = ranked;
    if (ranked) {
      this.size = "solo";
      this.fill = false;
    }
    this.save();
  }

  toggleFill() {
    if (this.size === "solo") return;
    this.fill = !this.fill;
    this.save();
  }

  toggleZeroBuild() {
    this.zeroBuild = !this.zeroBuild;
    this.save();
  }

  toggleRanked() {
    this.ranked = !this.ranked;
    if (this.ranked) {
      this.size = "solo";
      this.fill = false;
    }
    this.save();
  }

  save() {
    if (!this.user) return;
    try {
      const payload = { schema: 1, size: this.size, fill: this.fill };
      if (this.zeroBuild) payload.zeroBuild = true;
      if (this.ranked) payload.ranked = true;
      this.storage?.setItem(this.key(), JSON.stringify(payload));
    } catch {}
  }

  get label() {
    return `${names[this.size]} - ${this.fill ? "Fill" : "No Fill"}`;
  }

  get experienceLabel() {
    return this.zeroBuild ? "ZERO BUILD" : "BATTLE ROYALE";
  }
}

export class ModePanel {
  constructor(onChange = null) {
    this.state = new LobbyModes();
    this.onChange = onChange;
    this.root = document.getElementById("mode-selection");
    this.opener = document.getElementById("lobby-mode");
    this.opener.addEventListener("click", () => this.open());
    document.getElementById("mode-close").addEventListener("click", () => this.close());
    document.getElementById("mode-dismiss").addEventListener("click", () => this.close());
    document.getElementById("mode-fill").addEventListener("click", () => { this.state.toggleFill(); this.render(); this.onChange?.(this.state); });
    document.getElementById("mode-build")?.addEventListener("click", () => { this.state.toggleZeroBuild(); this.render(); this.onChange?.(this.state); });
    document.getElementById("mode-ranked").addEventListener("click", () => { this.state.toggleRanked(); this.render(); this.onChange?.(this.state); });
    this.root.addEventListener("click", event => {
      const button = event.target.closest("button[data-mode-size]");
      if (!button || !this.root.contains(button)) return;
      this.state.select(button.dataset.modeSize);
      this.render();
      this.onChange?.(this.state);
      this.close();
    });
  }

  restore(user) {
    this.close(false);
    this.state.restore(user);
    this.render();
    this.onChange?.(this.state);
  }

  selectExperience(zeroBuild, ranked) {
    this.state.selectExperience(zeroBuild, ranked);
    this.render();
    this.onChange?.(this.state);
  }

  render() {
    document.getElementById("lobby-mode-label").textContent = this.state.label.toUpperCase();
    const experience = document.getElementById("lobby-experience");
    if (experience) experience.textContent = this.state.experienceLabel;
    const modeTitle = document.getElementById("mode-title");
    if (modeTitle) modeTitle.textContent = this.state.experienceLabel;
    const buildBtn = document.getElementById("mode-build");
    if (buildBtn) {
      buildBtn.setAttribute("aria-pressed", String(this.state.zeroBuild));
      const strong = buildBtn.querySelector("strong");
      if (strong) strong.textContent = this.state.zeroBuild ? "Zero Build" : "Battle Royale";
    }
    const fill = document.getElementById("mode-fill");
    const ranked = document.getElementById("mode-ranked");
    ranked.setAttribute("aria-pressed", String(this.state.ranked));
    ranked.querySelector("strong").textContent = this.state.ranked ? "On · Solo" : "Off";
    document.getElementById("lobby-ranked-status").textContent = this.state.ranked ? "RANKED: ON" : "RANKED: OFF";
    fill.disabled = this.state.size === "solo";
    fill.setAttribute("aria-pressed", String(this.state.fill));
    fill.querySelector("strong").textContent = this.state.fill ? "Fill" : "No Fill";
    for (const button of this.root.querySelectorAll("button[data-mode-size]"))
      button.setAttribute("aria-pressed", String(button.dataset.modeSize === this.state.size));
  }

  open() {
    if (document.body.dataset.state !== "lobby" || document.getElementById("lobby").inert) return;
    this.render();
    this.root.hidden = false;
    document.getElementById("lobby").inert = true;
    this.root.querySelector('button[data-mode-size][aria-pressed="true"]').focus();
  }

  close(restoreFocus = true) {
    const wasOpen = !this.root.hidden;
    this.root.hidden = true;
    if (wasOpen) document.getElementById("lobby").inert = false;
    if (wasOpen && restoreFocus) this.opener.focus();
  }
}
