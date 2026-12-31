Source subsets compiled into the gzip FFI by `build.rs` (system zlib; no CLI):

- [pigzpp v1.1.2](https://github.com/thammegowda/pigzpp/tree/v1.1.2/src/pigzpp), gzip core, zlib license (`pigzpp/LICENSE`).
- [Zopfli 1.0.3](https://github.com/google/zopfli/tree/zopfli-1.0.3/src/zopfli), DEFLATE sources required by pigzpp, Apache-2.0 (`zopfli/COPYING`).

Antares changes in `compress.cpp` and `decompress.cpp` propagate output errors from worker threads and handle closed pipes during cancellation. `decompress.cpp` and `zip.cpp` also support optional CRC32 mismatch tolerance, and `zip.cpp` exposes optional CRC32 verification when reading members.
