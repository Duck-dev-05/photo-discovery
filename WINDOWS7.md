# Building & Running Photo Discovery (`picturescan`) on Windows 7 SP1

Photo Discovery is a **Tauri v2 + Rust + WebView2** desktop application. While modern Rust (`1.78+`) and Evergreen WebView2 dropped default Windows 7 support, this repository includes a dedicated **Windows 7 SP1 (64-bit)** compatibility configuration so you can build and run it on Windows 7 SP1.

---

## 1. What Is Already Configured for Windows 7

- **Chromium 109 Frontend Target (`vite.config.ts`):** Vite compiles JS/CSS to `chrome109` (the final WebView2 runtime that supports Windows 7 SP1).
- **CSS Fallbacks:** All `color-mix()` rules in `activity.css`, `timeline.css`, and `scan-popup.css` include standard Chrome 109 fallback declarations.
- **Win7-Compatible Win32 APIs:** All native Rust Win32 calls used by `picturescan` (`SHFileOperationW`, `IWICImagingFactory`, `ReadDirectoryChangesW`, `SHOpenFolderAndSelectItems`) are supported since Windows Vista / Windows 7.
- **OS Detection (`src/App.tsx`):** Detects `Windows NT 6.1` as **Windows 7** in Overview and Settings.
- **Fixed WebView2 Overlay (`src-tauri/tauri.win7.conf.json`):** Bundles the offline **WebView2 Fixed Version 109** runtime alongside the app without affecting normal Windows 10/11 builds.

> **Format note on Windows 7:** JPEG, PNG, WebP, BMP, GIF, TIFF, and Camera RAW (via built-in pure-Rust embedded JPEG preview extraction) work natively on Windows 7. HEIC/HEIF decoding requires Windows 10+ HEIF Image Extensions and will show a graceful fallback on Windows 7.

---

## 2. Build Prerequisites (on your Windows 10/11 build machine)

1. **Install Rust Nightly + `rust-src` component** (required for Tier 3 `x86_64-win7-windows-msvc` with `-Z build-std`):
   ```powershell
   rustup toolchain install nightly
   rustup component add rust-src --toolchain nightly
   ```
2. **Download Microsoft Edge WebView2 Fixed Version `109.0.1518.78` (x64)** — the last official WebView2 runtime compatible with Windows 7 SP1:
   - Download the `Microsoft.WebView2.FixedVersionRuntime.109.0.1518.78.x64.cab` package from Microsoft's WebView2 archive.
   - Extract it into `src-tauri/webview2-109-x64/` so that `src-tauri/webview2-109-x64/msedgewebview2.exe` exists.

---

## 3. Build the Windows 7 Installer

Run with the nightly toolchain:

```powershell
$env:RUSTUP_TOOLCHAIN = "nightly"
npm run tauri:build:win7
```

The Windows 7 SP1-compatible binary and installer will be emitted under:
- `src-tauri/target/x86_64-win7-windows-msvc/release/`

---

## 4. Target Windows 7 PC Requirements

The Windows 7 machine must have:
- **Windows 7 SP1 (64-bit)**
- **KB2533623** (or KB3063858) and the **Universal C Runtime (KB2999226)** installed (standard on any patched Windows 7 SP1 system)
- **Visual C++ 2015–2022 Redistributable (x64)** (if not already present)
