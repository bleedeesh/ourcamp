// The page's only script (ADR-0096): the language a person picked, direct links to the latest
// release, copy buttons. Without it the page still works: every link leads to the releases page.
import { megabytes, pickDownloads } from "./releases.js";

const RELEASE_API = "https://api.github.com/repos/bleedeesh/ourcamp/releases/latest";
const LANG_KEY = "oc.lang";
const lang = document.documentElement.lang === "ru" ? "ru" : "en";

// First visit of the English page from a Russian browser: the Russian page. A language picked
// by hand is kept, so the switcher always wins.
for (const link of document.querySelectorAll("[data-lang]")) {
  link.addEventListener("click", () => localStorage.setItem(LANG_KEY, link.getAttribute("data-lang") ?? "en"));
}
if (lang === "en" && localStorage.getItem(LANG_KEY) === null && navigator.languages.some((l) => /^ru\b/i.test(l))) {
  location.replace("ru/");
}

async function showLatest() {
  const response = await fetch(RELEASE_API, { headers: { Accept: "application/vnd.github+json" } });
  if (!response.ok) return;
  const { version, files } = pickDownloads(await response.json());
  if (version === null) return;
  for (const el of document.querySelectorAll("[data-version]")) el.textContent = `v${version}`;
  for (const [kind, file] of Object.entries(files)) {
    for (const link of document.querySelectorAll(`a[data-download="${kind}"]`)) {
      link.setAttribute("href", file.url);
    }
    for (const el of document.querySelectorAll(`[data-size="${kind}"]`)) el.textContent = megabytes(file.size, lang);
    // What only makes sense once a release has the file: the macOS app before its first release.
    for (const el of document.querySelectorAll(`[data-needs="${kind}"]`)) el.removeAttribute("hidden");
  }
}
// GitHub's limit for pages without a token is 60 requests an hour per address: past it the links simply stay on
// the releases page.
showLatest().catch(() => {});

for (const button of document.querySelectorAll("button[data-copy]")) {
  button.addEventListener("click", async () => {
    const code = button.parentElement?.querySelector("code")?.textContent ?? "";
    try {
      await navigator.clipboard.writeText(code.trim());
      button.classList.add("copied");
      setTimeout(() => button.classList.remove("copied"), 1500);
    } catch {
      // No clipboard (an old browser, a page not served over HTTPS): the text can still be selected.
    }
  });
}
