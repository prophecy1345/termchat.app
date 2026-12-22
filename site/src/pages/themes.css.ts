import type { APIRoute } from "astro";
import { CIPHER_ALPHA, classic, colours, hex, themes } from "../themes";

export const GET: APIRoute = () => {
  function rule(selector: string, palette: typeof classic) {
    const { scheme, colours: vars } = colours(palette);
    const css = Object.entries(vars).map(([key, rgb]) => `--${key}:${hex(rgb)}`).join(";");
    const cipher = hex(palette.overlay1) + Math.round(CIPHER_ALPHA * 255).toString(16);
    return `html${selector}{color-scheme:${scheme};--cipher:${cipher};${css}}`;
  }
  const rules = Array.from(themes, ([name, palette]) => rule(`[data-custom][data-theme="${name}"]`, palette));
  rules.push(rule('[data-custom][data-look="2000s"]', classic));
  return new Response(rules.join("\n"), { headers: { "Content-Type": "text/css" } });
};
