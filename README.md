# FavFetch

FavFetch is a Tauri desktop application that keeps a local archive of videos you like or save on supported video sites.

## Requirements

- [yt-dlp](https://github.com/yt-dlp/yt-dlp) available on `PATH` (or set its full path in Settings)
- An in-app login session for the sites you want to sync
- Rust and the Tauri CLI for development builds

The first built-in plugins are YouTube and Bilibili. YouTube uses the special Likes playlist (`LL`). Bilibili can import every favorite folder after you sign in through the in-app login window.

FavFetch checks for yt-dlp when it starts. If it is missing, the dashboard shows installation commands and a link to the official installation guide. Installing FavFetch does not install yt-dlp or create browser login sessions automatically.

## Development

```text
cargo install tauri-cli --version "^2"
cargo tauri dev
```

## Versioning

The version bump script keeps the npm, Cargo, Tauri, and lockfile versions in sync. It does not build by default:

```bash
# 0.1.1 -> 0.1.2 (default)
npm run version:bump

# Bump and build the Tauri installer/application
npm run version:bump -- patch --build

# Or choose the release level explicitly
npm run version:bump -- minor
npm run version:bump -- major

# Or set an exact version
npm run version:bump -- 1.0.0

# Explicitly skip the build (the default behavior)
npm run version:bump -- patch --no-build

# Show the current version without changing files
npm run version:bump -- current
```

Use `--build` to run `npm run build` after updating the version. `--no-build` explicitly skips the build. The legacy `--set`, `--major`, `--minor`, and `--patch` forms remain supported.

## GitHub Releases

Push a `releases/vMAJOR.MINOR.PATCH` tag from a commit with the matching application version and the [release workflow](.github/workflows/release.yml). GitHub Actions tests the app, builds the Windows x64 MSI and NSIS installers, then publishes them in a GitHub Release with generated notes.

```bash
npm run version:bump -- 0.1.6
git add package.json package-lock.json src-tauri/Cargo.toml src-tauri/Cargo.lock src-tauri/tauri.conf.json
git commit -m "Release v0.1.6"
git tag -a releases/v0.1.6 -m "FavFetch v0.1.6"
git push origin refs/tags/releases/v0.1.6
```

## Site plugins

Custom plugins are schema v2 JSON files in the app data directory's `plugins` folder:

```json
{
  "schema_version": 2,
  "id": "my-site",
  "name": "My video site",
  "site": "videos.example.com",
  "login_url": "https://videos.example.com/",
  "proxy": true,
  "sources": [
    {
      "id": "my-likes",
      "name": "My likes",
      "enabled": true,
      "adapter": "yt-dlp",
      "url": "https://videos.example.com/my/likes"
    }
  ],
  "enabled": true,
  "builtin": false,
  "description": "Videos I liked"
}
```

Set `proxy` to `true` to use the proxy configured in Settings, or `false` to connect directly. Each plugin's login window uses a dedicated WebView profile. Click `Save cookies` after signing in; FavFetch writes a Netscape cookie file under the application data directory and passes it to yt-dlp with `--cookies`.

Each enabled source URL is passed to yt-dlp, so one plugin can monitor multiple collections supported by yt-dlp. Bilibili's `Import all favorites` action calls the authenticated folder API and creates one source per returned folder, using `list[].id` as the URL's `fid`.
