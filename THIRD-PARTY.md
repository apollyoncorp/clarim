# Third-party work

The licence texts are in [`licenses/`](licenses/), and go inside `Clarim.app`.

Inside the program:

| What | Licence | Where |
|---|---|---|
| [Silero VAD 6.3](https://github.com/snakers4/silero-vad), `hub/src/silero.onnx` | MIT | tells a voice from other sounds |
| [whisper.cpp](https://github.com/ggml-org/whisper.cpp), through whisper-rs | MIT and Unlicense | speech to text |
| [ONNX Runtime](https://github.com/microsoft/onnxruntime), through ort | MIT | runs the voices |
| [sonora](https://github.com/dignifiedquire/sonora), from WebRTC | BSD-3-Clause | takes the agents' voices out of the microphone, `hub/src/room.rs` |
| Metallic effect, adapted from [OpenUltron](https://github.com/codeWithNitish01/OpenUltron) | Apache-2.0 | `hub/src/voice.rs` |
| [Geist](https://github.com/vercel/geist-font) | OFL-1.1 | `desktop/ui/geist-latin.woff2` |

Downloaded by the person, once, from whoever publishes it:

| What | Licence |
|---|---|
| Whisper large-v3-turbo, from OpenAI | MIT |
| [Supertonic 3](https://huggingface.co/Supertone/supertonic-3) | OpenRAIL-M, which forbids some uses. Its text comes along with the files |
| [Kokoro 82M](https://huggingface.co/hexgrad/Kokoro-82M), optional | Apache-2.0 |

Used if installed, as a program of its own: [espeak-ng](https://github.com/espeak-ng/espeak-ng) (GPL-3.0), only for Kokoro.

Microsoft's voices are reached through the service of the Edge browser, which is not an official way in and may stop working.

The Rust crates are under MIT, Apache-2.0, BSD, ISC, Zlib, Unicode, CDLA-Permissive-2.0 or MPL-2.0. Only `whisper-rs-sys` was modified: `vendor/README.md` says where and why. Their texts are written to `licenses/Rust crates.txt` inside `Clarim.app` when it is built, by `licenses/crates.py`.
