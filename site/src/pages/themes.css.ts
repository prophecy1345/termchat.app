import type { APIRoute } from "astro";
import { classic, colours, hex, themes } from "../themes";

export const GET: APIRoute = () => {
  function rule(selector: string, palette: typeof classic) {
    const { scheme, colours: vars } = colours(palette);
    const css = Object.entries(vars).map(([key, rgb]) => `--${key}:${hex(rgb)}`).join(";");
    return `html${selector}{color-scheme:${scheme};${css}}`;
  }
  const rules = Array.from(themes, ([name, palette]) => rule(`[data-custom][data-theme="${name}"]`, palette));
  rules.push(rule('[data-custom][data-look="2000s"]', classic));
  return new Response(rules.join("\n"), { headers: { "Content-Type": "text/css" } });
};
