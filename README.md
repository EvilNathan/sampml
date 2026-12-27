# sampml — Rust port (Fase 8)

> **Rust rewrite** for [samp-server-rust](https://github.com/NathanKanaeru/samp-rust),
> clean-room from the public READMEs + `aimbot_dc.inc` (original source
> not read). Source: [`rust/crates/plugin-sampml`](rust/crates/plugin-sampml)
> — the documented ML library in Rust: feature vectors, text dataset
> reader/writer, RBF SVM classifier with normalization + cross-validated
> gamma/C, serialize/deserialize, `test()` = positive probability.
> The original `.inc` declares 0 natives/0 forwards, so the Pawn surface
> is a new documented `SampML_*` API (not claimed compatible with the
> unpublished detection-plugin natives; dlib model files are not read).
> QA: 6 tests; see [`rust/crates/plugin-sampml/QA-LEDGER.md`](rust/crates/plugin-sampml/QA-LEDGER.md).
> Build: `cd rust && cargo build --release -p plugin-sampml`, or
> static-link via the server `plugin-sampml` feature.
>
> Credits: original sampml by **YashasSamaga**. Licence: MIT
> (unchanged, see [LICENSE](LICENSE)). Fork of
> [YashasSamaga/sampml](https://github.com/YashasSamaga/sampml);
> original docs below.

---

# sampml
| Travis CI | AppVeyor Linux | AppVeyor Windows |
| --------- | -------------- | ---------------- |
| [![Build Status](https://travis-ci.org/YashasSamaga/sampml.svg?branch=master)](https://travis-ci.org/YashasSamaga/sampml) | [![Build status](https://ci.appveyor.com/api/projects/status/us7n7fx75qlblyg3?svg=true)](https://ci.appveyor.com/project/YashasSamaga/sampml) | [![Build status](https://ci.appveyor.com/api/projects/status/gjj8krqn9uqmgmv9?svg=true)](https://ci.appveyor.com/project/YashasSamaga/sampml-mjxk0) |

---

simplified machine learning toolkit and associated SAMP projects 

### Projects:
 - Anti Aimbot (`examples/anti-aimbot`)

## Requirements

**Mandatory**
- [https://github.com/davisking/dlib](http://dlib.net/) - C++ ML Toolkit

**Optional**
- any BLAS/LAPACK library
  - [OpenBLAS](https://github.com/xianyi/OpenBLAS/)

## Directory Structure
    examples\
        anti-aimbot\
        anti-proaim\
    sampml\
    
- `examples\anti-proaim\` simple example showing how to use `sampml::trainer::svm_classifier`
- `examples\anti-aimbot\` contains code to train models and a plugin that can be used for detection
- `sampml` SAMPML library

More information can be found in `README.md` in the subdirectories.
