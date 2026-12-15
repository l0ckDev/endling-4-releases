# Endling Launcher 0.1.5

The sidebar shows your installed Endling 4 version and the version being downloaded. A green check confirms that your installation is up to date. If the launcher cannot reach the update service, it keeps the installed version visible and shows a connection warning. Use the player menu in the title bar to switch accounts.

[Download the launcher](https://l0ckdev.github.io/endling-4-releases/launcher/) · [Release notes and source archive](https://github.com/l0ckDev/endling-4-releases/releases/tag/launcher-v0.1.5)

## Windows x64

Install Rust 1.100.1, Git, PowerShell 7, a Java 21 JDK, and CMake. Use the Visual Studio C++ Build Tools and Windows SDK or the Rust Windows GNU toolchain with LLVM-MinGW. Run the build from the project directory.

```powershell
pwsh -File ./build.ps1
```

The output is `out/rust/Endling Launcher.exe`. The Windows release uses `x86_64-pc-windows-gnu` with LLVM-MinGW, the Clang linker and `RUSTFLAGS=-C link-self-contained=yes -C target-feature=+crt-static`. Microsoft sign-in uses WebView2.

## macOS 15 or later

Install Rust 1.100.1, Git, PowerShell 7, a Java 21 JDK, CMake, and Xcode with the Metal toolchain selected. Build on a Mac with the target architecture. The build script creates an ad hoc signed app in a ZIP file under `out/macos`.

```bash
if [ -f work/theseus/packages/app-lib/java/gradlew ]; then
    chmod +x work/theseus/packages/app-lib/java/gradlew
fi
bash ./build-macos.sh
```

## Source and dependencies

The launcher is distributed under the GNU General Public License, version 3 only. See `LICENSE` and the individual dependency notices.

Both build scripts use the [Modrinth App backend](https://github.com/modrinth/code/tree/e469cf383df842044c3ec161429c7b756bbdaa04) at revision `e469cf383df842044c3ec161429c7b756bbdaa04`. The build verifies the upstream archive and applies `tools/theseus-endling.patch` for Endling sign-in. Cargo resolves the versions in `rust/Cargo.lock`. Gradle builds the Java support code.

The full source archive on the release page also includes the patched backend and its local dependencies in `work/theseus`, the crate archives used for Windows in `dependencies/crates`, and the corresponding Java library sources in `dependencies/maven`. Extract the archive to a short path on Windows.

After building, run the launcher tests with `cargo test --locked --release --lib --manifest-path rust/Cargo.toml`.
