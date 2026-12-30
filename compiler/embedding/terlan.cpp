#include "terlan.h"
#include "arguments.hpp"
#include "worker.hpp"

using namespace embedding;

struct terlan_session {
    terlan_vm vm;
    std::string declarations;
    terlan_output_fn output = nullptr;
    void *context = nullptr;
    std::atomic<Phase> phase{Phase::idle};
    std::unique_ptr<Worker> worker;
    terlan_session(const terlan_vm &config, const std::string &prior)
        : vm(config), declarations(prior) {}
};

struct terlan_export {
    terlan_session *session;
    size_t index;
    std::string name;
    terlan_kind_t output;
    std::vector<terlan_kind_t> inputs;
};

struct terlan_library {
    terlan_session session;
    std::vector<terlan_export> exports;
    explicit terlan_library(const terlan_vm &vm) : session(vm, "") {}

    static terlan_kind_t scalar(const terlan_result &r) {
        if (r.kind != TERLAN_INT || !((r.scalar >= TERLAN_INT && r.scalar <= TERLAN_STRING)
                                      || r.scalar == TERLAN_BYTES))
            throw std::runtime_error("Invalid export type");
        return static_cast<terlan_kind_t>(r.scalar);
    }

    void describe(const terlan_result &r) {
        if (r.kind != TERLAN_TUPLE || r.children.empty() || r.children.size() > 256)
            throw std::runtime_error("Invalid export table");
        exports.reserve(r.children.size());
        for (const auto &row : r.children) {
            const auto &fields = row.children;
            if (row.kind != TERLAN_TUPLE || fields.size() != 3 || fields[0].kind != TERLAN_STRING
                || fields[2].kind != TERLAN_TUPLE || fields[2].children.size() > 128)
                throw std::runtime_error("Invalid export signature");
            terlan_export function{&session, exports.size(), std::string(fields[0].payload), scalar(fields[1]), {}};
            for (const auto &arg : fields[2].children) function.inputs.push_back(scalar(arg));
            exports.push_back(std::move(function));
        }
    }
};

struct terlan_buffer : Input { using Input::Input; };

struct terlan_program {
    terlan_session session;
    bool direct = false;
    explicit terlan_program(const terlan_vm &vm) : session(vm, "") {}
    terlan_program(const terlan_session &source, bool script)
        : session(source.vm, script ? source.declarations : "") {}
};

namespace {
terlan_result_t *failure(const char *message) noexcept {
    try {
        auto r = std::make_unique<terlan_result>();
        r->error = message;
        return r.release();
    } catch (...) { return nullptr; }
}

terlan_result_t *submit(terlan_session_t *s, const char *source, const char *data,
                        size_t count, const char *mode, const Input *mapped = nullptr) {
    if (!s || !source) return failure("Missing session or source");
    size_t length = strnlen(source, source_limit + 1);
    bool script = !strcmp(mode, "script") || !strcmp(mode, "compile") || !strcmp(mode, "bind");
    if (length + (script ? s->declarations.size() : 0) > source_limit)
        return failure("Session source exceeds 1 MiB");
    size_t input_limit = (!strcmp(mode, "image") || !strcmp(mode, "library")) ? 64 << 20 : payload_limit;
    if ((!data && count) || count > input_limit) return failure("Invalid or oversized input");
    auto expected = Phase::idle;
    if (!s->phase.compare_exchange_strong(expected, Phase::running)) return failure("Busy session");
    std::unique_ptr<terlan_result> r;
    std::string saved;
    try {
        if (!s->worker) {
            if (!strcmp(mode, "invoke") || !strcmp(mode, "call") || !strcmp(mode, "export")) throw std::runtime_error("Prepared program no longer available");
            s->worker = std::make_unique<Worker>(s->vm, s->declarations);
        }
        r = std::make_unique<terlan_result>();
        saved = s->worker->request(mode, {source, length}, data, count, mapped, s->output, s->context, s->phase, *r);
    } catch (const std::exception &error) {
        s->worker.reset();
        r.reset(failure(error.what()));
    } catch (...) {
        s->worker.reset();
        r.reset();
    }
    if (s->phase.exchange(Phase::idle) == Phase::interrupted) {
        // A late cancellation may race a completed reply. Discard its worker
        // and recover from the last committed checkpoint on the next edit.
        s->worker.reset();
        r.reset(failure("Evaluation interrupted"));
        if (r) r->status = TERLAN_INTERRUPTED;
    } else if (r && r->status == TERLAN_OK && !saved.empty()) {
        s->declarations.swap(saved);
    }
    return r.release();
}
} // namespace

extern "C" {
uint32_t terlan_abi_version() { return TERLAN_ABI_VERSION; }

terlan_vm_t *terlan_vm_create(const char *worker, const char *platform) {
    char executable[PATH_MAX], root[PATH_MAX];
    struct stat info;
    if (!worker || !platform || !realpath(worker, executable) || !realpath(platform, root)
        || stat(executable, &info) || !S_ISREG(info.st_mode) || access(executable, X_OK)
        || stat(root, &info) || !S_ISDIR(info.st_mode)) return nullptr;
    try { return new terlan_vm{executable, root}; } catch (...) { return nullptr; }
}

void terlan_vm_destroy(terlan_vm_t *vm) { delete vm; }

terlan_session_t *terlan_session_create(const terlan_vm_t *vm) {
    try { return vm ? new terlan_session{*vm, {}} : nullptr; } catch (...) { return nullptr; }
}

terlan_session_t *terlan_session_clone(const terlan_session_t *s) {
    try { return s ? new terlan_session{s->vm, s->declarations} : nullptr; }
    catch (...) { return nullptr; }
}

void terlan_session_destroy(terlan_session_t *s) { delete s; }
void terlan_session_reset(terlan_session_t *s) { if (s) { s->worker.reset(); s->declarations.clear(); } }
void terlan_session_set_output(terlan_session_t *s, terlan_output_fn fn, void *ctx) {
    if (s) { s->output = fn; s->context = ctx; }
}

int32_t terlan_session_interrupt(terlan_session_t *s) {
    auto expected = Phase::running;
    return s && s->phase.compare_exchange_strong(expected, Phase::interrupted);
}

terlan_result_t *terlan_eval(terlan_session_t *s, const char *source) {
    return terlan_eval_with_input(s, source, nullptr, 0);
}

terlan_result_t *terlan_eval_with_input(terlan_session_t *s, const char *source,
                                        const char *data, size_t count) {
    return submit(s, source, data, count, "script");
}

terlan_result_t *terlan_run_module(terlan_session_t *s, const char *source,
                                    const char *data, size_t count) {
    return submit(s, source, data, count, "module");
}

terlan_result_t *terlan_call(terlan_session_t *s, const char *name, const terlan_arg_t *args, size_t count) {
    try {
        embedding::Call call(source_limit);
        return terlan_eval(s, call.encode(name, args, count));
    } catch (const std::invalid_argument &error) {
        return failure(error.what());
    } catch (...) { return nullptr; }
}

terlan_result_t *terlan_prepare(const terlan_session_t *s, int32_t mode,
                                const char *source, terlan_program_t **program) {
    if (!program) return failure("Missing program destination");
    *program = nullptr;
    if (!s || mode < TERLAN_SCRIPT || mode > TERLAN_CLOSURE) return failure("Invalid session or mode");
    const char *modes[] = {"compile", "main", "capture"};
    try {
        auto p = std::make_unique<terlan_program>(*s, mode == TERLAN_SCRIPT);
        auto r = submit(&p->session, source, nullptr, 0, modes[mode]);
        if (r && r->status == TERLAN_OK) *program = p.release();
        return r;
    } catch (...) { return nullptr; }
}

terlan_result_t *terlan_prepare_call(const terlan_session_t *s, const char *name,
                                     const terlan_kind_t *kinds, size_t count,
                                     terlan_program_t **program) {
    if (!program) return failure("Missing program destination");
    *program = nullptr;
    if (!s) return failure("Missing session");
    try {
        auto args = placeholders(kinds, count);
        Call call(source_limit);
        Arguments wire;
        const auto &bytes = wire.encode(args.data(), count, payload_limit);
        auto p = std::make_unique<terlan_program>(*s, true);
        p->direct = true;
        auto r = submit(&p->session, call.encode(name, args.data(), count), bytes.data(), bytes.size(), "bind");
        if (r && r->status == TERLAN_OK) *program = p.release();
        return r;
    } catch (const std::invalid_argument &e) { return failure(e.what()); }
    catch (...) { return nullptr; }
}

terlan_result_t *terlan_invoke_call(terlan_program_t *p, const terlan_arg_t *args, size_t count) {
    if (!p || !p->direct) return failure("Expected a prepared function");
    try {
        Arguments wire;
        const auto &bytes = wire.encode(args, count, payload_limit);
        return submit(&p->session, "", bytes.data(), bytes.size(), "call");
    } catch (const std::invalid_argument &e) { return failure(e.what()); }
    catch (...) { return nullptr; }
}

terlan_result_t *terlan_load_image(const terlan_vm_t *vm, const void *bytes, size_t length,
                                   terlan_program_t **program) {
    if (!program) return failure("Missing program destination");
    *program = nullptr;
    if (!vm || !bytes || !length) return failure("Missing VM or image");
    try {
        auto p = std::make_unique<terlan_program>(*vm);
        auto r = submit(&p->session, "", static_cast<const char *>(bytes), length, "image");
        if (r && r->status == TERLAN_OK) *program = p.release();
        return r;
    } catch (...) { return nullptr; }
}

terlan_result_t *terlan_load_library(const terlan_vm_t *vm, const void *bytes, size_t length,
                                     terlan_library_t **library) {
    if (!library) return failure("Missing library destination");
    *library = nullptr;
    if (!vm || !bytes || !length) return failure("Missing VM or library");
    try {
        auto lib = std::make_unique<terlan_library>(*vm);
        std::unique_ptr<terlan_result> r(submit(&lib->session, "", static_cast<const char *>(bytes), length, "library"));
        if (!r || r->status != TERLAN_OK) return r.release();
        lib->describe(*r);
        auto loaded = std::make_unique<terlan_result>();
        loaded->status = TERLAN_OK;
        loaded->kind = TERLAN_DEFINED;
        loaded->payload = "";
        *library = lib.release();
        return loaded.release();
    } catch (const std::runtime_error &error) { return failure(error.what()); }
    catch (...) { return nullptr; }
}

size_t terlan_library_count(const terlan_library_t *lib) { return lib ? lib->exports.size() : 0; }
const terlan_export_t *terlan_library_export(const terlan_library_t *lib, size_t index) {
    return lib && index < lib->exports.size() ? &lib->exports[index] : nullptr;
}
const terlan_export_t *terlan_library_find(const terlan_library_t *lib, const char *name) {
    if (lib && name)
        for (const auto &function : lib->exports)
            if (function.name == name) return &function;
    return nullptr;
}
const char *terlan_export_name(const terlan_export_t *fn) { return fn ? fn->name.c_str() : nullptr; }
size_t terlan_export_arity(const terlan_export_t *fn) { return fn ? fn->inputs.size() : 0; }
terlan_kind_t terlan_export_parameter(const terlan_export_t *fn, size_t index) {
    return fn && index < fn->inputs.size() ? fn->inputs[index] : TERLAN_NONE;
}
terlan_kind_t terlan_export_return(const terlan_export_t *fn) { return fn ? fn->output : TERLAN_NONE; }
terlan_result_t *terlan_export_call(const terlan_export_t *fn, const terlan_arg_t *args, size_t count) {
    if (!fn || count != fn->inputs.size() || (count && !args)) return failure("Invalid export or argument count");
    for (size_t i = 0; i < count; ++i)
        if (fn->inputs[i] != args[i].kind) return failure("Wrong argument type for Terlan export");
    try {
        Arguments wire;
        wire.select_export(fn->index);
        const auto &data = wire.encode(args, count, payload_limit);
        return submit(fn->session, "", data.data(), data.size(), "export");
    } catch (const std::invalid_argument &error) { return failure(error.what()); }
    catch (...) { return nullptr; }
}
void terlan_library_set_output(terlan_library_t *lib, terlan_output_fn fn, void *ctx) {
    if (lib) terlan_session_set_output(&lib->session, fn, ctx);
}
int32_t terlan_library_interrupt(terlan_library_t *lib) {
    return lib && terlan_session_interrupt(&lib->session);
}
void terlan_library_destroy(terlan_library_t *lib) { delete lib; }

terlan_result_t *terlan_invoke(terlan_program_t *p, const char *data, size_t length) {
    if (!p || p->direct) return failure("Expected a prepared entry");
    return submit(&p->session, "", data, length, "invoke");
}
terlan_buffer_t *terlan_buffer_create(size_t length) {
    if (!length || length > payload_limit) return nullptr;
    try { return new terlan_buffer(length); } catch (...) { return nullptr; }
}
void *terlan_buffer_data(terlan_buffer_t *b) { return b ? b->address : nullptr; }
size_t terlan_buffer_length(const terlan_buffer_t *b) { return b ? b->size : 0; }
void terlan_buffer_destroy(terlan_buffer_t *b) { delete b; }
terlan_result_t *terlan_invoke_buffer(terlan_program_t *p, const terlan_buffer_t *b) {
    if (!p || p->direct || !b) return failure("Expected a prepared entry and buffer");
    return submit(&p->session, "", nullptr, 0, "invoke", b);
}

void terlan_program_set_output(terlan_program_t *p, terlan_output_fn fn, void *ctx) {
    if (p) terlan_session_set_output(&p->session, fn, ctx);
}
int32_t terlan_program_interrupt(terlan_program_t *p) {
    return p && terlan_session_interrupt(&p->session);
}
void terlan_program_destroy(terlan_program_t *p) { delete p; }

size_t terlan_result_count(const terlan_result_t *r) { return r ? r->children.size() : 0; }
const terlan_result_t *terlan_result_child(const terlan_result_t *r, size_t index) {
    return r && index < r->children.size() ? &r->children[index] : nullptr;
}

void terlan_result_free(terlan_result_t *r) { delete r; }
terlan_status_t terlan_result_status(const terlan_result_t *r) { return r ? r->status : TERLAN_HOST_ERROR; }
terlan_kind_t terlan_result_kind(const terlan_result_t *r) { return r ? r->kind : TERLAN_NONE; }
const char *terlan_result_text(const terlan_result_t *r) {
    return r && r->kind != TERLAN_BYTES ? r->data() : nullptr;
}
const void *terlan_result_data(const terlan_result_t *r) { return r ? r->data() : nullptr; }
size_t terlan_result_length(const terlan_result_t *r) { return r ? r->length() : 0; }

int32_t terlan_result_int(const terlan_result_t *r, int64_t *value) {
    if (!r || !value || r->kind != TERLAN_INT) return 0;
    *value = r->scalar;
    return 1;
}

int32_t terlan_result_float(const terlan_result_t *r, double *value) {
    static_assert(sizeof(double) == sizeof(int64_t));
    if (!r || !value || r->kind != TERLAN_FLOAT) return 0;
    memcpy(value, &r->scalar, sizeof *value);
    return 1;
}

int32_t terlan_result_bool(const terlan_result_t *r, int32_t *value) {
    if (!r || !value || r->kind != TERLAN_BOOL) return 0;
    *value = int32_t(r->scalar);
    return 1;
}

int32_t terlan_result_span(const terlan_result_t *r, size_t *start, size_t *stop) {
    if (!r || !start || !stop || r->start < 0) return 0;
    *start = r->start;
    *stop = r->stop;
    return 1;
}
}
