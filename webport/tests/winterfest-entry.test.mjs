import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

const entry = readFileSync(new URL("../index.html", import.meta.url), "utf8").match(/<script>([\s\S]*?)<\/script>/)[1];
function destination(address) {
  const page = new URL(address);
  let result = null;
  const location = { href: page.href, hostname: page.hostname, pathname: page.pathname, protocol: page.protocol, search: page.search, hash: page.hash, replace: value => { result = String(value); } };
  runInNewContext(entry, { URL, URLSearchParams, location });
  return result;
}

test("28.01 enters Winterfest directly and preserves release parameters", () => {
  const url = new URL(destination("https://retrora.org/play/?release=28.01&auth=1#start"));
  assert.equal(url.pathname, "/play/28.01/");
  assert.equal(url.searchParams.get("release"), "28.01");
  assert.equal(url.searchParams.get("auth"), "1");
  assert.equal(url.hash, "#start");
  assert.equal(new URL(destination("https://retrora.org/play/?release=28.01")).searchParams.has("auth"), false);
});

test("local 28.01 entry is testable without changing public authentication", () => {
  const local = new URL(destination("http://127.0.0.1:8853/play/?release=28.01"));
  assert.equal(local.pathname, "/play/28.01/");
  assert.equal(local.searchParams.get("auth"), "0");
  assert.equal(new URL(destination("http://localhost:8853/play/index.html?release=28.01&auth=1")).searchParams.get("auth"), "1");
  assert.equal(destination("https://retrora.org/play/?release=1.8.1"), null);
  assert.equal(destination("https://retrora.org/play/"), "/portal/");
});

test("retrora.lol uses its own Winterfest route without bypassing sign-in", () => {
  const address = "https://retrora.lol/play/?release=28.01#start";
  assert.equal(destination(address), "https://retrora.lol/play/28.01/?release=28.01#start");
  assert.equal(destination("https://www.retrora.lol/play/?release=28.01&auth=1"), "https://www.retrora.lol/play/28.01/?release=28.01&auth=1");
  assert.equal(destination("https://retrora.lol/play/?release=1.8.1"), null);
  const html = readFileSync(new URL("../index.html", import.meta.url), "utf8");
  const returnToLobby = html.match(/function returnToWinterfestLobby\(\) \{[\s\S]*?\n\}/)[0];
  let returned;
  const location = { href: address, hostname: "retrora.lol", replace: url => { returned = url.href; } };
  const params = new URLSearchParams("release=28.01&mode=solo&gl=1");
  const lobbyResolver = entry.match(/function winterfestLobbyUrl\(page\) \{[\s\S]*?\n\}/)[0];
  runInNewContext(`${lobbyResolver}\n${returnToLobby}\nreturnToWinterfestLobby();`, { URL, URLSearchParams, location, params });
  assert.equal(returned, "https://retrora.lol/play/28.01/?release=28.01&gl=1");
});

test("the versioned 1.8.1 entry selects Season 1 and preserves its options", () => {
  const address = "https://retrora.lol/play/1.8.1?gl=1&release=28.01";
  assert.equal(destination(address), null);
  const location = new URL(address);
  const result = runInNewContext(`${entry}\nbrowserReleaseParams(location).toString();`, { URL, URLSearchParams, location });
  const params = new URLSearchParams(result);
  assert.equal(params.get("release"), "1.8.1");
  assert.equal(params.get("gl"), "1");
  assert.equal(new URL("./pkg-gl/retrora_web.js", location).pathname, "/play/pkg-gl/retrora_web.js");
});
