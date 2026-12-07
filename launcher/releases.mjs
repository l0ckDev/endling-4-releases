const repository = "l0ckDev/endling-4-releases";
const releasePage = `https://github.com/${repository}/releases`;
const assetName = "Endling-Launcher.exe";
const macAssets = {
  "download-mac-arm64": "Endling-Launcher-macos-arm64.zip",
  "download-mac-intel": "Endling-Launcher-macos-x86_64.zip",
};
const releasesAPI = `https://api.github.com/repos/${repository}/releases`;

export function selectRelease(releases) {
  if (!Array.isArray(releases)) return null;

  let latest = null;
  for (const release of releases) {
    if (!release || release.draft || typeof release.tag_name !== "string") continue;
    const tag = release.tag_name;
    const version = tag.match(/^(?:launcher-)?v(\d+\.\d+\.\d+(?:[-+][\w.-]+)?)$/)?.[1];
    const published = Date.parse(release.published_at);
    const assets = Array.isArray(release.assets) ? release.assets.filter(asset => asset?.state === "uploaded") : [];
    const asset = assets.find(asset => asset.name === assetName);
    if (!version || !Number.isFinite(published) || !asset) continue;
    if (latest && latest.published >= published) continue;

    const encodedTag = encodeURIComponent(tag);
    latest = {
      version,
      published,
      size: Number.isFinite(asset.size) && asset.size > 0 ? asset.size : null,
      prerelease: Boolean(release.prerelease),
      download: `${releasePage}/download/${encodedTag}/${assetName}`,
      macDownloads: Object.fromEntries(
        Object.entries(macAssets)
          .filter(([, name]) => assets.some(asset => asset.name === name))
          .map(([id, name]) => [id, `${releasePage}/download/${encodedTag}/${name}`]),
      ),
      notes: `${releasePage}/tag/${encodedTag}`,
    };
  }
  return latest;
}

async function fetchRelease() {
  const signal = AbortSignal.timeout(9000);
  // The releases repository may also publish game content. Find the first
  // page with a completed launcher executable.
  for (let page = 1; ; page++) {
    const response = await fetch(`${releasesAPI}?per_page=50&page=${page}`, {
      cache: "no-cache",
      headers: { Accept: "application/vnd.github+json" },
      signal,
    });
    if (!response.ok) throw new Error("Release service unavailable");
    const release = selectRelease(await response.json());
    if (release) return release;
    if (!response.headers.get("link")?.includes('rel="next"')) break;
  }
  throw new Error("No published Windows launcher");
}

if (typeof document !== "undefined") {
  const download = document.getElementById("download");
  const version = document.getElementById("version");
  const published = document.getElementById("published");
  const fileSize = document.getElementById("size");
  const status = document.getElementById("release-status");
  const notes = document.getElementById("notes");
  let lastCheck = 0;
  let checking = false;

  async function updateRelease() {
    if (checking) return;
    checking = true;
    try {
      const release = await fetchRelease();
      download.href = release.download;
      for (const [id, url] of Object.entries(release.macDownloads)) {
        document.getElementById(id).href = url;
      }
      notes.href = release.notes;
      version.textContent = `v${release.version}`;
      published.dateTime = new Date(release.published).toISOString();
      published.textContent = new Intl.DateTimeFormat("en", { dateStyle: "medium", timeZone: "UTC" })
        .format(release.published);
      published.hidden = false;
      fileSize.textContent = release.size ? `${(release.size / 1e6).toFixed(1)} MB` : "";
      fileSize.hidden = !release.size;
      status.textContent = release.prerelease ? "Pre-release" : "";
      status.hidden = !release.prerelease;
    } catch {
      status.textContent = "Couldn’t refresh release details.";
      status.hidden = false;
    } finally {
      lastCheck = Date.now();
      checking = false;
    }
  }

  updateRelease();
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden && Date.now() - lastCheck > 120_000) updateRelease();
  });
  window.addEventListener("pageshow", event => {
    if (event.persisted) updateRelease();
  });
}
