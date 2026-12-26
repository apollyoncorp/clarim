# whisper-rs-sys 0.15.0, with one file changed

The same as on crates.io (Unlicense, with whisper.cpp 1.8.3 inside, MIT), except for
`whisper.cpp/ggml/src/ggml-metal/ggml-metal-device.m`:

1. The test that decides whether the neural cores of the M5 are used asked for a tile of 8, which macOS 27 does not
   compile, so they were never used. It asks for 16 now, as in whisper.cpp since 1.9.5. A phrase takes 0.32 s instead
   of 0.57 s on an M5 Pro.
2. If that test passes and the real kernels do not compile, it goes on without the neural cores. Before, the program
   ended.

Remove this folder, and `[patch.crates-io]` in `Cargo.toml`, when whisper-rs brings whisper.cpp 1.9.5 or newer. Check
the second change first: it is not in whisper.cpp.
