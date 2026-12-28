import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { sidebarSdf, socialFriends, socialPlayers, socialTagMatches, socialTagProfile } from "../winterfest/social.js";
import { validateManifest } from "../winterfest/startup.js";

const original = JSON.parse(readFileSync(new URL("../winterfest/startup.json", import.meta.url)));

test("Social Tags accepts the full catalog and validates saved profiles and party matches", () => {
  const tags = Array.from({ length: 62 }, (_, index) => `Tag ${index}`);
  const profile = { tags: [tags[0], tags[1]], looking_for_party: true, region: "EU" };
  assert.equal(socialTagProfile({ catalog: { tags }, profile }).tags.length, 62);
  assert.throws(() => socialTagProfile({ catalog: { tags }, profile: { ...profile, tags: tags.slice(0, 4) } }), /invalid/);
  assert.throws(() => socialTagProfile({ catalog: { tags }, profile: { ...profile, region: "../EU" } }), /invalid/);
  assert.throws(() => socialTagProfile({ catalog: { tags: [...tags, tags[0]] }, profile }), /invalid/);
  const player = { account_id: "a".repeat(32), display_name: "Player <name>", matching_tags: [tags[0]] };
  assert.equal(socialTagMatches({ players: [player] }, profile.tags)[0].name, "Player <name>");
  assert.throws(() => socialTagMatches({ players: [{ ...player, matching_tags: [tags[2]] }] }, profile.tags), /invalid/);
  assert.throws(() => socialTagMatches({ players: [player, player] }, profile.tags), /invalid/);
});

test("Social search bounds public results and rejects duplicate or unsafe records", () => {
  const player = { account_id: "a".repeat(32), display_name: "Player <name>", online: false, friendship: null };
  assert.equal(socialPlayers({ players: [player] })[0].name, "Player <name>");
  for (const mutate of [value => { value.friendship = "admin"; }, value => { value.display_name = "\u0000name"; }, value => { value.online = 1; }, value => { value.account_id = "invalid"; }]) {
    const value = { ...player };
    mutate(value);
    assert.throws(() => socialPlayers({ players: [value] }), /invalid/);
  }
  assert.throws(() => socialPlayers({ players: [player, { ...player, account_id: "A".repeat(32) }] }), /invalid/);
  assert.throws(() => socialPlayers({ players: Array(21).fill(player) }), /invalid/);
});

test("Social validates account friends without treating pending requests as accepted", () => {
  const friend = { account_id: "1".repeat(32), username: "SnowPlayer", display_name: "Snow <Player>", status: "accepted", online: true };
  const friends = socialFriends({ friends: [friend, { ...friend, account_id: "2".repeat(32), status: "incoming" }] });
  assert.equal(friends[0].name, "Snow <Player>");
  assert.equal(friends.filter(value => value.status === "accepted").length, 1);
  for (const change of [value => { value.online = "true"; }, value => { value.display_name = "x".repeat(65); }, value => { value.username = "\u0000player"; }, value => { value.status = "unknown"; }, value => { value.account_id = "../player"; }]) {
    const value = { ...friend };
    change(value);
    assert.throws(() => socialFriends({ friends: [value] }), /invalid/);
  }
  assert.throws(() => socialFriends({ friends: [friend, { ...friend }] }), /invalid/);
  assert.throws(() => socialFriends({ friends: Array(2001).fill(friend) }), /invalid/);
});

test("Social distance-field icons read the original red channel without changing source pixels", () => {
  const source = new Uint8ClampedArray([0, 0, 0, 255, 25, 0, 0, 255, 77, 0, 0, 255, 128, 0, 0, 255, 231, 0, 0, 255]);
  const before = source.slice(), pixels = sidebarSdf(source, 0.1, 0.5);
  assert.deepEqual([pixels[3], pixels[7], pixels[11], pixels[15], pixels[19]], [0, 0, 129, 255, 255]);
  assert.deepEqual(source, before);
  assert.throws(() => sidebarSdf(source, NaN, 0.5), /invalid/);
  assert.throws(() => sidebarSdf(new Uint8ClampedArray(3), 0.1, 0.5), /invalid/);
});

test("Social retains verified original icons and keeps optional downloads separate from lobby startup", () => {
  const manifest = validateManifest(original);
  assert.equal(manifest.social_assets.length, 8);
  for (const id of manifest.social_assets) {
    const asset = manifest.assets.get(id), bytes = readFileSync(new URL("../winterfest/" + asset.url, import.meta.url));
    assert.equal(bytes.length, asset.bytes);
    assert.equal(createHash("sha256").update(bytes).digest("hex"), asset.sha256);
    assert.equal(manifest.startup_assets.includes(id) || manifest.lobby_assets.includes(id), false);
  }
  assert.match(manifest.assets.get(manifest.social_icons.online).source_paths[0], /T_UI_Icon_Sidebar_PartyUp\.uasset$/);
  assert.match(manifest.assets.get(manifest.social_icons.mic).source_paths[0], /T_UI_Icon_MicLocked\.uasset$/);
  for (const mutate of [value => { value.social_icons.search = value.social_icons.add; }, value => { value.social_presentation.panel_width = 999; }, value => { value.social_assets.push(value.startup_art); }, value => { value.social_presentation.sdf_max = Infinity; }]) {
    const value = structuredClone(original);
    mutate(value);
    assert.throws(() => validateManifest(value), /Social/);
  }
});
