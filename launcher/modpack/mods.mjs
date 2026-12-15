// Read the launcher feed once so the version, loader and file list describe the same release.
const inventory = document.querySelector("#inventory");
const result = document.querySelector("#file-result");
const list = inventory.querySelector("ul");
const search = document.querySelector("#mod-search");
const normalize = text => text.toLowerCase().replace(/[^a-z0-9]/g, "");

function showMods({ version, minecraft, neoforge, files }) {
  const names = files.map(file => file.path)
    .filter(path => /^mods\/[^/]+\.jar$/i.test(path))
    .map(path => path.slice(5))
    .sort((a, b) => a.localeCompare(b, "en", { numeric: true }));
  if (!names.length || ![version, minecraft, neoforge].every(value => typeof value === "string" && value)) {
    throw new Error("Missing pack metadata");
  }

  document.querySelector("#pack-version").textContent = version;
  document.querySelector("#minecraft-version").textContent = minecraft;
  document.querySelector("#loader-version").textContent = neoforge;
  document.querySelector("#mod-count").textContent = names.length;

  const aliases = [
    [/^yagm-/i, "gravestones"],
    [/^sol_valheim-/i, "spice of life"],
    [/^endrem-/i, "end remastered"],
    [/^create-aeronautics-/i, "airships"],
    [/^irons_spellbooks-/i, "iron's spells 'n spellbooks"],
    [/^voicechat-/i, "simple voice chat"]
  ];
  const entries = names.map(name => {
    const item = document.createElement("li");
    item.textContent = name;
    const alias = aliases.find(([pattern]) => pattern.test(name))?.[1] || "";
    return { item, key: normalize(name + alias) };
  });

  function filter() {
    const query = normalize(search.value);
    const matches = entries.filter(entry => entry.key.includes(query));
    list.replaceChildren(...matches.map(entry => entry.item));
    list.hidden = !matches.length;
    list.scrollTop = 0;
    result.textContent = matches.length
      ? (query ? matches.length + " of " : "") + names.length + " files in " + version
      : "No matching files. Try another name or clear the search.";
  }

  search.addEventListener("input", filter);
  inventory.hidden = false;
  filter();
}

async function loadMods() {
  try {
    const response = await fetch("../../client-release.json", {
      cache: "no-cache", signal: AbortSignal.timeout(10000)
    });
    if (!response.ok) throw new Error("Feed unavailable");
    showMods(await response.json());
  } catch {
    // The static guide and the direct manifest link also work without JavaScript.
    inventory.hidden = false;
    search.closest("label").hidden = true;
    list.hidden = true;
    result.textContent = "Couldn’t refresh the mod list. The pack details above are from the last guide update.";
  }
}

loadMods();
