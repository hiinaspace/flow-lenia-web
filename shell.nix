# NixOS dev shell (used on sayu): `nix-shell --run 'cargo test --release -p sim'`.
# wgpu dlopens libvulkan and the windowing libs at runtime, so they go on
# LD_LIBRARY_PATH; GPU drivers come from /run/opengl-driver.
{ pkgs ? import <nixpkgs> { } }:
let
  runtimeLibs = with pkgs; [
    vulkan-loader
    libxkbcommon
    wayland
    libx11
    libxcursor
    libxi
    libxrandr
  ];
in
pkgs.mkShell {
  packages = with pkgs; [ cargo rustc clippy rustfmt pkg-config ];
  # /run/opengl-driver/lib: the NVIDIA Vulkan ICD loads libGLX_nvidia from
  # there; without it wgpu silently falls back to llvmpipe on the CPU.
  LD_LIBRARY_PATH = "/run/opengl-driver/lib:" + pkgs.lib.makeLibraryPath runtimeLibs;
}
