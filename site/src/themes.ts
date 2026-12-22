import { readFileSync } from "node:fs";

// Accept only the array literals used by the engine, not arbitrary Rust.
export function parseThemes(source: string) {
  const rust = source.replace(/\/\/.*$/gm, "");
  function array(name: string, type: string) {
    const value = rust.match(new RegExp(`^pub const ${name}: (.+?) = &?\\[([^;]*)\\];`, "m"));
    if (!value || value[1] !== type) throw new Error(`themes.rs: missing or malformed ${name}: ${type}`);
    return value[2].trim().replace(/,$/, "").trim();
  }
  function names(name: string, type: string) {
    return array(name, type).split(/,\s*/).map((s) => {
      if (!/^"[a-z0-9_-]+"$/.test(s)) throw new Error(`themes.rs: invalid ${name} entry`);
      return s.slice(1, -1);
    });
  }
  const slots = names("SLOTS", "[&str; 17]");
  if (slots.join(" ") !== "accent panel_bg active_row_bg selection_bg surface0 surface1 surface_dim overlay0 overlay1 text subtext0 mauve green yellow red teal peach") {
    throw new Error("themes.rs: unexpected SLOTS order");
  }
  const looks = names("LOOKS", "[&str; 3]");
  // site.css and appearance.js know the looks by name.
  if (looks.join(" ") !== "synth plain 2000s") {
    throw new Error("themes.rs: unexpected LOOKS");
  }
  function palette(name: string, value: string) {
    const colours = value.split(/,\s*/);
    if (colours.length !== slots.length || colours.some((c) => !/^0x[\da-f]{6}$/i.test(c))) {
      throw new Error(`themes.rs: expected 17 RGB colours in ${name}`);
    }
    return Object.fromEntries(slots.map((slot, i) => [slot, Number(colours[i])]));
  }
  const classic = palette("CLASSIC", array("CLASSIC", "[u32; 17]"));
  const themes = new Map<string, typeof classic>();
  for (const row of array("THEMES", "&[(&str, [u32; 17])]").split(/(?<=\))\s*,\s*(?=\()/)) {
    const entry = row.match(/^\("([a-z0-9-]+)",\s*\[([^\]]+)\]\)$/);
    if (!entry || themes.has(entry[1])) throw new Error("themes.rs: empty, malformed or duplicate THEMES entry");
    themes.set(entry[1], palette(entry[1], entry[2]));
  }
  return { looks, themes, classic };
}

export const { looks, themes, classic } = parseThemes(readFileSync("../crates/engine/src/themes.rs", "utf8"));

export const hex = (n: number) => `#${n.toString(16).padStart(6, "0")}`;
const channels = (rgb: number) => [rgb >> 16, (rgb >> 8) & 255, rgb & 255];

export function mix(a: number, b: number, t: number) {
  const end = channels(b);
  return channels(a).reduce((rgb, x, i) => rgb * 256 + Math.round(x + (end[i] - x) * t), 0);
}

function luminance(rgb: number) {
  const [r, g, b] = channels(rgb).map((channel) => {
    const x = channel / 255;
    return x <= 0.04045 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

export function contrast(a: number, b: number) {
  const x = luminance(a), y = luminance(b);
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
}

/** How strong the ciphertext behind the page is: about as visible as in the default look. */
export const CIPHER_ALPHA = 0.25;

export function colours(p: typeof classic) {
  const light = channels(p.panel_bg).reduce((a, b) => a + b) > 3 * 128;
  const ink = light ? 0 : 0xffffff;
  const fields = {
    crust: p.panel_bg, mantle: p === classic ? p.surface0 : p.panel_bg,
    base: p.active_row_bg, surface0: p.surface0,
  };
  // Text on the synth backdrop: the glow, a ciphertext letter, the title's
  // shadow (5%) and, on light themes, a scanline (4.2%); on dark ones it only helps.
  const horizon = mix(p.panel_bg, p.mauve, 0.07);
  const letter = mix(mix(mix(horizon, p.overlay1, CIPHER_ALPHA), 0, light ? 0.042 : 0), p.mauve, 0.05);
  const backgrounds = [...Object.values(fields), mix(p.panel_bg, ink, light ? 0.20 : 0.15), letter];
  function readable(rgb: number) {
    for (let i = 0; i <= 100; i++) {
      const colour = mix(rgb, ink, i / 100);
      // Leave room for rounding between gradient stops.
      if (backgrounds.every((bg) => contrast(colour, bg) >= 4.8)) return colour;
    }
    throw new Error(`themes.rs: cannot reach readable contrast on ${hex(p.panel_bg)}`);
  }
  const colours = {
    ...fields, surface1: p.surface1, horizon,
    overlay0: readable(p.overlay0), subtext: readable(p.subtext0), text: readable(p.text),
    mauve: readable(p.mauve), pink: readable(mix(p.mauve, p.red, 0.5)), blue: readable(p.accent),
    green: readable(p.green), yellow: readable(p.yellow), red: readable(p.red),
    teal: readable(p.teal), peach: readable(p.peach),
  };
  return { scheme: light ? "light" : "dark", colours };
}
