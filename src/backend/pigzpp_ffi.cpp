// Stream via descriptors: the upstream C buffer API materializes the entire TAR.
#include <exception>
#include <string>
#include "compress.h"
#include "decompress.h"
#include "platform.h"
#include "zip.h"
#include "io_utils.h"

namespace {
struct Descriptor {
    int fd = -1;
#ifdef _WIN32
    Descriptor(intptr_t raw, bool writing) {
        HANDLE copy;
        auto process = GetCurrentProcess();
        if (DuplicateHandle(process, reinterpret_cast<HANDLE>(raw), process, &copy,
                            0, FALSE, DUPLICATE_SAME_ACCESS)) {
            fd = _open_osfhandle(reinterpret_cast<intptr_t>(copy),
                                 _O_BINARY | (writing ? _O_WRONLY : _O_RDONLY));
            if (fd < 0) CloseHandle(copy);
        }
    }
    ~Descriptor() { if (fd >= 0) _close(fd); }
#else
    Descriptor(intptr_t raw, bool) : fd(static_cast<int>(raw)) {}
#endif
};
}

extern "C" int antares_pigzpp(intptr_t input, intptr_t output, int level, int threads,
                               int ignore_crc) noexcept {
    try {
        Descriptor in(input, false), out(output, true);
        if (in.fd < 0 || out.fd < 0) return -1;
        pigzpp::Config config;
        config.ignore_crc = ignore_crc != 0;
        if (level < 0) {
            // Rust consumes the pipe concurrently. Keep writes on this thread so
            // cancellation (a closed reader) is caught by this exception boundary.
            config.procs = 1;
            config.mode = pigzpp::Mode::Decompress;
            pigzpp::Decompressor(config).decompress(in.fd, out.fd);
        } else {
            config.procs = threads;
            config.level = level;
            config.mode = pigzpp::Mode::Compress;
            pigzpp::Compressor(config).compress(in.fd, out.fd);
        }
        return 0;
    } catch (...) {
        return -1;
    }
}

using namespace pigzpp::zip;

struct ZipInput { const char *name, *source; };

extern "C" int antares_zip_write(const char *path, const ZipInput *entries, size_t count,
                                 int level, int threads) noexcept {
    try {
        ZipWriter writer(path);
        WriteOptions opts;
        opts.level = level;
        opts.threads = threads;
        if (!level) opts.method = Method::Store;
        for (size_t i = 0; i < count; ++i) {
            const auto &e = entries[i];
            if (e.source) writer.write_file(e.source, e.name, opts);
            else writer.write_dir(e.name, opts);
        }
        writer.close();
        return 0;
    } catch (...) { return -1; }
}

extern "C" ZipReader *antares_zip_open(const char *path, size_t count) noexcept {
    try {
        auto reader = std::make_unique<ZipReader>(path);
        if (reader->entries().size() != count) return nullptr;
        return reader.release();
    } catch (...) { return nullptr; }
}

extern "C" void antares_zip_close(ZipReader *reader) noexcept { delete reader; }

extern "C" int antares_zip_read(ZipReader *reader, size_t index, intptr_t output,
                                uint64_t limit, int ignore_crc) noexcept {
    try {
        const auto &e = reader->entries().at(index);
        if (e.uncompressed_size > limit || e.compressed_size > limit) return -1;
        Descriptor out(output, true);
        if (out.fd < 0) return -1;
        auto data = reader->read(index, ignore_crc == 0);
        if (data.size() != e.uncompressed_size) return -1;
        if (!data.empty()) pigzpp::writen(out.fd, data.data(), data.size());
        return 0;
    } catch (const std::exception &error) {
        std::string message = error.what();
        if (message.find("CRC mismatch") != std::string::npos) return -2;
        if (message.find("unexpected EOF") != std::string::npos
            || message.find("read past end") != std::string::npos
            || message.find("decompressed size mismatch") != std::string::npos) return -3;
        return -1;
    } catch (...) { return -1; }
}
