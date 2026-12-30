#pragma once

#include "terlan.h"
#include <cstdint>
#include <cstring>
#include <fcntl.h>
#include <memory>
#include <sstream>
#include <stdexcept>
#include <string>
#include <string_view>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>
#include <vector>

namespace embedding {
constexpr size_t source_limit = 1 << 20;
constexpr size_t payload_limit = 8 << 20;

// A successful reply occupies one immutable file. Unlink it immediately.
// Only the root owns the mapping. Child views never outlive their root.
struct Mapping {
    const char *address;
    size_t size;

    explicit Mapping(const char *path) {
        int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
        if (fd < 0) throw std::runtime_error("Missing Terlan reply");
        struct stat info{};
        if (unlink(path) || fstat(fd, &info) || !S_ISREG(info.st_mode)
            || info.st_size <= 0 || info.st_size > 10 * 1024 * 1024) {
            close(fd);
            throw std::runtime_error("Invalid Terlan reply file");
        }
        size = info.st_size;
        void *base = mmap(nullptr, size, PROT_READ, MAP_PRIVATE, fd, 0);
        close(fd);
        if (base == MAP_FAILED) throw std::runtime_error("Cannot map Terlan reply");
        address = static_cast<const char *>(base);
    }
    Mapping(const Mapping &) = delete;
    Mapping &operator=(const Mapping &) = delete;
    ~Mapping() { munmap(const_cast<char *>(address), size); }
};
}

struct terlan_result {
    terlan_status_t status = TERLAN_HOST_ERROR;
    terlan_kind_t kind = TERLAN_NONE;
    std::string error;
    std::unique_ptr<embedding::Mapping> mapping;
    std::string_view payload;
    std::vector<terlan_result> children;
    int64_t scalar = 0;
    int64_t start = -1, stop = -1;

    const char *data() const { return status == TERLAN_OK ? payload.data() : error.c_str(); }
    size_t length() const { return status == TERLAN_OK ? payload.size() : error.size(); }
};

namespace embedding {
class Reader {
    std::string_view bytes;
    size_t nodes = 65536, available = payload_limit;

    static void require(bool valid) {
        if (!valid) throw std::runtime_error("Invalid Terlan reply");
    }

    // Same canonical integer format as vm.image.Writer.number.
    int64_t number() {
        require(!bytes.empty());
        unsigned tag = static_cast<unsigned char>(bytes.front());
        bytes.remove_prefix(1);
        if (tag < 252) return tag;
        size_t width = tag == 252 ? 2 : tag == 253 ? 4 : 8;
        require(tag < 255 && bytes.size() >= width);
        uint64_t word = 0;
        for (size_t i = 0; i < width; ++i)
            word = (word << 8) | static_cast<unsigned char>(bytes[i]);
        require(word >= (width == 2 ? 252ull : width == 4 ? 65536ull : 4294967296ull));
        bytes.remove_prefix(width);
        int64_t value;
        memcpy(&value, &word, sizeof value);
        return value;
    }

    void node(terlan_result &r, unsigned depth) {
        require(nodes && depth);
        --nodes;
        auto kind = number();
        require(kind >= TERLAN_DEFINED && kind <= TERLAN_SET);
        r.kind = static_cast<terlan_kind_t>(kind);
        r.scalar = number();
        size_t size = number();
        require(size <= available && size < bytes.size() && bytes[size] == 0);
        available -= size;
        r.payload = bytes.substr(0, size);
        bytes.remove_prefix(size + 1);
        size_t count = number();
        require(count <= nodes && (!count || kind >= TERLAN_LIST));
        r.children.reserve(count);
        for (size_t i = 0; i < count; ++i) node(r.children.emplace_back(), depth - 1);
        r.status = TERLAN_OK;
    }

public:
    std::string parse(terlan_result &r, const char *path, size_t length) {
        r.mapping = std::make_unique<Mapping>(path);
        bytes = {r.mapping->address, r.mapping->size};
        size_t newline = bytes.find('\n');
        require(newline <= 128);
        std::istringstream fields(std::string{bytes.substr(0, newline)});
        fields.imbue(std::locale::classic());
        std::string version, status, extra;
        size_t keep;
        require((fields >> version >> status >> keep >> r.start >> r.stop) && !(fields >> extra)
                && version == "TL2" && keep <= source_limit);
        bytes.remove_prefix(newline + 1);
        require(keep <= bytes.size());
        if (status == "ok") {
            std::string saved(bytes.substr(0, keep));
            bytes.remove_prefix(keep);
            node(r, 64);
            require(bytes.empty());
            return saved;
        }
        require(!keep && bytes.size() <= payload_limit);
        if (status == "compile") r.status = TERLAN_COMPILE_ERROR;
        else if (status == "runtime") r.status = TERLAN_RUNTIME_ERROR;
        else require(status == "host");
        if (r.start < 0 || r.stop < r.start || size_t(r.stop) > length) r.start = r.stop = -1;
        r.error.assign(bytes);
        r.mapping.reset();
        return {};
    }
};
}
