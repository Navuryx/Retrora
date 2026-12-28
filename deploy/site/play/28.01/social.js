import { loadGroup } from "./startup.js";

export function socialFriends(value) {
  if (!value || !Array.isArray(value.friends) || value.friends.length > 2000) throw new Error("The friends service returned an invalid list.");
  const identifiers = new Set();
  return value.friends.map(friend => {
    if (!friend || !/^[a-f0-9]{32}$/i.test(friend.account_id) || identifiers.has(friend.account_id.toLowerCase())
        || [friend.username, friend.display_name].some(name => typeof name !== "string" || !name.trim() || name.length > 64 || /[\u0000-\u001f\u007f]/.test(name))
        || !["accepted", "incoming", "outgoing"].includes(friend.status) || typeof friend.online !== "boolean") throw new Error("The friends service returned an invalid player.");
    identifiers.add(friend.account_id.toLowerCase());
    return { id: friend.account_id, name: friend.display_name, username: friend.username, status: friend.status, online: friend.online };
  });
}

export function socialPlayers(value) {
  if (!value || !Array.isArray(value.players) || value.players.length > 20) throw new Error("Player search returned an invalid list.");
  const identifiers = new Set();
  return value.players.map(player => {
    if (!player || !/^[a-f0-9]{32}$/i.test(player.account_id) || identifiers.has(player.account_id.toLowerCase())
        || typeof player.display_name !== "string" || !player.display_name.trim() || player.display_name.length > 64 || /[\u0000-\u001f\u007f]/.test(player.display_name)
        || typeof player.online !== "boolean" || ![null, "accepted", "incoming", "outgoing"].includes(player.friendship)) throw new Error("Player search returned an invalid player.");
    identifiers.add(player.account_id.toLowerCase());
    return { id: player.account_id, name: player.display_name, online: player.online, friendship: player.friendship };
  });
}

export function socialTagProfile(value) {
  const tags = value?.catalog?.tags, profile = value?.profile;
  if (!Array.isArray(tags) || !tags.length || tags.length > 100 || new Set(tags).size !== tags.length
      || tags.some(tag => typeof tag !== "string" || !tag.trim() || tag.length > 64 || /[\u0000-\u001f\u007f]/.test(tag))
      || !profile || !Array.isArray(profile.tags) || profile.tags.length > 3 || new Set(profile.tags).size !== profile.tags.length
      || profile.tags.some(tag => !tags.includes(tag)) || typeof profile.looking_for_party !== "boolean"
      || (profile.region !== null && (typeof profile.region !== "string" || !/^[A-Z0-9-]{1,16}$/.test(profile.region)))
      || (profile.looking_for_party && (!profile.tags.length || !profile.region))) throw new Error("The Social Tags service returned an invalid profile.");
  return { tags, profile };
}

export function socialTagMatches(value, tags) {
  if (!value || !Array.isArray(value.players) || value.players.length > 20) throw new Error("Party matching returned an invalid list.");
  const identifiers = new Set();
  return value.players.map(player => {
    if (!player || !/^[a-f0-9]{32}$/i.test(player.account_id) || identifiers.has(player.account_id.toLowerCase())
        || typeof player.display_name !== "string" || !player.display_name.trim() || player.display_name.length > 64 || /[\u0000-\u001f\u007f]/.test(player.display_name)
        || !Array.isArray(player.matching_tags) || !player.matching_tags.length || player.matching_tags.length > 3
        || new Set(player.matching_tags).size !== player.matching_tags.length || player.matching_tags.some(tag => !tags.includes(tag))) throw new Error("Party matching returned an invalid player.");
    identifiers.add(player.account_id.toLowerCase());
    return { id: player.account_id, name: player.display_name, tags: player.matching_tags };
  });
}

export function sidebarSdf(pixels, minimum, maximum) {
  if (!(pixels instanceof Uint8ClampedArray) || pixels.length % 4 || pixels.length > 512 * 512 * 4 || minimum !== 0.1 || maximum !== 0.5) throw new Error("The original Social icon mask is invalid.");
  const result = pixels.slice();
  for (let index = 0; index < result.length; index += 4) {
    const distance = Math.max(0, Math.min(1, (pixels[index] / 255 - minimum) / (maximum - minimum)));
    const alpha = Math.round(distance * distance * (3 - 2 * distance) * 255);
    result.set([255, 255, 255, alpha], index);
  }
  return result;
}

async function iconBlob(bytes, asset, name, presentation) {
  const source = new Blob([bytes], { type: "image/png" });
  if (!["add", "search"].includes(name)) return source;
  const bitmap = await createImageBitmap(source, { colorSpaceConversion: "none", premultiplyAlpha: "none" });
  try {
    if (bitmap.width !== asset.width || bitmap.height !== asset.height) throw new Error("An original Social icon has invalid dimensions.");
    const canvas = document.createElement("canvas");
    canvas.width = bitmap.width;
    canvas.height = bitmap.height;
    const context = canvas.getContext("2d", { willReadFrequently: true });
    if (!context) throw new Error("Your browser could not read the original Social icon.");
    context.drawImage(bitmap, 0, 0);
    const image = context.getImageData(0, 0, canvas.width, canvas.height);
    image.data.set(sidebarSdf(image.data, presentation.sdf_min, presentation.sdf_max));
    context.putImageData(image, 0, 0);
    const blob = await new Promise(resolve => canvas.toBlob(resolve));
    if (!blob) throw new Error("Your browser could not display the original Social icon.");
    return blob;
  } finally { bitmap.close(); }
}

export class SocialPanel {
  constructor(getAuth, getLaunch, onParty = null) {
    this.getAuth = getAuth;
    this.getLaunch = getLaunch;
    this.onParty = onParty;
    this.root = document.getElementById("party-finder");
    this.lobby = document.getElementById("lobby");
    this.generation = 0;
    this.urls = [];
    this.friends = [];
    this.party = null;
    this.partyInvites = [];
    this.busy = false;
    this.focus = null;
    this.searchGeneration = 0;
    this.searchResults = [];
    this.tagProfile = null;
    this.tagCatalog = [];
    this.tagBusy = false;
    this.tagMatchGeneration = 0;
    document.getElementById("social-search").addEventListener("submit", event => { event.preventDefault(); this.search(); });
    document.getElementById("social-query").addEventListener("input", () => this.clearSearch(false));
    document.querySelectorAll("[data-party-slot]").forEach(button => button.addEventListener("click", () => this.open()));
    document.getElementById("party-close").addEventListener("click", () => this.close());
    document.getElementById("party-dismiss").addEventListener("click", () => this.close());
    document.getElementById("social-retry").addEventListener("click", () => this.open(false));
    document.getElementById("social-looking").addEventListener("click", () => this.select("looking"));
    document.getElementById("social-tags-save").addEventListener("click", () => this.saveTags());
    document.getElementById("social-tags-refresh").addEventListener("click", () => this.findTagMatches());
    this.root.querySelectorAll("[data-social-tab]").forEach(button => button.addEventListener("click", () => this.select(button.dataset.socialTab)));
    this.root.querySelectorAll(".social-group > button[aria-expanded]").forEach(button => button.addEventListener("click", () => {
      button.setAttribute("aria-expanded", String(button.getAttribute("aria-expanded") !== "true"));
      this.renderFriends();
    }));
    addEventListener("keydown", event => this.keydown(event));
    addEventListener("storage", event => {
      if (!this.root.hidden && (event.key === null || ["retrora.access", "retrora.refresh", "retrora.user"].includes(event.key))) this.close(false);
    });
  }

  async open(rememberFocus = true) {
    const launch = this.getLaunch(), auth = this.getAuth();
    if (!launch || !auth || this.lobby.hidden) return;
    const generation = ++this.generation;
    if (rememberFocus && this.root.hidden) this.focus = document.activeElement;
    this.clearIcons();
    this.friends = [];
    this.party = null;
    this.partyInvites = [];
    this.renderFriends();
    this.tagProfile = null;
    this.tagCatalog = [];
    this.tagBusy = false;
    ++this.tagMatchGeneration;
    document.getElementById("social-tags-save").disabled = false;
    document.getElementById("social-tag-options").replaceChildren();
    document.getElementById("social-tag-matches").replaceChildren();
    document.getElementById("social-tags-status").textContent = "";
    this.root.hidden = false;
    this.lobby.inert = true;
    this.select("social");
    const status = document.getElementById("social-status"), retry = document.getElementById("social-retry");
    status.textContent = "Loading…";
    retry.hidden = true;
    const current = () => generation === this.generation && this.getLaunch() === launch && this.getAuth() === auth && !this.root.hidden;
    try {
      if (!launch.manifest.social_presentation) throw new Error("The original Social files are unavailable. Reload the lobby.");
      await loadGroup(launch.manifest, "social_assets", new URL("./", import.meta.url), launch.cache, launch.signal, () => {});
      const presentation = launch.manifest.social_presentation;
      for (const [name, id] of Object.entries(launch.manifest.social_icons)) {
        const blob = await iconBlob(launch.cache.get(id), launch.manifest.assets.get(id), name, presentation);
        if (!current()) return;
        const url = URL.createObjectURL(blob);
        this.urls.push(url);
        this.root.querySelectorAll(`[data-social-icon="${name}"]`).forEach(node => { node.style.maskImage = `url("${url}")`; });
      }
      if (!current()) return;
      this.root.dataset.iconsReady = "true";
      if (launch.authenticated) {
        const [friendsPayload, partyPayload] = await Promise.all([
          auth.authorized("/api/v1/friends"),
          auth.authorized("/api/v1/party").catch(() => null),
        ]);
        if (!current()) return;
        this.friends = socialFriends(friendsPayload);
        if (partyPayload) {
          this.party = partyPayload.party || null;
          this.partyInvites = Array.isArray(partyPayload.invites) ? partyPayload.invites : [];
          this.onParty?.(this.party);
        }
      }
      status.textContent = "";
      this.renderFriends();
    } catch (error) {
      if (!current()) return;
      status.textContent = error.message || "Social could not load. Please try again.";
      retry.hidden = false;
    }
  }

  async friendAction(targetId, action) {
    const launch = this.getLaunch(), auth = this.getAuth();
    if (this.busy || !launch?.authenticated || !auth) return;
    this.busy = true;
    const statusId = this.root.dataset.socialPage === "find" ? "social-search-status" : this.root.dataset.socialPage === "looking" ? "social-tags-status" : "social-status";
    const status = document.getElementById(statusId);
    status.textContent = "Updating…";
    try {
      const updated = socialFriends(await auth.authorized("/api/v1/friends/" + encodeURIComponent(targetId), {
        method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ action }),
      }));
      this.friends = updated;
      if (action === "request") {
        this.searchResults = this.searchResults.map(item => item.id === targetId ? { ...item, friendship: "outgoing" } : item);
      }
      status.textContent = action === "request" ? "Friend request sent." : "";
      this.renderFriends();
    } catch (error) {
      status.textContent = error.message || "Could not update friends.";
    } finally {
      this.busy = false;
    }
  }

  async partyAction(payload) {
    const launch = this.getLaunch(), auth = this.getAuth();
    if (this.busy || !launch?.authenticated || !auth) return;
    this.busy = true;
    const status = document.getElementById("social-status");
    status.textContent = "Updating party…";
    try {
      const updated = await auth.authorized("/api/v1/party", {
        method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(payload),
      });
      this.party = updated.party || null;
      this.partyInvites = Array.isArray(updated.invites) ? updated.invites : [];
      this.onParty?.(this.party);
      status.textContent = payload.action === "invite" ? "Party invite sent." : "";
      this.renderFriends();
    } catch (error) {
      status.textContent = error.message || "Party action could not be completed.";
    } finally {
      this.busy = false;
    }
  }

  select(page) {
    if (!["social", "looking", "find"].includes(page)) return;
    this.clearSearch();
    this.root.dataset.socialPage = page;
    document.getElementById("social-title").textContent = { social: "SOCIAL", looking: "LOOKING FOR PARTY", find: "ADD FRIENDS" }[page];
    this.root.querySelectorAll("[data-social-tab]").forEach(button => button.setAttribute("aria-selected", String(button.dataset.socialTab === page)));
    document.getElementById("social-friends").hidden = page !== "social";
    document.getElementById("social-tags").hidden = page !== "looking";
    document.getElementById("social-find").hidden = page !== "find";
    document.getElementById("social-search").hidden = page !== "find";
    document.getElementById("social-query").disabled = !this.getLaunch()?.authenticated;
    if (page === "find" && !this.getLaunch()?.authenticated) document.getElementById("social-search-status").textContent = "Sign in to find players.";
    if (page === "looking") void this.loadTags();
    this.root.querySelector(`[data-social-tab="${page}"]`)?.focus({ preventScroll: true });
  }

  async loadTags() {
    const launch = this.getLaunch(), auth = this.getAuth(), generation = this.generation;
    const status = document.getElementById("social-tags-status");
    if (!launch?.authenticated || !auth) { status.textContent = "Sign in to manage Social Tags."; return; }
    if (this.tagProfile || this.tagBusy) return;
    this.tagBusy = true;
    status.textContent = "Loading Social Tags…";
    try {
      const result = socialTagProfile(await auth.authorized("/api/v1/social/profile"));
      if (generation !== this.generation || this.root.hidden || this.getAuth() !== auth) return;
      this.tagProfile = result.profile;
      this.tagCatalog = result.tags;
      this.renderTags();
      status.textContent = "";
      if (result.profile.looking_for_party) void this.findTagMatches();
    } catch (error) {
      if (generation === this.generation && !this.root.hidden) status.textContent = error.message || "Social Tags could not load.";
    } finally {
      if (generation === this.generation) this.tagBusy = false;
    }
  }

  renderTags() {
    const options = document.getElementById("social-tag-options");
    options.replaceChildren(...this.tagCatalog.map(tag => {
      const label = document.createElement("label"), input = document.createElement("input"), name = document.createElement("span");
      label.className = "social-tag-option";
      input.type = "checkbox";
      input.value = tag;
      input.checked = this.tagProfile.tags.includes(tag);
      name.textContent = tag;
      label.append(input, name);
      return label;
    }));
    const region = document.getElementById("social-region");
    if (this.tagProfile.region && ![...region.options].some(option => option.value === this.tagProfile.region)) {
      const option = document.createElement("option");
      option.value = this.tagProfile.region;
      option.textContent = this.tagProfile.region;
      region.append(option);
    }
    region.value = this.tagProfile.region || "EU";
    document.getElementById("social-looking-enabled").checked = this.tagProfile.looking_for_party;
  }

  async saveTags() {
    const auth = this.getAuth(), launch = this.getLaunch(), generation = this.generation;
    if (!this.tagProfile || this.tagBusy || !auth || !launch?.authenticated || this.root.hidden) return;
    const status = document.getElementById("social-tags-status");
    const tags = [...document.querySelectorAll("#social-tag-options input:checked")].map(input => input.value);
    const looking_for_party = document.getElementById("social-looking-enabled").checked;
    const region = document.getElementById("social-region").value;
    if (tags.length > 3 || (looking_for_party && !tags.length)) { status.textContent = "Choose up to three tags, including at least one to look for a party."; return; }
    this.tagBusy = true;
    document.getElementById("social-tags-save").disabled = true;
    status.textContent = "Saving Social Tags…";
    try {
      const result = socialTagProfile(await auth.authorized("/api/v1/social/profile", {
        method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify({ tags, looking_for_party, region }),
      }));
      if (generation !== this.generation || this.root.hidden || this.getAuth() !== auth) return;
      this.tagProfile = result.profile;
      this.tagCatalog = result.tags;
      this.renderTags();
      document.getElementById("social-tag-matches").replaceChildren();
      status.textContent = "Social Tags saved.";
      if (looking_for_party) void this.findTagMatches();
    } catch (error) {
      if (generation === this.generation && !this.root.hidden) status.textContent = error.message || "Social Tags could not be saved.";
    } finally {
      if (generation === this.generation) {
        this.tagBusy = false;
        document.getElementById("social-tags-save").disabled = false;
      }
    }
  }

  async findTagMatches() {
    const auth = this.getAuth(), launch = this.getLaunch(), generation = this.generation, profile = this.tagProfile;
    if (!profile || !auth || !launch?.authenticated || this.root.hidden) return;
    const matchGeneration = ++this.tagMatchGeneration;
    const status = document.getElementById("social-tags-status"), container = document.getElementById("social-tag-matches");
    if (!profile.looking_for_party) { status.textContent = "Save at least one tag and enable Looking for Party first."; return; }
    status.textContent = "Finding players…";
    try {
      const players = socialTagMatches(await auth.authorized("/api/v1/social/party-finder"), profile.tags);
      if (generation !== this.generation || matchGeneration !== this.tagMatchGeneration || this.root.hidden || this.getAuth() !== auth || this.tagProfile !== profile) return;
      container.replaceChildren(...players.map(player => {
        const row = document.createElement("div"), name = document.createElement("strong"), tags = document.createElement("span"), button = document.createElement("button");
        row.className = "social-tag-match";
        name.textContent = player.name;
        tags.textContent = player.tags.join(" · ");
        button.type = "button";
        button.textContent = "Add Friend";
        button.addEventListener("click", () => this.friendAction(player.id, "request"));
        row.append(name, tags, button);
        return row;
      }));
      status.textContent = players.length ? `${players.length} matching players online.` : "No matching players online in this region yet.";
    } catch (error) {
      if (generation === this.generation && matchGeneration === this.tagMatchGeneration && !this.root.hidden && this.tagProfile === profile) status.textContent = error.message || "Party matching could not load.";
    }
  }

  clearSearch(clearInput = true) {
    ++this.searchGeneration;
    this.searchResults = [];
    if (clearInput) document.getElementById("social-query").value = "";
    document.getElementById("social-search-status").textContent = "";
    document.getElementById("social-search-results").hidden = true;
    this.renderPlayers("social-search-results", []);
  }

  async search() {
    const launch = this.getLaunch(), auth = this.getAuth(), query = document.getElementById("social-query").value.trim();
    if (this.root.hidden || this.root.dataset.socialPage !== "find" || !launch?.authenticated || !auth) return;
    this.clearSearch(false);
    const status = document.getElementById("social-search-status");
    if ([...query].length < 2 || [...query].length > 64 || /[\u0000-\u001f\u007f]/.test(query)) { status.textContent = "Enter between 2 and 64 characters of a player name."; return; }
    const generation = this.searchGeneration;
    const current = () => generation === this.searchGeneration && this.getLaunch() === launch && this.getAuth() === auth && !this.root.hidden && this.root.dataset.socialPage === "find";
    status.textContent = "Searching for users…";
    try {
      const players = socialPlayers(await auth.authorized("/api/v1/social/players?query=" + encodeURIComponent(query)));
      if (!current()) return;
      this.searchResults = players;
      this.renderPlayers("social-search-results", players);
      document.getElementById("social-search-results").hidden = false;
      status.textContent = "";
    } catch (error) {
      if (current()) status.textContent = error.message || "Search failed. Please try again.";
    }
  }

  renderPlayers(id, players) {
    const group = document.getElementById(id), list = group.querySelector("[data-social-list]");
    group.querySelector("[data-social-count]").textContent = String(players.length);
    list.hidden = group.querySelector("button").getAttribute("aria-expanded") !== "true";
    list.replaceChildren(...players.map(player => {
      const row = document.createElement("div");
      row.className = "social-friend-row";
      const name = document.createElement("span");
      name.className = "social-friend";
      name.textContent = player.name;
      const actions = document.createElement("div");
      actions.className = "social-friend-actions";
      if (id === "social-invites") {
        for (const [action, label] of [["accept", "Accept"], ["reject", "Decline"]]) {
          const btn = document.createElement("button");
          btn.type = "button";
          btn.textContent = label;
          btn.addEventListener("click", () => this.friendAction(player.id, action));
          actions.append(btn);
        }
      } else if (id === "social-search-results" && player.friendship === null) {
        const btn = document.createElement("button");
        btn.type = "button";
        btn.textContent = "Add Friend";
        btn.addEventListener("click", () => this.friendAction(player.id, "request"));
        actions.append(btn);
      } else if (id === "social-search-results" && player.friendship) {
        const tag = document.createElement("span");
        tag.className = "social-tag-pill";
        tag.textContent = player.friendship === "accepted" ? "Friend" : "Pending";
        actions.append(tag);
      }
      row.append(name, actions);
      return row;
    }));
  }

  renderPartySection() {
    const group = document.getElementById("social-party-group");
    if (!group) return;
    const members = this.party?.members || [];
    const total = members.length + this.partyInvites.length;
    group.querySelector("[data-social-count]").textContent = String(members.length || 1);
    const list = group.querySelector("[data-social-list]");
    list.hidden = group.querySelector("button").getAttribute("aria-expanded") !== "true";
    list.replaceChildren();
    if (!this.getLaunch()?.authenticated) {
      const note = document.createElement("p");
      note.className = "social-friend";
      note.textContent = "Sign in to create or join a party.";
      list.append(note);
      return;
    }
    for (const invite of this.partyInvites) {
      const row = document.createElement("div");
      row.className = "social-friend-row";
      const label = document.createElement("span");
      label.className = "social-friend";
      label.textContent = `Invite from ${invite.from}`;
      const actions = document.createElement("div");
      actions.className = "social-friend-actions";
      for (const [action, text] of [["accept", "Join"], ["decline", "Decline"]]) {
        const btn = document.createElement("button");
        btn.type = "button";
        btn.textContent = text;
        btn.disabled = action === "accept" && Boolean(this.party);
        btn.addEventListener("click", () => this.partyAction({ action, party_id: invite.party_id }));
        actions.append(btn);
      }
      row.append(label, actions);
      list.append(row);
    }
    for (const member of members) {
      const row = document.createElement("div");
      row.className = "social-friend-row";
      const label = document.createElement("span");
      label.className = "social-friend";
      label.textContent = `${member.name}${member.account_id === this.party.owner_id ? " (Leader)" : ""}`;
      row.append(label);
      list.append(row);
    }
    const controls = document.createElement("div");
    controls.className = "social-friend-row";
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = this.party ? "Leave Party" : "Create Party";
    button.addEventListener("click", () => this.partyAction({ action: this.party ? "leave" : "create" }));
    controls.append(button);
    list.append(controls);
    void total;
  }

  renderFriends() {
    this.renderPartySection();
    const accepted = this.friends.filter(friend => friend.status === "accepted");
    for (const [name, friends] of [["online", accepted.filter(friend => friend.online)], ["away", []], ["offline", accepted.filter(friend => !friend.online)], ["blocked", []]]) {
      const group = document.getElementById(`social-${name}`);
      group.querySelector("[data-social-count]").textContent = ["away", "blocked"].includes(name) ? "--" : String(friends.length);
      const list = group.querySelector("[data-social-list]");
      list.hidden = group.querySelector("button").getAttribute("aria-expanded") !== "true";
      list.replaceChildren(...friends.map(friend => {
        const row = document.createElement("div");
        row.className = "social-friend-row";
        const label = document.createElement("span");
        label.className = "social-friend";
        label.textContent = friend.name;
        const actions = document.createElement("div");
        actions.className = "social-friend-actions";
        const invite = document.createElement("button");
        invite.type = "button";
        invite.textContent = "Invite";
        invite.disabled = Boolean(this.party && this.party.members?.length >= 4);
        invite.addEventListener("click", () => this.partyAction({ action: "invite", target: friend.username || friend.id }));
        const remove = document.createElement("button");
        remove.type = "button";
        remove.textContent = "Remove";
        remove.addEventListener("click", () => this.friendAction(friend.id, "remove"));
        actions.append(invite, remove);
        row.append(label, actions);
        return row;
      }));
    }
    document.getElementById("social-empty").hidden = accepted.some(friend => friend.online) || document.querySelector("#social-online > button").getAttribute("aria-expanded") !== "true";
    this.renderPlayers("social-invites", this.friends.filter(friend => friend.status === "incoming"));
    this.renderPlayers("social-search-results", this.searchResults);
  }

  keydown(event) {
    if (this.root.hidden) return;
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopImmediatePropagation();
      if (!event.repeat) this.close();
    } else if (event.key === "Tab") {
      const buttons = [...this.root.querySelectorAll("button:not(:disabled), input:not(:disabled), select:not(:disabled), summary")].filter(node => node.getClientRects().length);
      const first = buttons[0], last = buttons.at(-1);
      if (event.shiftKey && document.activeElement === first) { event.preventDefault(); last?.focus(); }
      else if (!event.shiftKey && document.activeElement === last) { event.preventDefault(); first?.focus(); }
    }
  }

  clearIcons() {
    this.root.querySelectorAll("[data-social-icon]").forEach(node => { node.style.maskImage = ""; });
    this.urls.forEach(url => URL.revokeObjectURL(url));
    this.urls = [];
    delete this.root.dataset.iconsReady;
  }

  close(restoreFocus = true) {
    ++this.generation;
    ++this.tagMatchGeneration;
    this.tagBusy = false;
    document.getElementById("social-tags-save").disabled = false;
    this.clearSearch();
    this.root.hidden = true;
    this.lobby.inert = false;
    this.friends = [];
    this.renderFriends();
    this.clearIcons();
    if (restoreFocus && this.focus?.isConnected && !this.focus.disabled) this.focus.focus({ preventScroll: true });
    this.focus = null;
  }
}
