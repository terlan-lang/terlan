#pragma once

#include "terlan.h"

#include <charconv>
#include <cmath>
#include <cstring>
#include <vector>
#include <stdexcept>
#include <string>

namespace embedding {
// Generate one checked expression. Only the name and the literal encoder
// can contribute syntax. No caller-supplied expression fragments are accepted.
class Call {
    std::string source;
    size_t limit;

    void check() const {
        if (source.size() > limit) throw std::invalid_argument("Call exceeds script size limit");
    }

    void text(const unsigned char *data, size_t length) {
        constexpr char hex[] = "0123456789abcdef";
        source += '"';
        for (size_t i = 0; i < length; ++i) {
            unsigned char c = data[i];
            // Escape the interpolation introducer even when followed by '{'.
            if (c < 32 || c == '$' || c == '"' || c == '\\') {
                source += "\\u00";
                source += hex[c >> 4];
                source += hex[c & 15];
            } else source += static_cast<char>(c);
        }
        source += '"';
    }

    void number(double value) {
        if (!std::isfinite(value)) throw std::invalid_argument("Expected a finite Float");
        char digits[64];
        auto result = std::to_chars(digits, digits + sizeof digits, value, std::chars_format::scientific);
        if (result.ec != std::errc{}) throw std::invalid_argument("Cannot encode Float");
        std::string literal(digits, result.ptr);
        if (literal.find('.') == std::string::npos) literal.insert(literal.find('e'), ".0");
        source += literal;
    }

    void value(const terlan_arg_t &arg, unsigned depth) {
        switch (arg.kind) {
        case TERLAN_INT: source += std::to_string(arg.value.integer); break;
        case TERLAN_FLOAT: number(arg.value.floating); break;
        case TERLAN_BOOL:
            if (arg.value.boolean != 0 && arg.value.boolean != 1)
                throw std::invalid_argument("Expected a Bool");
            source += arg.value.boolean ? "true" : "false";
            break;
        case TERLAN_LIST:
        case TERLAN_TUPLE: {
            bool list = arg.kind == TERLAN_LIST;
            auto items = static_cast<const terlan_arg_t *>(arg.value.buffer.data);
            if (!list && arg.value.buffer.length < 2)
                throw std::invalid_argument("A tuple needs two or more elements");
            source += list ? '[' : '{';
            sequence(items, arg.value.buffer.length, depth + 1);
            source += list ? ']' : '}';
            break;
        }
        case TERLAN_STRING:
        case TERLAN_BYTES: {
            auto bytes = static_cast<const unsigned char *>(arg.value.buffer.data);
            size_t length = arg.value.buffer.length;
            if ((!bytes && length) || length > limit) throw std::invalid_argument("Invalid argument buffer");
            if (arg.kind == TERLAN_STRING) text(bytes, length);
            else {
                source += "Bytes.from_list([";
                for (size_t i = 0; i < length; ++i) {
                    if (i) source += ',';
                    source += std::to_string(bytes[i]);
                }
                source += "])";
            }
            break;
        }
        default: throw std::invalid_argument("Unsupported Terlan argument kind");
        }
        check();
    }

    void sequence(const terlan_arg_t *args, size_t count, unsigned depth) {
        if ((!args && count) || count > limit || depth > 128)
            throw std::invalid_argument("Invalid argument sequence");
        for (size_t i = 0; i < count; ++i) {
            if (i) source += ',';
            value(args[i], depth);
        }
    }

public:
    explicit Call(size_t maximum) : limit(maximum) {}

    const char *encode(const char *name, const terlan_arg_t *args, size_t count) {
        bool initial = true;
        if (!name) throw std::invalid_argument("Missing function name");
        for (; *name; ++name) {
            char c = *name;
            bool letter = (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || c == '_';
            if (!letter && (initial || (c != '.' && !(c >= '0' && c <= '9'))))
                throw std::invalid_argument("Invalid function name");
            source += c;
            initial = c == '.';
            check();
        }
        if (initial) throw std::invalid_argument("Incomplete function name");
        source += '(';
        sequence(args, count, 0);
        source += ").";
        check();
        return source.c_str();
    }
};

// vm.image.LiteralCodec discriminators and Writer.number integer widths.
// The evaluator binds only the positions validated by the compiler.
class Arguments {
    std::string bytes;

    void number(uint64_t value) {
        if (value < 252) {
            bytes += static_cast<char>(value);
            return;
        }
        int width = value <= UINT16_MAX ? 2 : value <= UINT32_MAX ? 4 : 8;
        bytes += static_cast<char>(width == 2 ? 252 : width == 4 ? 253 : 254);
        while (width) bytes += static_cast<char>(value >> (8 * --width));
    }

public:
    void select_export(size_t index) { number(index); }

    const std::string &encode(const terlan_arg_t *args, size_t count, size_t limit) {
        if (count > 128 || (count && !args)) throw std::invalid_argument("Invalid argument list");
        for (size_t i = 0; i < count; ++i) {
            const auto &arg = args[i];
            switch (arg.kind) {
            case TERLAN_INT:
                number(1);
                number(static_cast<uint64_t>(arg.value.integer));
                break;
            case TERLAN_FLOAT: {
                uint64_t bits;
                if (!std::isfinite(arg.value.floating)) throw std::invalid_argument("Non-finite argument");
                memcpy(&bits, &arg.value.floating, sizeof bits);
                number(2);
                number(bits);
                break;
            }
            case TERLAN_BOOL:
                if (arg.value.boolean != 0 && arg.value.boolean != 1)
                    throw std::invalid_argument("Expected a Bool");
                number(arg.value.boolean ? 4 : 3);
                break;
            case TERLAN_BYTES:
            case TERLAN_STRING: {
                size_t n = arg.value.buffer.length;
                auto data = static_cast<const char *>(arg.value.buffer.data);
                number(arg.kind == TERLAN_BYTES ? 8 : 5);
                number(n);
                if ((n && !data) || n > limit || bytes.size() > limit - n)
                    throw std::invalid_argument("Invalid argument buffer");
                if (n) bytes.append(data, n);
                break;
            }
            default: throw std::invalid_argument("Expected a scalar or Bytes");
            }
        }
        return bytes;
    }
};

inline std::vector<terlan_arg_t> placeholders(const terlan_kind_t *kinds, size_t count) {
    if (count > 128 || (count && !kinds)) throw std::invalid_argument("Invalid call signature");
    std::vector<terlan_arg_t> args(count);
    for (size_t i = 0; i < count; ++i) {
        auto &arg = args[i];
        arg.kind = kinds[i];
        switch (arg.kind) {
        case TERLAN_INT: arg.value.integer = 0; break;
        case TERLAN_FLOAT: arg.value.floating = 0; break;
        case TERLAN_BOOL: arg.value.boolean = 0; break;
        case TERLAN_STRING:
        case TERLAN_BYTES: arg.value.buffer = {nullptr, 0}; break;
        default: throw std::invalid_argument("Unsupported prepared argument kind");
        }
    }
    return args;
}
}
