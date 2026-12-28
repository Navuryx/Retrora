export const APOLLO_MODES = [
  { id: "Playlist_DefaultSolo", title: "Battle Royale — Solo", group: "Battle Royale", maxParty: 1, description: "Classic Apollo island · 100 Agents" },
  { id: "Playlist_DefaultDuo", title: "Battle Royale — Duos", group: "Battle Royale", maxParty: 2, description: "Teams of 2 · Apollo island" },
  { id: "Playlist_Trios", title: "Battle Royale — Trios", group: "Battle Royale", maxParty: 3, description: "Teams of 3 · Apollo island" },
  { id: "Playlist_DefaultSquad", title: "Battle Royale — Squads", group: "Battle Royale", maxParty: 4, description: "Teams of 4 · Apollo island" },
  { id: "Playlist_Respawn_24", title: "Team Rumble", group: "LTM", maxParty: 4, description: "Respawn battle · Two teams" },
  { id: "Playlist_PlaygroundV2", title: "Creative", group: "Creative", maxParty: 4, description: "Build and explore your island" },
];

export function modeStorageKey(userId) {
  const safe = /^[a-f0-9]{32}$/i.test(String(userId || "")) ? String(userId).toLowerCase() : "guest";
  return `retrora.ch2s2.lobby-mode.${safe}`;
}

export function loadApolloMode(userId, storage = globalThis.localStorage) {
  try {
    const raw = storage?.getItem(modeStorageKey(userId));
    const found = APOLLO_MODES.find(mode => mode.id === raw);
    if (found) return found;
  } catch {}
  return APOLLO_MODES[0];
}

export function saveApolloMode(userId, modeId, storage = globalThis.localStorage) {
  const found = APOLLO_MODES.find(mode => mode.id === modeId) || APOLLO_MODES[0];
  try {
    storage?.setItem(modeStorageKey(userId), found.id);
  } catch {}
  return found;
}
