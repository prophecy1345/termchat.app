import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { CIPHER_ALPHA, classic, colours, contrast, looks, mix, parseThemes, themes } from "../src/themes.ts";

const source = readFileSync("../crates/engine/src/themes.rs", "utf8");

test("read every palette and the defaults from themes.rs", () => {
  assert.equal(looks[0], "synth");
  assert.equal(themes.keys().next().value, "catppuccin");
  assert.equal(themes.size, source.match(/^\s*\("/gm).length);
  assert.equal(colours(themes.get("solarized-light")).scheme, "light");
  assert.equal(colours(themes.get("nord")).scheme, "dark");
});

test("fail closed on missing declarations, reordered slots and empty or broken palettes", () => {
  for (const name of ["SLOTS", "LOOKS", "CLASSIC", "THEMES"]) {
    assert.throws(() => parseThemes(source.replace(`const ${name}`, "const gone")), new RegExp(name));
  }
  assert.throws(() => parseThemes(source.replace('"text"', '"accent"')), /SLOTS/);
  assert.throws(() => parseThemes(source.replace('"plain"', '"flat"')), /LOOKS/);
  assert.throws(() => parseThemes(source.replace(/= &\[[^;]+\];/, "= &[];")), /THEMES/);
  assert.throws(() => parseThemes(source.replace(/0x\w+, /, "")), /17 RGB colours in CLASSIC/);
  assert.throws(() => parseThemes(source.replace(/\("catppuccin", \[/, "$&0xffffff, ")), /17 RGB colours in catppuccin/);
});

test("mutating any RGB literal to a non-hex digit fails the whole build", () => {
  for (const { index } of source.matchAll(/0x[\da-f]{6}/g)) {
    const at = index + 2 + index % 6;
    assert.throws(() => parseThemes(source.slice(0, at) + "z" + source.slice(at + 1)), /17 RGB colours/);
  }
});

test("4.5:1 on every field, synth backdrop, title and primary button", () => {
  assert.equal(contrast(0, 0xffffff), 21);
  for (const [name, p] of [...themes, ["CLASSIC", classic]]) {
    const { colours: c, scheme } = colours(p);
    const light = scheme === "light";
    const backdrop = mix(c.crust, light ? 0 : 0xffffff, light ? 0.20 : 0.15);
    const canvas = mix(mix(c.horizon, p.overlay1, CIPHER_ALPHA), 0, light ? 0.042 : 0);
    assert.ok(contrast(mix(c.crust, p.overlay1, CIPHER_ALPHA), c.crust) >= 1.2, `${name}: letters are visible`);
    const backgrounds = [canvas, c.crust, c.mantle, c.base, c.surface0, c.horizon, backdrop, mix(c.mantle, c.mauve, 0.12)];
    for (const key of ["overlay0", "subtext", "text", "mauve", "pink", "blue", "green", "yellow", "red", "teal", "peach"]) {
      for (const bg of backgrounds) assert.ok(contrast(c[key], bg) >= 4.5, `${name}: ${key} on ${bg}`);
    }
    const glow = mix(canvas, c.mauve, 0.05);
    // Plain uses blue on crust in reverse. Synth reverses the full gradient.
    for (let i = 0; i <= 255; i++) {
      const button = mix(c.mauve, c.pink, i / 255);
      assert.ok(contrast(c.crust, button) >= 4.5, `${name}: primary`);
      for (const title of [button, mix(c.text, c.mauve, i / 255)]) {
        assert.ok(contrast(title, backdrop) >= 4.5 && contrast(title, glow) >= 4.5, `${name}: title`);
      }
    }
  }
});
