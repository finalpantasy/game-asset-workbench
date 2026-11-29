#include "scope.hpp"
#include "ysfx.h"
#include "json.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <fstream>
#include <iostream>
#include <limits>
#include <stdexcept>
#include <string>
#include <vector>

using nlohmann::json;
namespace fs = std::filesystem;

namespace {
constexpr size_t block_size = 512;
constexpr int max_seconds = 1800;

void log_effect(intptr_t, ysfx_log_level, const char *message)
{
    static int count = 0;
    if (count++ < 12)
        std::cerr << std::string(message).substr(0, 800) << '\n';
}

json describe(ysfx_t *effect)
{
    json sliders = json::array();
    for (unsigned index = 0; index < ysfx_max_sliders; ++index) {
        if (!ysfx_slider_exists(effect, index))
            continue;
        ysfx_slider_curve_t curve{};
        ysfx_slider_get_curve(effect, index, &curve);
        json item{{"index", index + 1}, {"name", ysfx_slider_get_name(effect, index)},
                  {"default", curve.def}, {"minimum", curve.min}, {"maximum", curve.max}, {"step", curve.inc}};
        if (ysfx_slider_is_enum(effect, index)) {
            json choices = json::array();
            for (unsigned i = 0; i < ysfx_slider_get_enum_size(effect, index); ++i)
                choices.push_back(ysfx_slider_get_enum_name(effect, index, i));
            item["choices"] = std::move(choices);
        }
        sliders.push_back(std::move(item));
    }
    return {{"name", ysfx_get_name(effect)}, {"author", ysfx_get_author(effect)},
            {"inputs", ysfx_get_num_inputs(effect)}, {"outputs", ysfx_get_num_outputs(effect)},
            {"sliders", std::move(sliders)}};
}

json set_sliders(ysfx_t *effect, const json &changes)
{
    json applied = json::object();
    for (const auto &[name, value] : changes.items()) {
        if (name.empty() || name.size() > 3 || name.find_first_not_of("0123456789") != std::string::npos ||
            !value.is_number())
            throw std::runtime_error("Use JSFX slider numbers with numeric values");
        const auto index = static_cast<unsigned>(std::stoul(name));
        if (index < 1 || index > ysfx_max_sliders || !ysfx_slider_exists(effect, index - 1))
            throw std::runtime_error("The effect does not have slider " + name);
        const double setting = value.get<double>();
        ysfx_slider_curve_t curve{};
        ysfx_slider_get_curve(effect, index - 1, &curve);
        if (!std::isfinite(setting) || setting < curve.min || setting > curve.max ||
            (ysfx_slider_is_enum(effect, index - 1) && std::floor(setting) != setting))
            throw std::runtime_error("Slider " + name + " is outside the effect's range");
        ysfx_slider_set_value(effect, index - 1, setting, true);
    }
    for (unsigned i = 0; i < ysfx_max_sliders; ++i)
        if (ysfx_slider_exists(effect, i))
            applied[std::to_string(i + 1)] = ysfx_slider_get_value(effect, i);
    return applied;
}

std::array<size_t, 2> latency(ysfx_t *effect, unsigned rate, unsigned channels)
{
    const auto delay = ysfx_get_pdc_delay(effect);
    if (!std::isfinite(delay) || delay < 0 || delay > rate * 10 || std::floor(delay) != delay)
        throw std::runtime_error("JSFX latency must be a whole number of samples, up to ten seconds");
    uint32_t range[2];
    ysfx_get_pdc_channels(effect, range);
    std::array<size_t, 2> delays{};
    for (unsigned i = 0; i < channels; ++i)
        if (i >= range[0] && i < range[1])
            delays[i] = static_cast<size_t>(delay);
    if (delay && range[0] == range[1])
        throw std::runtime_error("The effect reported latency without a channel range");
    return delays;
}

json render(ysfx_t *effect, const json &request)
{
    const auto rate = request.at("sample_rate").get<unsigned>();
    const auto channels = request.at("channels").get<unsigned>();
    const auto frames = request.at("frames").get<size_t>();
    const auto tail = request.at("tail_samples").get<size_t>();
    const auto mix = request.at("mix").get<double>();
    const auto tempo = request.at("tempo_bpm").get<double>();
    if ((rate != 44100 && rate != 48000 && rate != 96000) || !channels || channels > 2 ||
        !frames || frames > rate * max_seconds || tail > rate * max_seconds - frames ||
        !(mix >= 0 && mix <= 1) || !(tempo >= 20 && tempo <= 300))
        throw std::runtime_error("Invalid audio shape or render settings");
    if (ysfx_get_num_inputs(effect) < channels || ysfx_get_num_outputs(effect) < channels)
        throw std::runtime_error("This effect needs an input recording that fits its audio pins");

    const auto source = fs::u8path(request.at("input").get<std::string>());
    const auto target = fs::u8path(request.at("output").get<std::string>());
    if (fs::file_size(source) != frames * channels * sizeof(float) || fs::exists(target))
        throw std::runtime_error("The input PCM or output path is invalid");
    std::ifstream input(source, std::ios::binary);
    std::ofstream output(target, std::ios::binary);
    if (!input || !output)
        throw std::runtime_error("Could not open the PCM files");

    ysfx_set_sample_rate(effect, rate);
    ysfx_set_block_size(effect, block_size);
    ysfx_init(effect);
    const auto sliders = set_sliders(effect, request.at("sliders"));
    const auto output_frames = frames + tail;
    std::array<float, block_size * 2> interleaved{}, mixed{};
    std::array<std::array<float, block_size>, 2> dry{}, wet{};
    const float *ins[]{dry[0].data(), dry[1].data()};
    float *outs[]{wet[0].data(), wet[1].data()};
    std::array<size_t, 2> delays{};
    size_t pad = 0;
    std::vector<float> dry_ring, wet_ring;
    for (size_t offset = 0; offset < output_frames + pad;) {
        const auto count = std::min(block_size, output_frames + pad - offset);
        const auto input_count = offset < frames ? std::min(count, frames - offset) : 0;
        interleaved.fill(0);
        if (input_count &&
            !input.read(reinterpret_cast<char *>(interleaved.data()), input_count * channels * sizeof(float)))
            throw std::runtime_error("The input PCM ended early");
        for (size_t frame = 0; frame < count; ++frame)
            for (unsigned channel = 0; channel < channels; ++channel)
                dry[channel][frame] = interleaved[frame * channels + channel];
        for (auto &channel : wet)
            channel.fill(0);
        const double time = static_cast<double>(offset) / rate;
        const ysfx_time_info_t transport{tempo, ysfx_playback_playing, time, time * tempo / 60, {4, 4}};
        ysfx_set_time_info(effect, &transport);
        ysfx_process_float(effect, ins, outs, channels, channels, static_cast<unsigned>(count));

        const auto block_delays = latency(effect, rate, channels);
        if (offset == 0) {
            delays = block_delays;
            pad = *std::max_element(delays.begin(), delays.end());
            dry_ring.resize((pad + 1) * channels);
            wet_ring.resize((pad + 1) * channels);
        } else if (delays != block_delays) {
            throw std::runtime_error("The effect changed its audio latency during the render");
        }
        size_t written = 0;
        for (size_t frame = 0; frame < count; ++frame) {
            const auto position = offset + frame;
            for (unsigned channel = 0; channel < channels; ++channel) {
                const auto slot = (position % (pad + 1)) * channels + channel;
                dry_ring[slot] = dry[channel][frame];
                wet_ring[slot] = wet[channel][frame];
                if (position >= pad) {
                    const auto output_frame = position - pad;
                    const auto dry_index = (output_frame % (pad + 1)) * channels + channel;
                    const auto wet_index = ((output_frame + delays[channel]) % (pad + 1)) * channels + channel;
                    const double value = dry_ring[dry_index] * (1 - mix) + wet_ring[wet_index] * mix;
                    if (!std::isfinite(value) || std::abs(value) > std::numeric_limits<float>::max())
                        throw std::runtime_error("The effect produced a non-finite audio sample");
                    mixed[written++] = static_cast<float>(value);
                }
            }
        }
        if (written && !output.write(reinterpret_cast<const char *>(mixed.data()), written * sizeof(float)))
            throw std::runtime_error("Could not write the rendered PCM");
        offset += count;
    }
    output.close();
    if (!output)
        throw std::runtime_error("Could not finish the rendered PCM");
    return {{"sample_rate", rate}, {"channels", channels}, {"sample_frames", output_frames},
            {"latency_samples", pad}, {"latency_by_channel", delays}, {"sliders", sliders}};
}

int invoke(int argc, const fs::path &request_path)
{
    try {
        if (argc != 2 || fs::file_size(request_path) > 65536)
            throw std::runtime_error("Pass a JSFX host request JSON file");
        std::ifstream input(request_path, std::ios::binary);
        const auto request = json::parse(input);
        const auto mode = request.at("mode").get<std::string>();
        if (mode != "inspect" && mode != "render")
            throw std::runtime_error("Use inspect or render");
        gaw_jsfx::effects_root = fs::canonical(fs::u8path(request.at("effects_root").get<std::string>()));
        if (!fs::is_directory(gaw_jsfx::effects_root))
            throw std::runtime_error("Choose a JSFX effects folder");
        const auto effect_path = request.at("effect").get<std::string>();
        if (!gaw_jsfx::observe_file(effect_path.c_str()))
            throw std::runtime_error("Choose a regular effect file inside the JSFX effects folder");
        ysfx_config_u config{ysfx_config_new()};
        const auto root = gaw_jsfx::effects_root.u8string();
        ysfx_set_import_root(config.get(), root.c_str());
        ysfx_set_data_root(config.get(), root.c_str());
        ysfx_set_log_reporter(config.get(), &log_effect);
        ysfx_register_builtin_audio_formats(config.get());
        ysfx_u effect{ysfx_new(config.get())};
        if (!ysfx_load_file(effect.get(), effect_path.c_str(), 0) ||
            !ysfx_compile(effect.get(), ysfx_compile_no_gfx | ysfx_compile_no_serialize))
            throw std::runtime_error("YSFX could not compile the selected effect");
        auto report = mode == "inspect" ? describe(effect.get()) : render(effect.get(), request);
        report["dependencies"] = gaw_jsfx::dependencies();
        std::cout << report.dump(-1, ' ', false, json::error_handler_t::replace) << '\n';
        return 0;
    } catch (const std::exception &error) {
        std::cerr << error.what() << '\n';
        return 1;
    }
}
}

#if defined(_WIN32)
int wmain(int argc, wchar_t **argv) { return invoke(argc, argc == 2 ? fs::path(argv[1]) : fs::path{}); }
#else
int main(int argc, char **argv) { return invoke(argc, argc == 2 ? fs::u8path(argv[1]) : fs::path{}); }
#endif
