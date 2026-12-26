// The search field of an exported website. The words of every page are in search.js, which loads as a
// script the first time someone searches, so it also works when the site is opened from disk.

(() => {
  const LIMIT = 20;
  const AROUND = 60;

  const root = document.currentScript.dataset.root;
  const box = document.querySelector(".search");
  const input = box.querySelector("input");
  const list = box.querySelector("ul");
  let pages;

  const load = () => {
    pages ??= new Promise((resolve, reject) => {
      const script = document.createElement("script");
      script.src = `${root}search.js`;
      script.onload = () =>
        resolve(window.KASTALIA_PAGES.map((page) => ({ ...page, name: page.title.toLowerCase(), words: page.text.toLowerCase() })));
      script.onerror = () => reject(new Error("search.js is missing"));
      document.head.append(script);
    });
    return pages;
  };

  // Every word must be on the page; pages with them in the title come first.
  const find = (pages, words) => {
    const titled = (page) => words.filter((word) => page.name.includes(word)).length;
    return pages
      .filter((page) => words.every((word) => page.name.includes(word) || page.words.includes(word)))
      .sort((a, b) => titled(b) - titled(a))
      .slice(0, LIMIT);
  };

  const excerpt = (page, words) => {
    const at = words.map((word) => page.words.indexOf(word)).find((at) => at >= 0) ?? 0;
    const start = Math.max(0, at - AROUND);
    const text = page.text.slice(start, at + 2 * AROUND);
    return `${start > 0 ? "…" : ""}${text}${at + 2 * AROUND < page.text.length ? "…" : ""}`;
  };

  const row = (page, words) => {
    const item = document.createElement("li");
    const link = document.createElement("a");
    const small = document.createElement("small");
    link.href = root + page.path;
    link.textContent = page.title;
    small.textContent = excerpt(page, words);
    link.append(small);
    item.append(link);
    return item;
  };

  const say = (text) => {
    const item = document.createElement("li");
    const line = document.createElement("p");
    line.textContent = text;
    item.append(line);
    list.replaceChildren(item);
  };

  const search = async () => {
    const query = input.value;
    const words = query.toLowerCase().split(/\s+/).filter(Boolean);
    if (words.length === 0) return list.replaceChildren();
    try {
      const found = find(await load(), words);
      // A Slow First Load May End After More Was Typed.
      if (input.value !== query) return;
      if (found.length === 0) return say("No page matches.");
      list.replaceChildren(...found.map((page) => row(page, words)));
    } catch {
      say("Search is not available.");
    }
  };

  input.addEventListener("focus", () => load().catch(() => {}), { once: true });
  input.addEventListener("input", search);
  box.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      input.value = "";
      list.replaceChildren();
      input.focus();
    } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      const stops = [input, ...list.querySelectorAll("a")];
      const next = stops[stops.indexOf(document.activeElement) + (event.key === "ArrowDown" ? 1 : -1)];
      if (next) {
        event.preventDefault();
        next.focus();
      }
    } else if (event.key === "Enter" && document.activeElement === input) {
      list.querySelector("a")?.click();
    }
  });
  box.hidden = false;
})();
