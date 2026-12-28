import { defaultGraphicsQuality, webportSettingsKey } from "../frontend.js?v=c0eb24b2cea9";

const key = webportSettingsKey("28.01");
const qualities = ["low", "medium", "high"];
const difficulties = ["easy", "normal", "hard", "normal_pro", "fnc_pro", "mixed"];

export function readMatchSettings(storage) {
  try {
    const value = JSON.parse((storage ?? globalThis.localStorage).getItem(key) || "{}");
    return value && typeof value === "object" && !Array.isArray(value) ? value : {};
  } catch {
    return {};
  }
}

export function bindMatchSettings(canOpen, onSave) {
  const dialog = document.getElementById("winterfest-settings");
  const form = document.getElementById("winterfest-settings-form");
  const opener = document.getElementById("lobby-settings-open");
  const status = document.getElementById("winterfest-settings-status");
  const { connection, quality, bots, botCount, botDifficulty } = form.elements;

  function updateControls() {
    bots.disabled = connection.value !== "offline";
    botCount.disabled = bots.disabled || !bots.checked;
    botDifficulty.disabled = botCount.disabled;
    status.textContent = "";
  }

  opener.addEventListener("click", () => {
    if (!canOpen() || dialog.open) return;
    const saved = readMatchSettings();
    const touch = matchMedia("(pointer: coarse), (hover: none)").matches || (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1);
    connection.value = saved.offline === true ? "offline" : "online";
    quality.value = qualities.includes(saved.quality) ? saved.quality : defaultGraphicsQuality(touch);
    bots.checked = saved.bots !== false;
    botCount.value = Number.isFinite(saved.botCount) ? Math.round(Math.max(0, Math.min(99, saved.botCount))) : 24;
    botDifficulty.value = difficulties.includes(saved.botDifficulty) ? saved.botDifficulty : "mixed";
    updateControls();
    dialog.showModal();
  });

  form.addEventListener("input", updateControls);
  document.getElementById("winterfest-settings-back").addEventListener("click", () => dialog.close());
  form.addEventListener("submit", event => {
    event.preventDefault();
    try {
      localStorage.setItem(key, JSON.stringify({
        ...readMatchSettings(),
        offline: connection.value === "offline",
        quality: quality.value,
        bots: bots.checked,
        botCount: Number.isFinite(botCount.valueAsNumber) ? Math.round(Math.max(0, Math.min(99, botCount.valueAsNumber))) : 24,
        botDifficulty: botDifficulty.value,
      }));
      onSave();
      status.textContent = "Saved for Chapter 5.";
    } catch {
      status.textContent = "Browser storage is unavailable. Your settings could not be saved.";
    }
  });
  dialog.addEventListener("close", () => { if (canOpen() && opener.offsetParent !== null) opener.focus(); });
}
