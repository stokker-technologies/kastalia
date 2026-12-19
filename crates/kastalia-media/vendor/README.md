# Vendored Sources

Unmodified headers, both under the MIT license beside them.

| Folder | Upstream | Release | Commit |
| --- | --- | --- | --- |
| `signalsmith-stretch` | <https://github.com/Signalsmith-Audio/signalsmith-stretch> | 1.4.0 | `a670068d9aeb64913331d5cc29337b19a457a7df` |
| `signalsmith-linear` | <https://github.com/Signalsmith-Audio/linear> | 0.6.4 | `de55e6a50ffcf6f8f43f649692d94691c7025151` |

`src/stretch.cpp` wraps them in C functions and `build.rs` compiles it. The published Rust bindings
either need libclang or do not compile with MSVC.
