# Parrot

A macOS app that turns YouTube videos into text. Paste a link, and Parrot transcribes what was said and keeps it in a searchable library.

- **Private:** transcription runs entirely on your Mac.
- **Works without captions:** it listens to the audio itself, using [whisper.cpp](https://github.com/ggml-org/whisper.cpp).
- **Works with Claude Code:** turn on the connection in Settings, then give Claude a link and ask about the video.

The app's interface is in Korean.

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
2. Open it and click **모델 다운로드** (Download model). This downloads 1.1 GB, once.

The app isn't notarized. If macOS blocks it on another Mac, go to **System Settings → Privacy & Security** and click **Open Anyway**.

## Where your files are

| Path | Contents |
|---|---|
| `~/.parrot/` | Transcripts (you can change this in Settings) |
| `~/Library/Application Support/Parrot/` | Model, settings, and logs |
| `~/.claude/skills/parrot/` | Claude Code connection, only while it is on |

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
