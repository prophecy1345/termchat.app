// Run before the body is parsed. Only names from this build may reach the DOM.
(() => {
  const key = "termchat.appearance";
  const root = document.documentElement;
  const names = document.currentScript.dataset;
  const looks = names.looks.split(" ");
  const themes = names.themes.split(" ");
  const colour = document.querySelector('meta[name="theme-color"]');
  const scheme = document.querySelector('meta[name="color-scheme"]');
  const original = colour.content;

  function apply(value) {
    const [look, theme, extra] = value.split(":", 3);
    const valid = extra === undefined && looks.includes(look) && themes.includes(theme);
    root.dataset.look = valid ? look : looks[0];
    root.dataset.theme = valid ? theme : themes[0];
    // The first look and theme are the site as designed, also when picked again.
    const custom = root.dataset.look !== looks[0] || root.dataset.theme !== themes[0];
    root.toggleAttribute("data-custom", custom);
    const style = getComputedStyle(root);
    colour.content = custom ? style.getPropertyValue("--crust").trim() : original;
    scheme.content = custom ? style.colorScheme : "dark";
    dispatchEvent(new Event("appearancechange"));
  }

  function restore() {
    let saved;
    try { saved = localStorage.getItem(key); } catch { /* Storage is disabled. */ }
    apply(saved || "");
  }
  restore();

  addEventListener("DOMContentLoaded", () => {
    const look = document.getElementById("look");
    const theme = document.getElementById("theme");
    function sync() {
      look.value = root.dataset.look;
      theme.value = root.dataset.theme;
      theme.disabled = look.value === "2000s";
    }
    sync();
    function change() {
      const value = `${look.value}:${theme.value}`;
      apply(value);
      sync();
      try { localStorage.setItem(key, value); } catch { /* Keep this page's choice. */ }
    }
    look.addEventListener("change", change);
    theme.addEventListener("change", change);
    addEventListener("pageshow", (event) => {
      if (event.persisted) restore();
      sync();
    });
  });
})();
