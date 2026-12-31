#include "engine/chvox/storyteller.h"

#include "engine/framework/assets/gguf_metadata.h"
#include "engine/framework/assets/tensor_source.h"
#include "engine/framework/core/backend_weight_store.h"
#include "engine/framework/core/execution_context.h"
#include "engine/framework/core/prepared_graph.h"
#include "engine/framework/modules/speech_encoders/wav2vec2_encoder.h"
#include "engine/framework/modules/vocoders/vocos_vocoder.h"

#include <algorithm>
#include <cmath>
#include <stdexcept>

namespace chvox {
namespace {

namespace core = engine::core;
namespace assets = engine::assets;
namespace modules = engine::modules;
using Source = std::shared_ptr<const assets::TensorSource>;

constexpr float kPi = 3.14159265358979323846F;
constexpr int64_t kBands = 100, kFeatures = 768;
constexpr float kRate = 24000, kHop = 256;
// The first and last features are about the very start and end only if there is a little silence around the sound.
constexpr size_t kBefore = 200, kAfter = 520;
constexpr float kFeaturesPerSecond = 50;

modules::Wav2Vec2EncoderRuntime load_encoder(const Source & source, const core::BackendConfig & backend) {
    modules::Wav2Vec2EncoderConfig config;
    config.hidden_size = kFeatures;
    config.intermediate_size = 3072;
    config.num_hidden_layers = config.output_hidden_layer = 12;
    config.num_attention_heads = 12;
    config.apply_encoder_input_layer_norm = true;
    config.apply_final_layer_norm = false;
    config.feature_extractor_norm = modules::Wav2Vec2FeatureExtractorNorm::FirstLayerGroupNorm;
    config.encoder_layer_norm_order = modules::Wav2Vec2EncoderLayerNormOrder::PostNorm;
    modules::Wav2Vec2EncoderWeightBinding names;
    names.layer.post_attention_layer_norm = "layer_norm";
    names.projection_storage_type = names.attention_storage_type = names.feed_forward_storage_type =
        assets::TensorStorageType::Native;
    return modules::Wav2Vec2EncoderRuntime::load_from_tensor_source(
        assets::make_prefixed_tensor_source(source, "hubert"), backend, config, names);
}

// Mixes the two nearest features for each frame.
std::vector<float> in_frames(const std::vector<float> & features, int64_t count, int64_t frames) {
    std::vector<float> out(static_cast<size_t>(frames * kFeatures));
    for (int64_t frame = 0; frame < frames; ++frame) {
        const float place = std::min(frame * kHop / kRate * kFeaturesPerSecond, count - 1.001F);
        const auto below = static_cast<int64_t>(place);
        const float part = place - below;
        const float * a = features.data() + below * kFeatures;
        for (int64_t i = 0; i < kFeatures; ++i) {
            out[frame * kFeatures + i] = a[i] * (1 - part) + a[i + kFeatures] * part;
        }
    }
    return out;
}

// Where the harmonics of a voice this high are in the mel spectrogram, how high it is, and whether there is a pitch.
void describe_pitch(float pitch, float * out) {
    std::fill(out, out + kBands + 2, 0.0F);
    if (pitch <= 0) return;
    const float top = std::log(1 + kRate / 2 / 700), height = std::max(pitch, 50.0F);
    for (int64_t band = 0; band < kBands; ++band) {
        const float middle = 700 * std::expm1((band + 1) / (kBands + 1.0F) * top);
        const float width = (700 + middle) * top / (kBands + 1);
        out[band] = std::cos(2 * kPi * middle / height) * std::max(0.0F, 1 - 2 * width / height);
    }
    out[kBands] = std::log2(height / 180);
    out[kBands + 1] = 1;
}

}  // namespace

struct Storyteller::Shared {
    core::ExecutionContext execution;
    Source source;
    modules::Wav2Vec2EncoderRuntime encoder;
    modules::VocosVocoder vocoder;

    Shared(const std::string & file, const core::BackendConfig & backend)
        : execution(backend),
          source(assets::open_tensor_source(file)),
          encoder(load_encoder(source, backend)),
          vocoder(assets::make_prefixed_tensor_source(source, "vocos"), execution, {}) {
        source->release_storage();
    }
};

struct Storyteller::Voice {
    struct Block {
        ggml_tensor *norm_attention, *norm_attention_bias, *make, *join;
        ggml_tensor *norm_think, *norm_think_bias, *widen, *widen_bias, *narrow, *narrow_bias;
    };

    core::ExecutionContext & execution;
    core::BackendWeightStore store;
    int64_t width, heads, memory, delay;
    float usual_pitch, pitch_spread;
    ggml_tensor *norm_in, *norm_in_bias, *read, *read_bias, *read_pitch, *read_pitch_bias;
    ggml_tensor *norm_out, *norm_out_bias, *draw, *draw_bias, *middle, *spread;
    std::vector<Block> blocks;

    std::unique_ptr<core::PreparedGraph> graph;
    ggml_tensor *features, *pitch, *places, *mask, *mel;
    int64_t frames = 0;

    Voice(const std::string & file, core::ExecutionContext & execution)
        : execution(execution), store(execution.backend(), execution.backend_type(), "storyteller", 1 << 20) {
        const Source source = assets::open_tensor_source(file);
        const assets::GgufMetadata about(file);
        width = about.require_int("storyteller.width");
        heads = about.require_int("storyteller.heads");
        memory = about.require_int("storyteller.memory");
        delay = about.require_int("storyteller.delay");
        usual_pitch = about.require_f32("storyteller.usual_pitch");
        pitch_spread = about.require_f32("storyteller.pitch_spread");
        const auto get = [&](const std::string & name) {
            const auto full = "storyteller/" + name;
            return store.load_tensor(*source, full, assets::TensorStorageType::Native,
                                     source->require_metadata(full).shape).tensor;
        };
        norm_in = get("norm_in.weight"), norm_in_bias = get("norm_in.bias");
        read = get("read.weight"), read_bias = get("read.bias");
        read_pitch = get("read_pitch.weight"), read_pitch_bias = get("read_pitch.bias");
        for (int64_t i = 0; i < about.require_int("storyteller.blocks"); ++i) {
            const auto of = [&](const char * name) { return get("blocks." + std::to_string(i) + "." + name); };
            blocks.push_back({of("norm_attention.weight"), of("norm_attention.bias"), of("make.weight"),
                              of("join.weight"), of("norm_think.weight"), of("norm_think.bias"), of("widen.weight"),
                              of("widen.bias"), of("narrow.weight"), of("narrow.bias")});
        }
        norm_out = get("norm_out.weight"), norm_out_bias = get("norm_out.bias");
        draw = get("draw.weight"), draw_bias = get("draw.bias");
        middle = get("middle"), spread = get("spread");
        store.upload();
        source->release_storage();
    }

    void build(int64_t wanted) {
        if (graph && frames == wanted) return;
        frames = wanted;
        const int64_t length = frames + delay;
        graph = std::make_unique<core::PreparedGraph>(execution,
            core::PreparedGraphConfig{"storyteller", 4 << 20, 2048});
        ggml_context * ctx = graph->build_context().ggml;
        const auto input = [&](ggml_type type, int64_t across, int64_t down) {
            auto * tensor = ggml_new_tensor_2d(ctx, type, across, down);
            ggml_set_input(tensor);
            return tensor;
        };
        const auto linear = [&](ggml_tensor * x, ggml_tensor * weight, ggml_tensor * bias) {
            x = ggml_mul_mat(ctx, weight, x);
            ggml_mul_mat_set_prec(x, GGML_PREC_F32);
            return bias ? ggml_add(ctx, x, bias) : x;
        };
        const auto norm = [&](ggml_tensor * x, ggml_tensor * weight, ggml_tensor * bias) {
            return ggml_add(ctx, ggml_mul(ctx, ggml_norm(ctx, x, 1e-5F), weight), bias);
        };
        features = input(GGML_TYPE_F32, kFeatures, length);
        pitch = input(GGML_TYPE_F32, kBands + 2, length);
        places = ggml_new_tensor_1d(ctx, GGML_TYPE_I32, length);
        ggml_set_input(places);
        mask = input(GGML_TYPE_F16, length, length);

        const int64_t each = width / heads;
        auto * x = ggml_add(ctx, linear(norm(features, norm_in, norm_in_bias), read, read_bias),
                            linear(pitch, read_pitch, read_pitch_bias));
        for (const auto & block : blocks) {
            auto * made = linear(norm(x, block.norm_attention, block.norm_attention_bias), block.make, nullptr);
            // The query, key and value of each frame are side by side.
            const auto part = [&](int64_t which) {
                auto * part = ggml_view_3d(ctx, made, each, heads, length, each * sizeof(float), made->nb[1],
                                           which * width * sizeof(float));
                if (which < 2) {
                    part = ggml_rope_ext(ctx, part, places, nullptr, int(each), GGML_ROPE_TYPE_NORMAL, 0, 1000, 1, 0,
                                         1, 0, 0);
                }
                return ggml_cont(ctx, ggml_permute(ctx, part, 0, 2, 1, 3));
            };
            auto * query = part(0), * key = part(1), * value = part(2);
            auto * found = ggml_flash_attn_ext(ctx, query, key, value, mask, 1 / std::sqrt(float(each)), 0, 0);
            ggml_flash_attn_ext_set_prec(found, GGML_PREC_F32);
            x = ggml_add(ctx, x, linear(ggml_reshape_2d(ctx, found, width, length), block.join, nullptr));
            auto * wide = linear(norm(x, block.norm_think, block.norm_think_bias), block.widen, block.widen_bias);
            x = ggml_add(ctx, x, linear(ggml_gelu_erf(ctx, wide), block.narrow, block.narrow_bias));
        }
        x = linear(norm(x, norm_out, norm_out_bias), draw, draw_bias);
        mel = ggml_add(ctx, ggml_mul(ctx, x, spread), middle);
        ggml_set_output(mel);
        ggml_build_forward_expand(graph->graph(), mel);
        graph->allocate();
    }

    void fill_fixed_inputs() const {
        const int64_t length = frames + delay;
        std::vector<int32_t> order(static_cast<size_t>(length));
        // A frame looks at itself and at those before it, but not too far back.
        std::vector<ggml_fp16_t> allowed(static_cast<size_t>(length * length), ggml_fp32_to_fp16(-INFINITY));
        for (int64_t now = 0; now < length; ++now) {
            order[now] = int32_t(now);
            for (int64_t then = std::max<int64_t>(0, now - memory + 1); then <= now; ++then) {
                allowed[now * length + then] = ggml_fp32_to_fp16(0);
            }
        }
        ggml_backend_tensor_set(places, order.data(), 0, ggml_nbytes(places));
        ggml_backend_tensor_set(mask, allowed.data(), 0, ggml_nbytes(mask));
    }

    std::vector<float> spectrogram(std::vector<float> heard, const std::vector<float> & heights) {
        build(static_cast<int64_t>(heights.size()));
        const int64_t length = frames + delay;
        // It answers a little late, so that it hears what follows a sound. The last features are repeated for that.
        for (int64_t i = 0; i < delay; ++i) {
            heard.insert(heard.end(), heard.begin() + (frames - 1) * kFeatures, heard.begin() + frames * kFeatures);
        }
        std::vector<float> described(static_cast<size_t>(length * (kBands + 2)));
        for (int64_t frame = 0; frame < frames; ++frame) {
            describe_pitch(heights[frame], described.data() + frame * (kBands + 2));
        }
        ggml_backend_tensor_set(features, heard.data(), 0, ggml_nbytes(features));
        ggml_backend_tensor_set(pitch, described.data(), 0, ggml_nbytes(pitch));
        fill_fixed_inputs();  // the space of an input may be used again for something else
        graph->compute();
        ggml_backend_synchronize(execution.backend());
        std::vector<float> out(static_cast<size_t>(frames * kBands));
        ggml_backend_tensor_get(mel, out.data(), delay * kBands * sizeof(float), out.size() * sizeof(float));
        return out;
    }
};

Storyteller::Storyteller(const std::string & file, core::BackendConfig backend)
    : shared_(std::make_unique<Shared>(file, backend)) {}
Storyteller::~Storyteller() = default;
void Storyteller::speak_as(const std::string & file) { voice_ = std::make_unique<Voice>(file, shared_->execution); }
float Storyteller::usual_pitch() const { return voice_ ? voice_->usual_pitch : 0; }
float Storyteller::pitch_spread() const { return voice_ ? voice_->pitch_spread : 0; }

std::vector<float> Storyteller::convert(const std::vector<float> & sound, const std::vector<float> & pitch, size_t first) {
    if (!voice_) throw std::logic_error("There is no voice to speak with yet.");
    const auto frames = static_cast<int64_t>(pitch.size());
    if (sound.empty() || first + 2 > pitch.size()) throw std::invalid_argument("There is nothing to convert.");
    std::vector<float> padded(kBefore + sound.size() + kAfter);
    std::copy(sound.begin(), sound.end(), padded.begin() + kBefore);
    const auto heard = shared_->encoder.encode(padded, 1, static_cast<int64_t>(padded.size()));
    auto mel = voice_->spectrogram(in_frames(heard.hidden_states, heard.tokens, frames), pitch);
    mel.erase(mel.begin(), mel.begin() + static_cast<std::ptrdiff_t>(first) * kBands);
    return shared_->vocoder.decode(mel);
}

}  // namespace chvox
