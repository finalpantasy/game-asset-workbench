#pragma once

#include <filesystem>
#include <map>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

namespace gaw_jsfx {
namespace fs = std::filesystem;
using Stamp = std::pair<uintmax_t, fs::file_time_type>;

inline fs::path effects_root;
inline std::map<fs::path, Stamp> reads;
inline bool changed = false;

inline fs::path scoped_path(const char *name)
{
    std::error_code error;
    const auto resolved = fs::canonical(fs::u8path(name), error);
    if (error || effects_root.empty())
        return {};
    const auto relative = resolved.lexically_relative(effects_root);
    if (relative.empty() || relative.has_root_path() || *relative.begin() == "..")
        return {};
    return resolved;
}

inline bool inside(const char *name)
{
    return !scoped_path(name).empty();
}

inline bool observe_file(const char *name)
{
    const auto path = scoped_path(name);
    if (path.empty())
        return false;
    std::error_code error;
    if (!fs::is_regular_file(path, error))
        return false;
    const auto stamp = Stamp{fs::file_size(path), fs::last_write_time(path)};
    const auto [where, added] = reads.emplace(path, stamp);
    if (!added && where->second != stamp)
        changed = true;
    return !changed;
}

inline std::vector<std::string> dependencies()
{
    std::vector<std::string> paths;
    for (const auto &[path, stamp] : reads) {
        if (Stamp{fs::file_size(path), fs::last_write_time(path)} != stamp)
            changed = true;
        paths.push_back(path.lexically_relative(effects_root).generic_u8string());
    }
    if (changed)
        throw std::runtime_error("A JSFX or its resource changed during the operation");
    return paths;
}
}
