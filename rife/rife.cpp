// Frame generation for graphics cards that NVIDIA's own doesn't work on: the RIFE
// model (https://github.com/hzwer/ECCV2022-RIFE), run by ncnn through Vulkan.
//
// The model only looks at pictures made smaller by `shrink`. What it says about their
// movement is then used to bend the full pictures, which keeps them sharp and makes
// large videos possible on smaller cards.
//
// `Warp` follows the one in https://github.com/nihui/rife-ncnn-vulkan (MIT license).

#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include <algorithm>
#include <string>
#include <vector>

#include "command.h"
#include "gpu.h"
#include "layer.h"
#include "net.h"
#include "pipeline.h"

#ifdef _WIN32
#define API extern "C" __declspec(dllexport)
#else
#define API extern "C" __attribute__((visibility("default")))
#endif

using namespace ncnn;

// The blobs of the model with the movement from the new picture to both others, and
// with how much of the first to take.
static const char* const FLOW = "327";
static const char* const MASK = "332";

#define HEAD                                                            \
    "#version 450\n"                                                    \
    "#if NCNN_fp16_storage\n"                                           \
    "#extension GL_EXT_shader_16bit_storage: require\n"                 \
    "#endif\n"                                                          \
    "#if NCNN_fp16_arithmetic\n"                                        \
    "#extension GL_EXT_shader_explicit_arithmetic_types_float16: require\n" \
    "#endif\n"

// Four bytes for a pixel: eight bits for each colour, or ten.
#define UNPACK                                                                          \
    "vec3 unpack(uint v) {\n"                                                           \
    "    if (p.deep != 0) return vec3(v & 1023u, (v >> 10) & 1023u, (v >> 20) & 1023u) / 1023.0;\n" \
    "    return vec3(v & 255u, (v >> 8) & 255u, (v >> 16) & 255u) / 255.0;\n"           \
    "}\n"

static const char SHRINK[] = HEAD R"(
layout (binding = 0) readonly buffer from { uint from_data[]; };
layout (binding = 1) writeonly buffer to { sfp to_data[]; };
layout (push_constant) uniform parameter { int w; int h; int outw; int outh; int cstep; int shrink; int deep; } p;
)" UNPACK R"(
void main()
{
    ivec2 at = ivec2(gl_GlobalInvocationID.xy);
    if (at.x >= p.outw || at.y >= p.outh || gl_GlobalInvocationID.z > 0) return;
    vec3 sum = vec3(0.0);
    for (int y = 0; y < p.shrink; y++)
        for (int x = 0; x < p.shrink; x++)
        {
            // The model needs certain sizes, so the edge is repeated.
            ivec2 s = min(at * p.shrink + ivec2(x, y), ivec2(p.w, p.h) - 1);
            sum += unpack(from_data[s.y * p.w + s.x]);
        }
    sum /= float(p.shrink * p.shrink);
    int i = at.y * p.outw + at.x;
    buffer_st1(to_data, i, afp(sum.r));
    buffer_st1(to_data, i + p.cstep, afp(sum.g));
    buffer_st1(to_data, i + p.cstep * 2, afp(sum.b));
}
)";

static const char FILL[] = HEAD R"(
layout (binding = 0) writeonly buffer to { sfp to_data[]; };
layout (push_constant) uniform parameter { int w; int h; float value; } p;
void main()
{
    ivec2 at = ivec2(gl_GlobalInvocationID.xy);
    if (at.x >= p.w || at.y >= p.h || gl_GlobalInvocationID.z > 0) return;
    buffer_st1(to_data, at.y * p.w + at.x, afp(p.value));
}
)";

static const char BLEND[] = HEAD R"(
layout (binding = 0) readonly buffer first { uint first_data[]; };
layout (binding = 1) readonly buffer second { uint second_data[]; };
layout (binding = 2) readonly buffer flow { sfp flow_data[]; };
layout (binding = 3) readonly buffer mask { sfp mask_data[]; };
layout (binding = 4) writeonly buffer to { uint to_data[]; };
layout (push_constant) uniform parameter { int w; int h; int inw; int inh; int cstep; int shrink; int deep; } p;
)" UNPACK R"(
vec3 one(ivec2 at) { at = clamp(at, ivec2(0), ivec2(p.w, p.h) - 1); return unpack(first_data[at.y * p.w + at.x]); }
vec3 two(ivec2 at) { at = clamp(at, ivec2(0), ivec2(p.w, p.h) - 1); return unpack(second_data[at.y * p.w + at.x]); }
vec4 moves(ivec2 at)
{
    int i = at.y * p.inw + at.x;
    return vec4(buffer_ld1(flow_data, i), buffer_ld1(flow_data, i + p.cstep),
                buffer_ld1(flow_data, i + p.cstep * 2), buffer_ld1(flow_data, i + p.cstep * 3));
}
float share(ivec2 at) { return float(buffer_ld1(mask_data, at.y * p.inw + at.x)); }
void main()
{
    ivec2 at = ivec2(gl_GlobalInvocationID.xy);
    if (at.x >= p.w || at.y >= p.h || gl_GlobalInvocationID.z > 0) return;
    // Between the four values of the small picture around this place.
    vec2 small = (vec2(at) + 0.5) / float(p.shrink) - 0.5;
    ivec2 last = ivec2(p.inw, p.inh) - 1;
    ivec2 a = clamp(ivec2(floor(small)), ivec2(0), last), b = min(a + 1, last);
    vec2 f = clamp(small - vec2(a), 0.0, 1.0);
    vec4 flow = mix(mix(moves(a), moves(ivec2(b.x, a.y)), f.x), mix(moves(ivec2(a.x, b.y)), moves(b), f.x), f.y);
    float part = mix(mix(share(a), share(ivec2(b.x, a.y)), f.x), mix(share(ivec2(a.x, b.y)), share(b), f.x), f.y);
    flow *= float(p.shrink);

    vec2 s = vec2(at) + flow.xy;
    ivec2 i = ivec2(floor(s));
    f = s - vec2(i);
    vec3 c1 = mix(mix(one(i), one(i + ivec2(1, 0)), f.x), mix(one(i + ivec2(0, 1)), one(i + 1), f.x), f.y);
    s = vec2(at) + flow.zw;
    i = ivec2(floor(s));
    f = s - vec2(i);
    vec3 c2 = mix(mix(two(i), two(i + ivec2(1, 0)), f.x), mix(two(i + ivec2(0, 1)), two(i + 1), f.x), f.y);

    vec3 c = clamp(mix(c2, c1, part), 0.0, 1.0);
    uvec3 v = uvec3(c * (p.deep != 0 ? 1023.0 : 255.0) + 0.5);
    to_data[at.y * p.w + at.x] = p.deep != 0 ? v.r | v.g << 10 | v.b << 20 | 3u << 30 : v.r | v.g << 8 | v.b << 16 | 255u << 24;
}
)";

// Moves each pixel of a picture, or of a stack of them.
static const char WARP[] = HEAD R"(
layout (binding = 0) readonly buffer image_blob { PIXEL image_blob_data[]; };
layout (binding = 1) readonly buffer flow_blob { sfp flow_blob_data[]; };
layout (binding = 2) writeonly buffer top_blob { PIXEL top_blob_data[]; };
layout (push_constant) uniform parameter { int w; int h; int c; int cstep; int flow_cstep; } p;
void main()
{
    ivec3 at = ivec3(gl_GlobalInvocationID);
    if (at.x >= p.w || at.y >= p.h || at.z >= p.c) return;
    int i = at.y * p.w + at.x;
    vec2 s = vec2(at.xy) + vec2(buffer_ld1(flow_blob_data, i), buffer_ld1(flow_blob_data, p.flow_cstep + i));
    ivec2 last = ivec2(p.w, p.h) - 1;
    ivec2 a = ivec2(floor(s));
    VALUE fx = VALUE(afp(s.x - float(a.x))), fy = VALUE(afp(s.y - float(a.y)));
    ivec2 b = clamp(a + 1, ivec2(0), last);
    a = clamp(a, ivec2(0), last);
    int z = at.z * p.cstep;
    VALUE v0 = LOAD(image_blob_data, z + a.y * p.w + a.x), v1 = LOAD(image_blob_data, z + a.y * p.w + b.x);
    VALUE v2 = LOAD(image_blob_data, z + b.y * p.w + a.x), v3 = LOAD(image_blob_data, z + b.y * p.w + b.x);
    STORE(top_blob_data, z + i, mix(mix(v0, v1, fx), mix(v2, v3, fx), fy));
}
)";

static Pipeline* pipeline(const VulkanDevice* gpu, const Option& opt, std::string code, int bindings_z = 1)
{
    std::vector<uint32_t> spirv;
    if (compile_spirv_module(code.c_str(), (int)code.size(), opt, spirv) != 0) return 0;
    Pipeline* made = new Pipeline(gpu);
    made->set_optimal_local_size_xyz(8, 8, bindings_z);
    if (made->create(spirv.data(), spirv.size() * 4, std::vector<vk_specialization_type>()) != 0)
    {
        delete made;
        return 0;
    }
    return made;
}

static std::string replaced(std::string text, const char* from, const char* to)
{
    for (size_t at = 0; (at = text.find(from, at)) != std::string::npos; at += strlen(to)) text.replace(at, strlen(from), to);
    return text;
}

class Warp : public Layer
{
public:
    Warp()
    {
        support_vulkan = true;
        support_vulkan_packing = true;
        one = four = 0;
    }

    virtual int create_pipeline(const Option& opt)
    {
        if (!vkdev) return 0;
        std::string code = replaced(replaced(replaced(replaced(WARP, "PIXEL", "sfp"), "VALUE", "afp"), "LOAD", "buffer_ld1"), "STORE", "buffer_st1");
        one = pipeline(vkdev, opt, code, 4);
        code = replaced(replaced(replaced(replaced(WARP, "PIXEL", "sfpvec4"), "VALUE", "afpvec4"), "LOAD", "buffer_ld4"), "STORE", "buffer_st4");
        four = pipeline(vkdev, opt, code, 4);
        return one && four ? 0 : -1;
    }

    virtual int destroy_pipeline(const Option&)
    {
        delete one;
        delete four;
        one = four = 0;
        return 0;
    }

    virtual int forward(const std::vector<VkMat>& bottom, std::vector<VkMat>& top, VkCompute& cmd, const Option& opt) const
    {
        const VkMat& image = bottom[0];
        VkMat flow;
        vkdev->convert_packing(bottom[1], flow, 1, cmd, opt);
        top[0].create(image.w, image.h, image.c, image.elemsize, image.elempack, opt.blob_vkallocator);
        if (top[0].empty() || flow.empty()) return -100;

        std::vector<VkMat> bindings(3);
        bindings[0] = image;
        bindings[1] = flow;
        bindings[2] = top[0];
        std::vector<vk_constant_type> constants(5);
        constants[0].i = image.w;
        constants[1].i = image.h;
        constants[2].i = image.c;
        constants[3].i = (int)image.cstep;
        constants[4].i = (int)flow.cstep;
        cmd.record_pipeline(image.elempack == 4 ? four : one, bindings, constants, top[0]);
        return 0;
    }

private:
    Pipeline* one;
    Pipeline* four;
};

DEFINE_LAYER_CREATOR(Warp)

struct Picture
{
    uint64_t id;
    VkMat full;
    VkMat small;
};

struct Rife
{
    VulkanDevice* gpu;
    Net net;
    Pipeline *shrinker, *filler, *blender;
    VkAllocator *blobs, *staging;
    int w, h, deep, shrink;
    // The last two, because each is needed for two pairs.
    Picture pictures[2];

    Rife() : gpu(0), shrinker(0), filler(0), blender(0), blobs(0), staging(0), w(0), h(0), deep(0), shrink(1) { forget(); }

    void forget()
    {
        for (int i = 0; i < 2; i++) pictures[i] = Picture();
    }

    ~Rife()
    {
        forget();
        delete shrinker;
        delete filler;
        delete blender;
        net.clear();
        if (blobs) gpu->reclaim_blob_allocator(blobs);
        if (staging) gpu->reclaim_staging_allocator(staging);
    }

    Option options() const
    {
        Option opt = net.opt;
        opt.blob_vkallocator = opt.workspace_vkallocator = blobs;
        opt.staging_vkallocator = staging;
        return opt;
    }

    Picture* find(uint64_t id)
    {
        for (int i = 0; i < 2; i++)
            if (id && pictures[i].id == id) return &pictures[i];
        return 0;
    }
};

static int fail(char* why, int size, const char* text)
{
    snprintf(why, size, "%s", text);
    return -1;
}

// A card from NVIDIA first, then others that aren't part of the processor.
static int choose(int processor)
{
    int best = -1, points = -1;
    for (int i = 0; i < get_gpu_count(); i++)
    {
        const GpuInfo& info = get_gpu_info(i);
        // 0: a card. 1: part of the processor. 3: the processor itself.
        if (info.type() == 3 && !processor) continue;
        int p = (info.type() == 0 ? 2 : 0) + (info.vendor_id() == 0x10de ? 1 : 0);
        if (p > points) best = i, points = p;
    }
    return best;
}

/// Gets the model ready. Returns null and says why if that doesn't work.
API Rife* rife_open(const char* param, const char* bin, int processor, char* why, int why_size)
{
    if (create_gpu_instance() != 0) return fail(why, why_size, "Vulkan isn't available"), (Rife*)0;
    int index = choose(processor);
    if (index < 0) return fail(why, why_size, "No graphics card with Vulkan found"), (Rife*)0;

    Rife* r = new Rife;
    r->gpu = get_gpu_device(index);
    Option& opt = r->net.opt;
    opt.use_vulkan_compute = true;
    // Half as exact is just as good here, and much faster on RTX cards.
    opt.use_fp16_packed = opt.use_fp16_storage = opt.use_fp16_arithmetic = true;
    opt.num_threads = 1;
    r->net.set_vulkan_device(r->gpu);
    r->net.register_custom_layer("rife.Warp", Warp_layer_creator);
    if (r->net.load_param(param) != 0 || r->net.load_model(bin) != 0)
    {
        delete r;
        return fail(why, why_size, "The model for frame generation is missing"), (Rife*)0;
    }
    r->blobs = r->gpu->acquire_blob_allocator();
    r->staging = r->gpu->acquire_staging_allocator();
    r->shrinker = pipeline(r->gpu, opt, SHRINK);
    r->filler = pipeline(r->gpu, opt, FILL);
    r->blender = pipeline(r->gpu, opt, BLEND);
    if (!r->shrinker || !r->filler || !r->blender)
    {
        delete r;
        return fail(why, why_size, "The graphics card can't do this"), (Rife*)0;
    }
    snprintf(why, why_size, "%s", get_gpu_info(index).device_name());
    return r;
}

/// Has to happen before the app ends, because drivers don't like to be left behind.
API void rife_close(Rife* r)
{
    delete r;
    destroy_gpu_instance();
}

/// Lets go of all pictures, and of the memory for the last size.
API void rife_forget(Rife* r)
{
    r->forget();
    r->blobs->clear();
    r->staging->clear();
    r->w = 0;
}

API int rife_has(Rife* r, uint64_t id)
{
    return r->find(id) != 0;
}

/// Puts a picture of `w * h` pixels of four bytes on the card, which holds two.
/// The one that goes is the older one, unless that is `keep`.
API int rife_put(Rife* r, uint64_t id, uint64_t keep, int w, int h, int deep, int shrink, const uint32_t* pixels)
{
    if (r->w != w || r->h != h || r->deep != deep || r->shrink != shrink)
    {
        rife_forget(r);
        r->w = w, r->h = h, r->deep = deep, r->shrink = shrink;
    }
    Picture& p = r->pictures[r->pictures[0].id == keep || (r->pictures[1].id != keep && r->pictures[1].id < r->pictures[0].id)];
    p = Picture();

    Option opt = r->options();
    VkCompute cmd(r->gpu);
    Mat all(w, h, (void*)pixels, (size_t)4u);
    cmd.record_clone(all, p.full, opt);
    // The model halves pictures five times.
    int outw = ((w + shrink - 1) / shrink + 31) / 32 * 32, outh = ((h + shrink - 1) / shrink + 31) / 32 * 32;
    p.small.create(outw, outh, 3, opt.use_fp16_storage ? 2u : 4u, 1, r->blobs);
    if (p.full.empty() || p.small.empty()) return -100;

    std::vector<VkMat> bindings(2);
    bindings[0] = p.full;
    bindings[1] = p.small;
    std::vector<vk_constant_type> constants(7);
    constants[0].i = w;
    constants[1].i = h;
    constants[2].i = outw;
    constants[3].i = outh;
    constants[4].i = (int)p.small.cstep;
    constants[5].i = shrink;
    constants[6].i = deep;
    VkMat size;
    size.w = outw, size.h = outh, size.c = 1;
    cmd.record_pipeline(r->shrinker, bindings, constants, size);
    int done = cmd.submit_and_wait();
    if (done == 0) p.id = id;
    return done;
}

/// Makes the picture at `time`, from 0 to 1, between two that were put on the card.
API int rife_between(Rife* r, uint64_t first, uint64_t second, float time, uint32_t* out)
{
    Picture *a = r->find(first), *b = r->find(second);
    if (!a || !b) return -1;
    Option opt = r->options();
    VkCompute cmd(r->gpu);

    VkMat when;
    when.create(a->small.w, a->small.h, 1, a->small.elemsize, 1, r->blobs);
    if (when.empty()) return -100;
    {
        std::vector<VkMat> bindings(1, when);
        std::vector<vk_constant_type> constants(3);
        constants[0].i = when.w;
        constants[1].i = when.h;
        constants[2].f = time;
        cmd.record_pipeline(r->filler, bindings, constants, when);
    }

    VkMat flow, mask;
    {
        Extractor ex = r->net.create_extractor();
        ex.set_light_mode(true);
        ex.set_blob_vkallocator(r->blobs);
        ex.set_workspace_vkallocator(r->blobs);
        ex.set_staging_vkallocator(r->staging);
        ex.input("in0", a->small);
        ex.input("in1", b->small);
        ex.input("in2", when);
        VkMat packed;
        int done = ex.extract(FLOW, packed, cmd);
        if (done == 0) r->gpu->convert_packing(packed, flow, 1, cmd, opt);
        packed = VkMat();
        if (done == 0) done = ex.extract(MASK, packed, cmd);
        if (done == 0) r->gpu->convert_packing(packed, mask, 1, cmd, opt);
        if (done != 0 || flow.empty() || mask.empty()) return done ? done : -100;
    }

    VkMat made;
    made.create(r->w, r->h, (size_t)4u, 1, r->blobs);
    if (made.empty()) return -100;
    std::vector<VkMat> bindings(5);
    bindings[0] = a->full;
    bindings[1] = b->full;
    bindings[2] = flow;
    bindings[3] = mask;
    bindings[4] = made;
    std::vector<vk_constant_type> constants(7);
    constants[0].i = r->w;
    constants[1].i = r->h;
    constants[2].i = flow.w;
    constants[3].i = flow.h;
    constants[4].i = (int)flow.cstep;
    constants[5].i = r->shrink;
    constants[6].i = r->deep;
    cmd.record_pipeline(r->blender, bindings, constants, made);

    Mat result;
    cmd.record_clone(made, result, opt);
    int done = cmd.submit_and_wait();
    if (done != 0) return done;
    if (result.empty()) return -100;
    memcpy(out, result.data, (size_t)r->w * r->h * 4);
    return 0;
}
