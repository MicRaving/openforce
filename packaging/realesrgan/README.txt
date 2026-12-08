Real-ESRGAN (realesrgan-ncnn-vulkan) - the texture upscaler OpenForce's setup runs
=================================================================================

The release does not carry the tool: the setup downloads it into <gamedata>/tools/realesrgan,
where assets.convert finds it for its HD texture upscale. LICENSE.txt in this folder is the
licence the setup writes beside it.

What it is
----------
realesrgan-ncnn-vulkan, the standalone ncnn/Vulkan build of Real-ESRGAN, release v0.2.5.0
(2022-04-24), https://github.com/xinntao/Real-ESRGAN, BSD-3-Clause (LICENSE.txt).

  (c) 2021, Xintao Wang. The models are trained on and derived from the Real-ESRGAN and
  BasicSR projects (https://github.com/XPixelGroup/BasicSR, Apache-2.0) and the ncnn
  inference framework (https://github.com/Tencent/ncnn, BSD-3-Clause).

The download (pinned; the SHA-256 is in apps/openforce-setup/src/tools.rs and checked before use)
-------------------------------------------------------------------------------
  Windows: realesrgan-ncnn-vulkan-20220424-windows.zip
           sha256 abc02804e17982a3be33675e4d471e91ea374e65b70167abc09e31acb412802d
  Linux:   realesrgan-ncnn-vulkan-20220424-ubuntu.zip
           sha256 e5aa6eb131234b87c0c51f82b89390f5e3e642b7b70f2b9bbe95b6a285a40c96
  macOS:   realesrgan-ncnn-vulkan-20220424-macos.zip
           sha256 e0ad05580abfeb25f8d8fb55aaf7bedf552c375b5b4d9bd3c8d59764d2cc333a

Only the executable and, on Windows, the Visual C++ OpenMP runtime it links (vcomp140.dll,
part of Microsoft's redistributable runtime) are kept. The model it runs is a download of its
own, 4x LSDIR Compact C3 by Helaman (CC-BY-4.0; see NOTICE).

If the tool is absent or no Vulkan device answers, the setup upscales with its own Lanczos
filter instead and says so in its log.
