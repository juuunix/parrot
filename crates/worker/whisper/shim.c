// The parameter structs change between versions, so fill them here instead of mirroring them in Rust.
#include "whisper.h"
#include <stddef.h>

static void quiet(enum ggml_log_level level, const char *text, void *user) {
    (void)level; (void)text; (void)user;
}

struct whisper_context *yt_model_open(const char *path) {
    whisper_log_set(quiet, NULL);
    return whisper_init_from_file_with_params(path, whisper_context_default_params());
}

struct whisper_vad_context *yt_vad_open(const char *path) {
    whisper_log_set(quiet, NULL);
    return whisper_vad_init_from_file_with_params(path, whisper_vad_default_context_params());
}

static struct whisper_full_params params(const char *language) {
    struct whisper_full_params p = whisper_full_default_params(WHISPER_SAMPLING_BEAM_SEARCH);
    p.n_threads = 4;
    p.language = language;
    p.translate = false;
    // Passing in the previous text makes the model repeat sentences
    p.no_context = true;
    p.n_max_text_ctx = 0;
    p.print_progress = p.print_realtime = p.print_timestamps = p.print_special = false;
    return p;
}

int yt_transcribe(struct whisper_context *ctx, const float *samples, int n, const char *language) {
    return whisper_full(ctx, params(language), samples, n);
}

// Code of the spoken language, or NULL if it could not be detected
const char *yt_language(struct whisper_context *ctx, const float *samples, int n) {
    struct whisper_full_params p = params("auto");
    p.detect_language = true;
    if (whisper_full(ctx, p, samples, n) != 0) return NULL;
    return whisper_lang_str(whisper_full_lang_id(ctx));
}
