# Third-party software

## In the app

| Software | License | Notes |
|---|---|---|
| [TinyASR](https://github.com/dkaraush/tinyasr) | Apache License 2.0, [full text](crates/tiny/LICENSE) | `crates/tiny` is based on its source at commit `82df8aa`. We rewrote it in Rust and changed it for Parrot |
| [whisper.cpp](https://github.com/ggml-org/whisper.cpp) and ggml | MIT, Copyright (c) 2023-2026 The ggml authors | Unchanged |
| [Pretendard](https://github.com/orioncactus/pretendard) | SIL Open Font License 1.1, [full text](assets/Pretendard-LICENSE.txt) | Unchanged |

In the installed app, the full texts are in `Parrot.app/Contents/Resources/Licenses/`.

## Downloaded by the app

Parrot downloads these from their publishers when the user clicks Download. They are not part of the app.

| Software | License | Notes |
|---|---|---|
| [TinyASR models](https://huggingface.co/TelegramMessenger/TinyASR) | Apache License 2.0 | Trained mainly on [YODAS v3](https://huggingface.co/datasets/espnet/yodas3) (ESPnet, CC BY 3.0) |
| [Whisper large-v3](https://github.com/openai/whisper) | MIT, Copyright (c) 2022 OpenAI | In the [ggml format](https://huggingface.co/ggerganov/whisper.cpp) |
| [Silero VAD](https://github.com/snakers4/silero-vad) | MIT, Copyright (c) 2020-present Silero Team | In the [ggml format](https://huggingface.co/ggml-org/whisper-vad) |
| [yt-dlp](https://github.com/yt-dlp/yt-dlp) | The macOS program is GPLv3+ as a whole; yt-dlp's own code is under the Unlicense | Runs as a separate program. Its source and licenses are on its [release page](https://github.com/yt-dlp/yt-dlp/releases) |

## MIT License

This text applies to everything marked MIT above, together with its copyright line.

```
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
