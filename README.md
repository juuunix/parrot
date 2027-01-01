# Parrot

A macOS app that turns YouTube videos into text. Paste a link, and Parrot transcribes what was said and keeps it in a searchable library.

- **Private:** transcription runs entirely on your Mac.
- **Works without captions:** it listens to the audio itself, using [TinyASR](https://github.com/dkaraush/tinyasr) or [whisper.cpp](https://github.com/ggml-org/whisper.cpp).
- **Works with Claude Code:** turn on the connection in Settings, then give Claude a link and ask about the video.

The app is in English and Korean, and follows your Mac's language.

## Requirements

- Apple silicon Mac, macOS 15.4 or later
- About 4 GB of free disk space
- To build: Xcode, Rust 1.89 or later, and CMake

## Build and install

```bash
./dev setup   # download dependencies (first time only)
./dev dist    # create .dev/dist/Parrot-<version>.dmg
```

1. Open the disk image and drag **Parrot** to the Applications folder.
2. Open it, pick a speech recognition model, and click **Download**. TinyASR is about 43 MB for Korean and asks before downloading another language. Whisper large-v3 is 1.1 GB. The first download also gets [yt-dlp](https://github.com/yt-dlp/yt-dlp) (38 MB), which fetches the audio from YouTube.

The app isn't notarized. If macOS blocks it on another Mac, go to **System Settings → Privacy & Security** and click **Open Anyway**.

Parrot checks GitHub for a new version once a day, and updates when you choose to. You can also check in **Settings**.

## Where your files are

| Path | Contents |
|---|---|
| `~/.parrot/` | Transcripts (you can change this in Settings) |
| `~/Library/Application Support/Parrot/` | Models, settings, and logs |
| `~/.claude/skills/parrot/` | Claude Code connection, only while it is on |

## Release

Updates are signed. `./dev key` makes the key once, in `~/.config/parrot/`. Keep a copy: without it, installed apps can't be updated.

1. Raise `version` in `Cargo.toml`, then run `./dev dist`.
2. Upload the disk image and `update.json` from `.dev/dist/` to a GitHub release tagged `v<version>`.

## Development

Run `./dev` to list all commands. Development builds only write inside `.dev/`.

```bash
./dev app          # build a development app
./dev cargo test   # run the tests
```

| Folder | Contents |
|---|---|
| `swift/` | The app's UI |
| `crates/worker` | Background worker: downloads, transcription, library |
| `crates/tool` | `parrot`, the command Claude Code runs |
| `crates/shell` | Connects the Swift UI to the worker |
| `crates/core` | Shared code |
| `xtask/` | Setup and packaging |

## Third-party software

See [THIRD_PARTY.md](THIRD_PARTY.md).
