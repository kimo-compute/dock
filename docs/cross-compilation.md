# Cross-compilation

All targets build from the same codebase. Native builds are plain
`cargo build --release`; cross targets need the toolchains below.

## Linux x86_64 (native)

```bash
cargo build --release
```

## Linux ARM64 (cross from x86_64)

```bash
rustup target add aarch64-unknown-linux-gnu
sudo apt-get install gcc-aarch64-linux-gnu
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc
cargo build --release --target aarch64-unknown-linux-gnu
```

## Windows x64 / ARM64 (MSVC)

Best from a Windows host or CI (`windows-latest` has MSVC preinstalled):

```powershell
rustup target add aarch64-pc-windows-msvc   # ARM64 cross from x64 host
cargo build --release --target aarch64-pc-windows-msvc
```

The binary is standalone: no Visual C++ runtime redistribution needed
(statically linked CRT by default with `crt-static` not required — the
default dynamic CRT is present on every Windows 10+ install).

## macOS Intel / Apple Silicon

Build each on its own host or cross from macOS (both SDKs ship with
Xcode):

```bash
rustup target add x86_64-apple-darwin aarch64-apple-darwin
cargo build --release --target aarch64-apple-darwin
```

## Android ARM64

Two supported routes:

### Termux (no NDK, on-device)

```bash
pkg install rust    # or: curl rustup and install inside Termux
cargo build --release
```

rustc targets Bionic directly in Termux; the produced binary runs
on-device without root.

### NDK cross-build (for CI/distribution)

```bash
rustup target add aarch64-linux-android
export NDK=.../android-ndk-r27
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=$NDK/toolchains/llvm/prebuilt/linux-x86_64/bin/aarch64-linux-android24-clang
cargo build --release --target aarch64-linux-android
```

Note: `rustix` (our openat layer) compiles against Bionic's libc via the
same syscalls; no extra runtime is shipped.

## GitHub Actions

`.github/workflows/build.yml` builds all 7 targets on every push,
runs fmt + clippy + tests on Linux, and attaches `lanserve-<os>-<arch>`
artifacts (tar.gz / zip + sha256) to releases on `v*` tags.
