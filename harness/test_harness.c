/*
 * Minimal headless libretro frontend used by CI.
 * Loads a libretro core, runs a homebrew file for N frames with the
 * software renderer, and checks that real video came out.
 *
 * Usage: test_harness <core.so> <content.3dsx> <frames> <out.ppm>
 * Exit 0 = booted and drew something, non-zero = failure.
 */
#include <dlfcn.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "libretro.h"

static unsigned g_w, g_h;
static size_t g_pitch;
static uint32_t *g_last;       /* copy of the last real frame */
static unsigned long g_video_calls, g_dup_calls, g_audio_frames;

static void log_cb(enum retro_log_level level, const char *fmt, ...) {
    (void)level;
    va_list ap;
    va_start(ap, fmt);
    fputs("[core] ", stderr);
    vfprintf(stderr, fmt, ap);
    va_end(ap);
}

static bool env_cb(unsigned cmd, void *data) {
    switch (cmd) {
    case RETRO_ENVIRONMENT_GET_LOG_INTERFACE: {
        struct retro_log_callback *l = data;
        l->log = log_cb;
        return true;
    }
    case RETRO_ENVIRONMENT_GET_SYSTEM_DIRECTORY:
    case RETRO_ENVIRONMENT_GET_SAVE_DIRECTORY:
        *(const char **)data = "./ci-dirs";
        return true;
    case RETRO_ENVIRONMENT_SET_PIXEL_FORMAT:
        return *(enum retro_pixel_format *)data == RETRO_PIXEL_FORMAT_XRGB8888;
    case RETRO_ENVIRONMENT_GET_VARIABLE: {
        struct retro_variable *v = data;
        if (v->key && strstr(v->key, "graphics_api")) {
            v->value = "Software"; /* no GPU on CI machines */
            return true;
        }
        v->value = NULL;
        return false;
    }
    case RETRO_ENVIRONMENT_GET_VARIABLE_UPDATE:
        *(bool *)data = false;
        return true;
    case RETRO_ENVIRONMENT_GET_CORE_OPTIONS_VERSION:
        *(unsigned *)data = 0;
        return true;
    case RETRO_ENVIRONMENT_SET_VARIABLES:
    case RETRO_ENVIRONMENT_SET_SERIALIZATION_QUIRKS:
    case RETRO_ENVIRONMENT_SET_CONTROLLER_INFO:
    case RETRO_ENVIRONMENT_SET_INPUT_DESCRIPTORS:
    case RETRO_ENVIRONMENT_SET_GEOMETRY:
    case RETRO_ENVIRONMENT_SET_MESSAGE:
        return true;
    default:
        return false; /* includes SET_HW_RENDER: software only */
    }
}

static void video_cb(const void *data, unsigned w, unsigned h, size_t pitch) {
    g_video_calls++;
    if (!data) { g_dup_calls++; return; }
    if (data == RETRO_HW_FRAME_BUFFER_VALID) return;
    g_w = w; g_h = h; g_pitch = pitch;
    free(g_last);
    g_last = malloc(pitch * h);
    if (g_last) memcpy(g_last, data, pitch * h);
}

static size_t audio_batch_cb(const int16_t *d, size_t frames) {
    (void)d; g_audio_frames += frames; return frames;
}
static void audio_cb(int16_t l, int16_t r) { (void)l; (void)r; }
static void input_poll_cb(void) {}
static int16_t input_state_cb(unsigned p, unsigned d, unsigned i, unsigned id) {
    (void)p; (void)d; (void)i; (void)id; return 0;
}

#define SYM(name) do { name##_fn = dlsym(core, #name); \
    if (!name##_fn) { fprintf(stderr, "missing symbol %s\n", #name); return 2; } } while (0)

int main(int argc, char **argv) {
    if (argc < 5) { fprintf(stderr, "usage: %s core content frames out.ppm\n", argv[0]); return 2; }
    int frames = atoi(argv[3]);

    void *core = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!core) { fprintf(stderr, "dlopen failed: %s\n", dlerror()); return 2; }

    void (*retro_set_environment_fn)(retro_environment_t);
    void (*retro_set_video_refresh_fn)(retro_video_refresh_t);
    void (*retro_set_audio_sample_fn)(retro_audio_sample_t);
    void (*retro_set_audio_sample_batch_fn)(retro_audio_sample_batch_t);
    void (*retro_set_input_poll_fn)(retro_input_poll_t);
    void (*retro_set_input_state_fn)(retro_input_state_t);
    void (*retro_init_fn)(void);
    void (*retro_get_system_info_fn)(struct retro_system_info *);
    bool (*retro_load_game_fn)(const struct retro_game_info *);
    void (*retro_run_fn)(void);
    void (*retro_unload_game_fn)(void);
    void (*retro_deinit_fn)(void);
    SYM(retro_set_environment); SYM(retro_set_video_refresh);
    SYM(retro_set_audio_sample); SYM(retro_set_audio_sample_batch);
    SYM(retro_set_input_poll); SYM(retro_set_input_state);
    SYM(retro_init); SYM(retro_get_system_info); SYM(retro_load_game);
    SYM(retro_run); SYM(retro_unload_game); SYM(retro_deinit);

    retro_set_environment_fn(env_cb);
    retro_set_video_refresh_fn(video_cb);
    retro_set_audio_sample_fn(audio_cb);
    retro_set_audio_sample_batch_fn(audio_batch_cb);
    retro_set_input_poll_fn(input_poll_cb);
    retro_set_input_state_fn(input_state_cb);
    retro_init_fn();

    struct retro_system_info si;
    retro_get_system_info_fn(&si);
    printf("core: %s %s\n", si.library_name, si.library_version);

    struct retro_game_info gi = { argv[2], NULL, 0, NULL };
    if (!retro_load_game_fn(&gi)) { fprintf(stderr, "FAIL: retro_load_game returned false\n"); return 3; }

    for (int i = 0; i < frames; i++) retro_run_fn();

    printf("video calls: %lu (dup: %lu), audio frames: %lu\n", g_video_calls, g_dup_calls, g_audio_frames);
    if (!g_last || !g_w || !g_h) { fprintf(stderr, "FAIL: no video frame was produced\n"); return 4; }

    /* count non-black pixels + distinct colours (rough) in the last frame */
    unsigned long lit = 0, total = (unsigned long)g_w * g_h;
    uint32_t first_color = 0; int multi = 0;
    FILE *f = fopen(argv[4], "wb");
    if (f) fprintf(f, "P6\n%u %u\n255\n", g_w, g_h);
    for (unsigned y = 0; y < g_h; y++) {
        const uint32_t *row = (const uint32_t *)((const uint8_t *)g_last + y * g_pitch);
        for (unsigned x = 0; x < g_w; x++) {
            uint32_t px = row[x] & 0xFFFFFF;
            if (px) lit++;
            if (x == 0 && y == 0) first_color = px; else if (px != first_color) multi = 1;
            if (f) { fputc((px >> 16) & 255, f); fputc((px >> 8) & 255, f); fputc(px & 255, f); }
        }
    }
    if (f) fclose(f);
    printf("last frame: %ux%u, non-black pixels: %lu / %lu, more than one colour: %s\n",
           g_w, g_h, lit, total, multi ? "yes" : "no");

    retro_unload_game_fn();
    retro_deinit_fn();

    if (!lit || !multi) { fprintf(stderr, "FAIL: frame is blank / single colour\n"); return 5; }
    printf("PASS: core booted the homebrew and rendered a frame\n");
    return 0;
}
