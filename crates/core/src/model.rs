//! Model files for transcription. Downloads are checked against the hashes written here.
use crate::download::Item;

/// Transcription model. The path is relative to the data folder
pub const MODEL: (&str, Item) = ("models/ggml-large-v3-q5_0.bin", Item {
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-q5_0.bin",
    sha256: "d75795ecff3f83b5faa89d1900604ad8c780abd5739fae406de19f23ecd98ad1",
    size: 1_081_140_203,
});
/// Name shown in the UI
pub const MODEL_NAME: &str = "Whisper large-v3";
/// Model that finds where there is speech
pub const VAD: (&str, Item) = ("models/ggml-silero-v6.2.0.bin", Item {
    url: "https://huggingface.co/ggml-org/whisper-vad/resolve/main/ggml-silero-v6.2.0.bin",
    sha256: "2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987",
    size: 885_098,
});
