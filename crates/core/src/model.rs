//! Files Parrot needs for transcription. Downloads are checked against the hashes written here, so a changed file on the server is never used.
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

/// The downloader for videos. It comes from its own release page instead of inside the app, and replaces itself with newer versions later
pub const TOOL: (&str, Item) = ("tools/yt-dlp", Item {
    url: "https://github.com/yt-dlp/yt-dlp/releases/download/2026.12.12/yt-dlp_macos",
    sha256: "1f5896e8d8f6a29c97ce1b9831923284cbe852d086a52b9d7286065e5bbed619",
    size: 37_929_376,
});

/// Shown in the UI for all of `PACKS` together
pub const TINY_NAME: &str = "TinyASR";

/// A TinyASR model and the languages we use it for. The files stay compressed on disk.
#[derive(Clone, Copy, Debug)]
pub struct Pack { pub file: (&'static str, Item<'static>), pub languages: &'static [&'static str] }

/// A file of TinyASR, in the version we checked. Newer ones come with an app update
macro_rules! tiny {
    ($name:expr, $sha256:literal, $size:literal) => {
        (concat!("models/", $name), Item {
            url: concat!("https://huggingface.co/TelegramMessenger/TinyASR/resolve/688bb321efd4609a4ff1378647faba0a6ce4e48e/models/", $name),
            sha256: $sha256,
            size: $size,
        })
    };
}
macro_rules! pack {
    ($name:literal, $sha256:literal, $size:literal, $languages:expr) => { Pack { file: tiny!(concat!($name, ".tzf.gz"), $sha256, $size), languages: &$languages } };
}

/// Tells which language is spoken
pub const LID: (&str, Item) = tiny!("tinylid.bin.gz", "40237963d6012b31ac8a62a3efe887f0a1a1a07ed6dd99bf0b3e48b739029876", 3_877_996);

pub const PACKS: [Pack; 37] = [
    pack!("ko", "90628502ceb88b0d06f7d47a0d01f2a2c5be7ff5df940050c8a58837396a24f0", 37_771_646, ["ko"]),
    pack!("en-ru-uk", "5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53", 33_400_935, ["en", "ru", "uk"]),
    pack!("bn", "acf676cdf33b97072f83224a5af7af105f1a4d86d7e448b6a4afc5d387cba791", 35_834_382, ["bn"]),
    pack!("fa", "88dce8f9af55e337f325834222808017fe5764a35e5a8ac52375b4779808e71f", 35_815_690, ["fa"]),
    pack!("am", "51a75b6df8bdc1b1d220015c5a9849499dfe63b8e1c59b7e9d4fa5777f6bb827", 36_730_123, ["am"]),
    pack!("ar", "ab77dcb6a17fd2b4b0d0ecf1534f6b1147ab28dbabcd6e5a4c4340bdd5eeb4e3", 31_288_180, ["ar"]),
    pack!("be", "550c75a2e67f7d9a8f9a294a30d174ea3d4e6823035ce7905581f034c406f744", 36_771_925, ["be"]),
    pack!("bg-sr-hr-bs-sl-mk", "5a0818f88129b4ca15a6e5684901329a056661d9b8b8025d69ac8bb242d9d189", 36_792_910, ["bg", "sr", "hr", "bs", "sl", "mk"]),
    pack!("el", "d3f8672c1908d2bcc34c92ee33b32ea89deea0c0e94559b923d5b4a7f3cc2361", 35_845_004, ["el"]),
    pack!("en-es-it-pt", "7f2dcfcf16abd076769291aff538afa48ae08697c1ec69b90c7b9896f28b2e20", 32_201_841, ["es", "it", "pt"]),
    pack!("en-km", "3c967ecf85208ef859f8610084df306b844f01a82f072aeda1413f960774d590", 30_127_841, ["km"]),
    pack!("fr-de", "bad824503ae2250abab9004e36e863746e540209e01200a2294314e185a6b226", 32_274_593, ["fr", "de"]),
    pack!("gu-bn-pa-si-or-as", "5199fb8981ed019731d7baa1b078043607814b9c10ee76f0ef741a4583d9c83d", 38_290_793, ["gu", "pa", "si", "or", "as"]),
    pack!("he", "dcda824d137c690816796803af6dfccaab82beb3a1d9387e446803b12aa2d365", 37_799_563, ["he"]),
    pack!("hi-mr-ur", "e3e961db0dfb0fc7508b70015280a1e7aae97d5a458840ca08b7d475e59a94ed", 31_845_582, ["hi", "mr", "ur"]),
    pack!("hu-fi-et", "1a9748a89206e1dd0d34111d36e9c26e6ce81118da9258287601adcaaebca353", 37_774_766, ["hu", "fi", "et"]),
    pack!("id-ms", "5f4dc3a9a59b4ffbac3dfcef3cbd487c1859cb3967f38c1400e7a85230ae7eac", 31_307_736, ["id", "ms"]),
    pack!("ja", "a45ae9ceefd835f445129186d305162ee40a2c7603b2c8bd762e4a51cbb303d7", 38_764_152, ["ja"]),
    pack!("ka-hy", "28977ea8f4dae34968e1bc8f717dc8c34773fdbad97e5991c4fa369e22e5d73b", 36_813_389, ["ka", "hy"]),
    pack!("kk-ky", "9af0bc3bb49824d7c5e02a9f81118b19d5d8984af75479a8ab18e8e0ccc7bd12", 37_766_858, ["kk", "ky"]),
    pack!("ku", "142e1985f19571e75761fecd7d40d27d67f6c21090e4245cdebbb28205b08ae8", 36_787_158, ["kmr", "ckb"]),
    pack!("lt-lv", "908d833e27a77289c20ff114b9567e45836d33eb7b79af037df649906b7d6991", 36_807_639, ["lt", "lv"]),
    pack!("mn", "4ad0c074a4996f2e7de27a96504b5967fb53dc218b1c701c7c7b34d87f50f295", 36_715_471, ["mn"]),
    pack!("my", "d0deec7b8c745e5f66424c3b98e745d300b0c5f881372a040216dfcbdffda7ce", 35_838_550, ["my"]),
    pack!("nl-sv-no-da-is-af", "f3953e13b986071c11fc333ae6d9ca973fc0a67e9364fb5203e4ac7082e8d234", 38_278_216, ["nl", "sv", "no", "da", "is", "af"]),
    pack!("pl-cs-sk", "66ecf9a7b787e9dc77e8b1eb56357e38f309101ea8c531825b34961f8da891fd", 31_813_763, ["pl", "cs", "sk"]),
    pack!("ro-sq", "3ded1e7a2330cf38ebabbf1521d90f91ab6f3c32fbf01be009910fc190546d91", 36_809_390, ["ro", "sq"]),
    pack!("ta-te-kn-ml", "650a602c38c3472f0edc7aed79419fa059dc1b8887dc2e49e2333503add04853", 38_749_394, ["ta", "te", "kn", "ml"]),
    pack!("tg", "362f72d70df36b7c7dfeb78b440165d2c3035468dcb39eed0997aa371ebe2f69", 36_742_394, ["tg"]),
    pack!("th-lo", "0293cfe94a3a344c308365e348570427d6436f7bcc737da961d69eedc4c2b7d8", 36_804_870, ["th", "lo"]),
    pack!("tk", "17c8a03f92f6a80f3d20536fea81b685b8fe801f7b2226c767cf0f27fb27c967", 36_778_359, ["tk"]),
    pack!("tr-az", "8c24de3262e4615cb0734a32be7ebf9e48eaddf60d9a9bfd4f95d16bb0691a78", 31_313_496, ["tr", "az"]),
    pack!("tt-ba", "3417ec872ce7cd9fff0935534a01d788d05b66d5c3e1b6c84f2b46d020442052", 37_754_681, ["tt", "ba"]),
    pack!("uz", "28593eb4d94907077162a508c3953913e25ee1ae7e1c49888812e86e4a955546", 34_192_838, ["uz"]),
    pack!("vi", "57435cb0ccc03aabd571b15fe550dcb5474f7abc75d4e7f541aaa7d5cf6d25fe", 36_794_068, ["vi"]),
    pack!("yue", "8e7cce5aed5c546930259bb7f0eb5073b72194c2a403775b5b30e00c32fec29e", 39_728_127, ["yue"]),
    pack!("zh", "533cd1ccf30fc6f4e0308dfa81f80f0323bacc51a927c1850a24e7a8e176bb59", 37_248_428, ["zh"]),
];

/// The model for a language such as "ko". `None` if there is none.
pub fn pack_for(language: &str) -> Option<&'static Pack> { PACKS.iter().find(|p| p.languages.contains(&language)) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_has_one_model() {
        let mut all: Vec<&str> = PACKS.iter().flat_map(|p| p.languages).copied().collect();
        let count = all.len();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), count);
        assert_eq!(pack_for("en").unwrap().file.0, "models/en-ru-uk.tzf.gz");
        assert!(pack_for("xx").is_none());
        for (name, item) in PACKS.iter().map(|p| p.file).chain([LID]) { assert!(item.sha256.len() == 64 && item.url.ends_with(&name["models/".len()..]), "{name}"); }
    }
}
