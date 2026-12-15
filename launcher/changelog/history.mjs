const tools = document.querySelector("#release-tools");
const filters = [...tools.querySelectorAll(".filters button")];
const search = document.querySelector("#note-search");
const result = document.querySelector("#note-result");
const reset = document.querySelector("#reset-filter");
const normalize = text => text.toLowerCase().replace(/[\s._’'-]+/g, "");
let product = "all";

// The release tool prepends a new article to its section. Keep those articles
// as the source for the version links and the search index.
const groups = [...document.querySelectorAll(".history")].map(section => {
  const articles = [...section.querySelectorAll(".history-entry")];
  const newest = articles[0];
  const version = newest.querySelector("h3").textContent;
  const jump = document.querySelector('.jump-nav a[href="#' + section.id + '"]');
  jump.querySelector("span").textContent = version;
  const label = document.createElement("span");
  label.className = "latest";
  label.textContent = "Latest";
  newest.querySelector("h3").append(label);
  return {
    section,
    entries: articles.map(node => ({ node, text: normalize(node.textContent) }))
  };
});

function filter() {
  const query = normalize(search.value);
  let count = 0;
  for (const button of filters) button.setAttribute("aria-pressed", String(product === button.value));
  for (const { section, entries } of groups) {
    const active = product === "all" || product === section.id;
    let visible = 0;
    for (const { node, text } of entries) {
      node.hidden = !active || !text.includes(query);
      if (!node.hidden) visible++;
    }
    section.hidden = !visible;
    count += visible;
  }
  reset.hidden = !query && product === "all";
  result.textContent = count ? count + (count === 1 ? " release" : " releases")
    : "No matching releases. Try a version or mod name.";
}

function clear() {
  product = "all";
  search.value = "";
  filter();
}

for (const button of filters) {
  button.addEventListener("click", () => {
    product = button.value;
    filter();
  });
}
search.addEventListener("input", filter);
reset.addEventListener("click", () => {
  clear();
  search.focus();
});
// Restore hidden entries before the browser follows a direct link.
for (const link of document.querySelectorAll(".jump-nav a")) link.addEventListener("click", clear);
window.addEventListener("hashchange", () => {
  const target = document.getElementById(location.hash.slice(1));
  if (target?.closest("[hidden]")) {
    clear();
    target.scrollIntoView();
  }
});
tools.hidden = false;
filter();
