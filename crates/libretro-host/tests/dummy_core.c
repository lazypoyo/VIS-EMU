/* A tiny fake libretro core used only by the host's tests. */
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

typedef bool (*env_t)(unsigned, void *);
typedef void (*video_t)(const void *, unsigned, unsigned, size_t);
typedef size_t (*abatch_t)(const int16_t *, size_t);
typedef void (*asample_t)(int16_t, int16_t);
typedef void (*poll_t)(void);
typedef int16_t (*state_t)(unsigned, unsigned, unsigned, unsigned);

struct sysinfo { const char *name, *ver, *ext; bool fullpath, block; };
struct geom { unsigned bw, bh, mw, mh; float ar; };
struct timing { double fps, rate; };
struct avinfo { struct geom g; struct timing t; };
struct gameinfo { const char *path; const void *data; size_t size; const char *meta; };
struct variable { const char *key; const char *value; };

static env_t env; static video_t video; static poll_t poll; static state_t state;
static int software_requested = 0;
static uint32_t frame_no = 0;
enum { W = 64, H = 48, PITCH = W * 4 + 16 };

void retro_set_environment(env_t e) { env = e; }
void retro_set_video_refresh(video_t v) { video = v; }
void retro_set_audio_sample(asample_t a) { (void)a; }
void retro_set_audio_sample_batch(abatch_t a) { (void)a; }
void retro_set_input_poll(poll_t p) { poll = p; }
void retro_set_input_state(state_t s) { state = s; }
void retro_init(void) {}
void retro_deinit(void) {}
void retro_get_system_info(struct sysinfo *i) {
    memset(i, 0, sizeof *i); i->name = "DummyCore"; i->ver = "0.1"; i->ext = "bin"; i->fullpath = true;
}
void retro_get_system_av_info(struct avinfo *i) {
    i->g.bw = W; i->g.bh = H; i->g.mw = W; i->g.mh = H; i->g.ar = 0; i->t.fps = 120.0; i->t.rate = 32000;
}
bool retro_load_game(const struct gameinfo *g) {
    if (!g || !g->path || strstr(g->path, "refuse")) return false;
    int fmt = 1; /* XRGB8888 */
    if (!env(10, &fmt)) return false;
    struct variable v = { "dummy_graphics_api", NULL };
    if (env(15, &v) && v.value && strcmp(v.value, "Software") == 0) software_requested = 1;
    return true;
}
void retro_unload_game(void) {}
void retro_run(void) {
    static uint8_t buf[PITCH * H];
    poll();
    frame_no++;
    memset(buf, 0, sizeof buf);
    uint32_t *row0 = (uint32_t *)buf;
    row0[1] = 0x00112233u;                       /* R=0x11 G=0x22 B=0x33 */
    row0[2] = software_requested ? 0x0000FF00u : 0x00FF0000u; /* green if software was requested */
    if (state(0, 1, 0, 8)) row0[0] = 0x00FF0000u; /* button A held -> red pixel */
    video(buf, W, H, PITCH);
}
