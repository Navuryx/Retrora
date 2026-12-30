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

test("12.00 release links enter the Apollo lobby on either Retrora domain", () => {
  for (const host of ["retrora.org", "retrora.lol"]) {
    const result = new URL(destination(`https://${host}/play/?release=12.00&gl=1#agents`));
    assert.equal(result.origin, `https://${host}`);
    assert.equal(result.pathname, "/play/12.00/");
    assert.equal(result.searchParams.get("release"), "12.00");
    assert.equal(result.searchParams.get("gl"), "1");
    assert.equal(result.hash, "#agents");
  }
  assert.equal(destination("https://retrora.org/play/?release=1.8.1"), null);
  assert.equal(destination("https://retrora.org/play/?release=12.00&play=1"), null);
  assert.equal(destination("https://retrora.lol/play/?release=12.00&fly=1"), null);
});

test("Winterfest Build Fight card opens the dedicated offline arena", () => {
  const html = readFileSync(new URL("../winterfest/index.html", import.meta.url), "utf8");
  assert.match(html, /data-experience="buildfight"/);
  assert.match(html, /ui\/boxfight-mode\.jpg/);
  const app = readFileSync(new URL("../winterfest/app.js", import.meta.url), "utf8");
  const play = app.match(/function playWinterfest\(mode, party = null\) \{[\s\S]*?\n\}/)?.[0];
  assert.ok(play);
  let destination;
  const location = { hostname: "retrora.org", origin: "https://retrora.org", href: "https://retrora.org/play/28.01/", assign: value => { destination = value.href; } };
  runInNewContext(`${play}\nplayWinterfest({ size: "solo", fill: false, buildfight: true });`, { URL, URLSearchParams, location, params: new URLSearchParams() });
  const route = new URL(destination);
  assert.equal(route.pathname, "/play/");
  assert.equal(route.searchParams.get("release"), "28.01");
  assert.equal(route.searchParams.get("experience"), "buildfight");
  assert.equal(route.searchParams.get("mode"), "solo");
  assert.equal(route.searchParams.get("fill"), "0");
});
