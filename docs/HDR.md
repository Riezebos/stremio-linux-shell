# Embedded HDR10 on NVIDIA / KWin

This experimental fork keeps the regular Stremio web controls and embedded
libmpv player. PQ sources select HDMI HDR + wide color gamut; SDR sources,
menus, stop and EOF select SDR. Video stays black until a mode change completes.
The launcher restores SDR after normal exit, signals or a player crash.

## Build

On x86_64 Linux, run `nix build` and launch `./result/bin/stremio`. The flake
pins the NixOS 26.05 package set used for validation. A running KWin Wayland
session with one active HDMI display is required. This package includes the
private GTK build and patched libmpv Rust dependency; a plain Cargo build does
not apply these companion changes.

NixOS integrators can import `nix/hdr` with `{ pkgs = ...; }`. Optional
`kioskPatch` and `kioskPlayer` arguments let a host apply its own kiosk policy.
The HDR fork does not itself restrict access to desktop applications.

## Rendering and required companion fixes

- The video GtkGLArea uses RGBA16F storage and an explicit sRGB or BT.2020/PQ
  color tag. The private GTK patch enables Wayland color management with KWin
  and updates the window surface's color state dynamically. System GTK is
  unchanged; the app and WebKit subprocesses use the same private GTK.
- libmpv uses desktop OpenGL through EGL, RGBA32F intermediates and no
  pre-composition dithering. Sigmoid upscaling is disabled because it raised
  PQ black in the measured pipeline. Automatic decoder requests from the web
  UI select NVDEC; explicit software decoding remains possible.
- `patch-libmpv.py` fixes the pinned wrapper's incomplete C framebuffer ABI
  and exposes an explicit internal-format render method.
- GTK uses Vulkan for final composition. The video GL texture deliberately
  bypasses DMA-BUF export: this NVIDIA driver exports float textures with
  `AB4H:0300000000e08014`, which Vulkan rejects. GTK's GL DMA-BUF downloader
  then leaks NVIDIA EGL allocations per frame. Direct GL texture download
  avoids that path. WebKit's normal DMA-BUF handling remains enabled. This
  is a copy path, not a zero-copy renderer.
- Five-second `HTPC_PERF` records include render counts/times, frame drops,
  decoder, A/V difference and cache pause state; no media URLs are included.
  `HTPC_HDR_DIAGNOSTICS=1` additionally samples the framebuffer and should
  only be enabled for known synthetic gray patterns.

## Validation and scope

Validated on RTX 4090 / NVIDIA 595.71.05 / GTK 4.22.4 / KWin 6.6.6, using
Stremio 1.2.1 before rebasing onto upstream main (1.2.2). A bounded 90-second
4K/24 HEVC Main 10 HDR test held roughly 0.9–1.0 GiB RSS, with 120 renders per
five seconds and zero steady output/decoder drops. Synthetic WebKit IPC tests
covered pause, exact seek, progress, source switching, stop, EOF and crash
recovery. Known-pattern framebuffer errors were at most 0.000712 for PQ and
0.000765 for sRGB. A real 23.976 fps PQ stream used NVDEC with zero reported
steady drops and sub-0.1 ms mpv A/V differences; the viewer confirmed playback
looked good. These measurements are not panel calibration or full-film tests.

HDR10/PQ is the validated format. HLG and Dolby Vision are not validated; other
transfers use SDR output with mpv conversion. Targets are fixed at 1000 nits HDR
and 203 nits SDR reference white. Multiple active outputs, hot-plug recovery,
other GPUs/drivers/compositors and external players need separate validation.
The GTK interface uses private object-data flags and is pinned intentionally.
