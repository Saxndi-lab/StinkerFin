/* Stands in for NVIDIA's Video Effects libraries on computers without an RTX card.
 * Blends frames instead of generating them, and enlarges by repeating pixels.
 *
 *   mkdir standin
 *   x86_64-w64-mingw32-gcc -O2 -shared -o standin/NVVideoEffects.dll tools/nvidia-standin.c
 *   STINKERFIN_NVIDIA=standin stinkerfin.exe
 *
 * On Linux, use `gcc -fPIC` and keep the name. STANDIN_FAIL=VideoFrameGeneration:-17 makes
 * an effect fail to load, STANDIN_MS=20 makes every run slow. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifdef _WIN32
#include <windows.h>
#define API __declspec(dllexport)
#else
#include <unistd.h>
#define API
#define Sleep(ms) usleep((ms) * 1000)
#endif

typedef struct {
    unsigned width, height;
    int pitch, format, component;
    unsigned char pixel_bytes, component_bytes, components, planar, memory, colourspace, reserved[2];
    void *pixels, *delete_ptr, *delete_proc;
    unsigned long long bytes;
} Image;

typedef struct {
    char name[40];
    Image *src[2], *dst;
    unsigned width, height, multiplier, index, quality, deep;
    int loaded;
} Effect;

static void slow(void) {
    const char *ms = getenv("STANDIN_MS");
    if (ms) Sleep(atoi(ms));
}

API int NvVFX_CreateEffect(const char *name, void **out) {
    Effect *e = calloc(1, sizeof *e);
    snprintf(e->name, sizeof e->name, "%s", name);
    if (strcmp(name, "VideoFrameGeneration") && strcmp(name, "VideoSuperRes")) return -4;
    fprintf(stderr, "standin: create %s\n", name);
    *out = e;
    return 0;
}
API void NvVFX_DestroyEffect(void *e) {
    fprintf(stderr, "standin: destroy\n");
    free(e);
}
API int NvVFX_SetU32(void *effect, const char *name, unsigned v) {
    Effect *e = effect;
    if (!strcmp(name, "InputWidth")) e->width = v;
    else if (!strcmp(name, "InputHeight")) e->height = v;
    else if (!strcmp(name, "FrameMultiplier")) e->multiplier = v;
    else if (!strcmp(name, "FrameIndex")) e->index = v;
    else if (!strcmp(name, "QualityLevel")) e->quality = v;
    else if (!strcmp(name, "ImageEncodingMode")) e->deep = v;
    else if (strcmp(name, "Mode") && strcmp(name, "AutomaticShotChangeDetectionEnabled")) return -5;
    return 0;
}
API int NvVFX_SetF32(void *e, const char *name, float v) { return strcmp(name, "Strength") ? -5 : 0; }
API int NvVFX_SetString(void *e, const char *name, const char *v) { return strcmp(name, "ModelDir") ? -5 : 0; }
API int NvVFX_SetImage(void *effect, const char *name, Image *im) {
    Effect *e = effect;
    if (!(im->format == 6 && im->component == 1) && !(im->format == 13 && im->component == 11)) return -9;
    if (!strcmp(name, "SrcImage0")) e->src[0] = im;
    else if (!strcmp(name, "SrcImage1")) e->src[1] = im;
    else if (!strcmp(name, "DstImage0")) e->dst = im;
    else return -5;
    return 0;
}
API int NvVFX_SetCudaStream(void *e, const char *name, void *s) { return s ? 0 : -7; }
API int NvVFX_Load(void *effect) {
    Effect *e = effect;
    const char *fail = getenv("STANDIN_FAIL");
    size_t n = strlen(e->name);
    if (fail && !strncmp(fail, e->name, n)) return atoi(fail + n + 1);
    if (!strcmp(e->name, "VideoFrameGeneration") ? !e->width || !e->height : !e->src[0] || !e->dst) return -12;
    e->loaded = 1;
    fprintf(stderr, "standin: load %s quality %u deep %u\n", e->name, e->quality, e->deep);
    return 0;
}

static unsigned blend(unsigned a, unsigned b, unsigned i, unsigned n, int deep) {
    unsigned bits = deep ? 10 : 8, mask = deep ? 1023 : 255, out = deep ? 3u << 30 : 255u << 24;
    for (unsigned s = 0; s < 3 * bits; s += bits)
        out |= (((a >> s & mask) * (n - i) + (b >> s & mask) * i) / n) << s;
    return out;
}

API int NvVFX_Run(void *effect, int async) {
    Effect *e = effect;
    Image *a = e->src[0], *b = e->src[1], *d = e->dst;
    if (!e->loaded) return -12;
    slow();
    if (!strcmp(e->name, "VideoSuperRes")) {
        for (unsigned y = 0; y < d->height; y++) {
            uint32_t *from = (uint32_t *)((char *)a->pixels + y * a->height / d->height * a->pitch);
            uint32_t *to = (uint32_t *)((char *)d->pixels + y * d->pitch);
            for (unsigned x = 0; x < d->width; x++) to[x] = from[x * a->width / d->width];
        }
        return 0;
    }
    if (!b || a->width != e->width || b->height != e->height || !e->index || e->index >= e->multiplier) return -8;
    for (unsigned y = 0; y < d->height; y++) {
        uint32_t *p = (uint32_t *)((char *)a->pixels + y * a->pitch), *q = (uint32_t *)((char *)b->pixels + y * b->pitch);
        uint32_t *to = (uint32_t *)((char *)d->pixels + y * d->pitch);
        for (unsigned x = 0; x < d->width; x++) to[x] = blend(p[x], q[x], e->index, e->multiplier, a->format == 13);
    }
    return 0;
}
API int NvVFX_CudaStreamCreate(void **s) { *s = (void *)1; return 0; }
API int NvVFX_CudaStreamSynchronize(void *s) { return 0; }
API int NvCVImage_Alloc(Image *im, unsigned w, unsigned h, int format, int component, unsigned layout, unsigned memory, unsigned align) {
    memset(im, 0, sizeof *im);
    im->width = w, im->height = h, im->format = format, im->component = component, im->memory = memory;
    im->pitch = (w * 4 + 255) & ~255;
    im->pixels = calloc(h, im->pitch);
    return im->pixels ? 0 : -3;
}
API void NvCVImage_Dealloc(Image *im) { free(im->pixels); memset(im, 0, sizeof *im); }
API int NvCVImage_Transfer(const Image *a, Image *b, float scale, void *stream, Image *tmp) {
    if (a->width != b->width || a->height != b->height || a->format != b->format) return -8;
    memcpy(b->pixels, a->pixels, (size_t)a->height * a->pitch);
    return 0;
}
API const char *NvCV_GetErrorStringFromCode(int code) { return code ? "a stand-in error" : "success"; }
