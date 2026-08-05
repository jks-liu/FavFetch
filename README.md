# FavFetch

FavFetch is a Tauri desktop application that keeps a local archive of videos you like or save on supported video sites.

## Requirements

- [yt-dlp](https://github.com/yt-dlp/yt-dlp) available on `PATH` (or set its full path in Settings)
- A browser profile signed in to the sites you want to sync
- Rust and the Tauri CLI for development builds

The first built-in plugins are YouTube and Bilibili. YouTube uses the special Likes playlist (`LL`). Bilibili requires replacing the placeholder collection URL with your own favorites URL in a plugin manifest.

FavFetch checks for yt-dlp when it starts. If it is missing, the dashboard shows installation commands and a link to the official installation guide. Installing FavFetch does not install yt-dlp or create browser login sessions automatically.

## Development

```text
cargo install tauri-cli --version "^2"
cargo tauri dev
```

Custom plugins are JSON files in the app data directory's `plugins` folder:

```json
{
  "id": "my-site",
  "name": "My video site",
  "site": "videos.example.com",
  "collection_url": "https://videos.example.com/my/likes",
  "enabled": true,
  "builtin": false,
  "description": "Videos I liked"
}
```

The collection URL is passed to yt-dlp, so any site supported by yt-dlp can be added without changing the application.
