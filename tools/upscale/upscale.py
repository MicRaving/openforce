#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""OpenForce texture upscaler (lane upscale-r41).

Reads every shipped texture of a SpellForce installation, upscales it on the GPU with
Real-ESRGAN (ncnn/Vulkan) and writes PNGs into ``<gamedata>/textures_hd/`` so the texfmt
lane's converter can turn them into the curated ``.ktx2`` HD textures.

The install itself is never touched.  The run is asynchronous, incremental and resumable:
it writes a progress file the game can poll and a manifest it uses to skip finished work.

Design notes and the rules (skip rules, model choice, the ``_l<level>`` mip rule) live in
``tools/upscale/README.md``.

Subcommands
    setup     download + checksum-verify the Real-ESRGAN tool into ``<gamedata>/tools/``
    list      dry run: what would be upscaled and what is skipped, and why
    run       the worker (foreground, resumable, interruptible)
    start     spawn ``run`` detached and return at once
    status    print the progress file
    samples   upscale a sample and write before/after crops for a human to judge

This script needs Python 3.10+, Pillow and numpy.  It decodes the shipped ``.dds``
(DXT1/3/5 + uncompressed) and ``.tga`` (true-colour) itself through Pillow; the whole
corpus decodes, so no external decoder is required (see README, "Decoding").
"""

from __future__ import annotations

import argparse
import datetime as _dt
import hashlib
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request
import zipfile
from dataclasses import dataclass
from pathlib import Path

try:
    import numpy as np
    from PIL import Image
except ImportError as exc:  # pragma: no cover - environment guard
    sys.stderr.write(
        "upscale.py needs Pillow and numpy (pip install pillow numpy): %s\n" % exc
    )
    raise SystemExit(2)


# --------------------------------------------------------------------------------------
# Constants that state our rules.  Everything here is "ours" unless a source is named.
# --------------------------------------------------------------------------------------

MANIFEST_FORMAT = "openforce.upscale.v1"
PROGRESS_FORMAT = "openforce.upscale.progress.v1"

# The tool.  Pinned to one release; the script verifies the zip before unpacking.
TOOL_NAME = "realesrgan-ncnn-vulkan"
TOOL_VERSION = "20220424"
TOOL_ZIP_URL = (
    "https://github.com/xinntao/Real-ESRGAN/releases/download/v0.2.5.0/"
    "realesrgan-ncnn-vulkan-20220424-windows.zip"
)
# SHA-256 of the release zip (measured 2026-11-02 on this machine).
TOOL_ZIP_SHA256 = "abc02804e17982a3be33675e4d471e91ea374e65b70167abc09e31acb412802d"

# Model per texture class.  The general photo model keeps hard surface detail; the anime
# model is cleaner on the hand-painted character/effect art.  This is an aesthetic choice
# of ours, not a rule from the game.
DEFAULT_MODEL_MAP = {
    "terrain": "realesrgan-x4plus",
    "water": "realesrgan-x4plus",
    "building": "realesrgan-x4plus",
    "nature": "realesrgan-x4plus",
    "worlditem": "realesrgan-x4plus",
    "equipment": "realesrgan-x4plus",
    "sky": "realesrgan-x4plus",
    "other": "realesrgan-x4plus",
    "figure": "realesrgan-x4plus-anime",
    "effect": "realesrgan-x4plus-anime",
}
DEFAULT_MODEL = "realesrgan-x4plus"

# Output cap and the largest scale the models offer.
MAX_OUTPUT = 2048
SCALE_CHOICES = (4, 3, 2)
# The scale the executable is always run at. The x4 models are only correct at their own scale:
# with `-s 2` / `-s 3` realesrgan-ncnn-vulkan places its tiles out of register (content shifted
# and scaled, hard seams; monument-r42: the hero monument's atlas came out ~30 grey levels from
# the original and drew black). The wanted scale is reached by resampling the native result.
EXE_SCALE = 4
# Entries written before the fix (`pass` absent) at a scale other than EXE_SCALE are redone.
PASS_NATIVE = "native4"
# Below this the source is a solid-colour/utility texture (usually a low mip that slipped
# through) and upscaling only magnifies noise.
MIN_SOURCE = 32

# Tiling textures are wrap-padded by this many source pixels before upscaling and cropped
# after, so the model never sees a hard border and the tile stays seamless.
TILE_PAD = 16

# Classes whose base textures repeat across the terrain/water surface.
TILING_CLASSES = {"terrain", "water"}


# --------------------------------------------------------------------------------------
# Small helpers
# --------------------------------------------------------------------------------------


def now_iso() -> str:
    return _dt.datetime.now().replace(microsecond=0).isoformat()


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for block in iter(lambda: fh.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def atomic_write_json(path: Path, data: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(path.suffix + ".tmp")
    with open(tmp, "w", encoding="utf-8") as fh:
        json.dump(data, fh, indent=2, sort_keys=True)
        fh.write("\n")
    os.replace(tmp, path)


def read_json(path: Path) -> dict:
    try:
        with open(path, "r", encoding="utf-8") as fh:
            return json.load(fh)
    except (OSError, ValueError):
        return {}


def human_bytes(n: int) -> str:
    for unit in ("B", "KiB", "MiB", "GiB"):
        if n < 1024 or unit == "GiB":
            return f"{n:.1f} {unit}" if unit != "B" else f"{n} B"
        n /= 1024.0
    return f"{n} B"


def human_secs(s: float) -> str:
    s = int(max(0, s))
    h, rem = divmod(s, 3600)
    m, sec = divmod(rem, 60)
    if h:
        return f"{h}h{m:02d}m"
    if m:
        return f"{m}m{sec:02d}s"
    return f"{sec}s"


# --------------------------------------------------------------------------------------
# Path resolution
# --------------------------------------------------------------------------------------


def resolve_gamedata(args: argparse.Namespace) -> Path:
    """The curated game folder.  Env ``OPENFORCE_GAMEDATA``, else the app default."""
    if args.gamedata:
        return Path(args.gamedata).expanduser().resolve()
    env = os.environ.get("OPENFORCE_GAMEDATA")
    if env:
        return Path(env).expanduser().resolve()
    base = os.environ.get("LOCALAPPDATA") or os.path.expanduser("~")
    return Path(base) / "OpenForce" / "gamedata"


def resolve_texture_root(args: argparse.Namespace) -> Path:
    """The directory whose relative names become the HD names.

    Preference: ``--texture-root``; else ``$SPELLFORCE_CORPUS/texture``; else
    ``<install>/texture``.  The install's textures ship inside ``.pak`` archives that
    Python cannot read, so the unpacked corpus is the normal source.
    """
    if args.texture_root:
        root = Path(args.texture_root).expanduser().resolve()
    else:
        corpus = args.corpus or os.environ.get("SPELLFORCE_CORPUS")
        if corpus and (Path(corpus) / "texture").is_dir():
            root = (Path(corpus) / "texture").resolve()
        else:
            install = args.install or os.environ.get("SPELLFORCE_INSTALL")
            if install and (Path(install) / "texture").is_dir():
                root = (Path(install) / "texture").resolve()
            else:
                raise SystemExit(
                    "no texture root: pass --texture-root, or set SPELLFORCE_CORPUS "
                    "(expected <corpus>/texture) or SPELLFORCE_INSTALL"
                )
    if not root.is_dir():
        raise SystemExit(f"texture root is not a directory: {root}")
    return root


# --------------------------------------------------------------------------------------
# Classification - the rules that decide what to upscale and how
# --------------------------------------------------------------------------------------

_LEVEL_RE = re.compile(r"^(?P<base>.*)_l(?P<level>\d+)$")


@dataclass
class SkipRecord:
    rel: str
    reason: str


@dataclass
class WorkItem:
    rel: str  # posix, relative to the texture root, without extension
    src: Path
    cls: str
    model: str
    scale: int
    tiled: bool
    normal: bool
    size: tuple[int, int]
    source_format: str
    source_hash: str = ""
    level: int = -1


def classify(rel_posix: str) -> str:
    """Texture class from the name (the install has no per-texture type table we use)."""
    name = rel_posix.rsplit("/", 1)[-1].lower()
    if name.startswith("font_"):
        return "font"
    if name.startswith("ui_"):
        return "ui"
    if "/terrain/" in "/" + rel_posix.lower() or name.startswith("landscape_"):
        return "terrain"
    if "/water/" in "/" + rel_posix.lower() or name.startswith("wm_"):
        return "water"
    if name.startswith("figure_"):
        return "figure"
    if name.startswith("building_") or name.startswith("bulding_"):
        return "building"
    if name.startswith("nature_"):
        return "nature"
    if name.startswith("worlditem_"):
        return "worlditem"
    if name.startswith("equipment_") or name.startswith("armor_"):
        return "equipment"
    if name.startswith("effect_"):
        return "effect"
    if name.startswith("sky_"):
        return "sky"
    return "other"


def choose_scale(size: tuple[int, int], max_output: int) -> int | None:
    """Largest supported scale whose output stays within ``max_output``."""
    longest = max(size)
    for s in SCALE_CHOICES:
        if longest * s <= max_output:
            return s
    return None


def enumerate_work(
    root: Path,
    args: argparse.Namespace,
    dim_cache: dict[str, list[int]] | None = None,
) -> tuple[list[WorkItem], list[SkipRecord]]:
    """Walk the texture tree and decide, per base texture, what to do.

    Rules, in order (all "ours"; the ``_l<level>`` rule is from FORMATS.md 10, ledger
    WPT-1 - a level-``d`` file is a square ``2^d`` texture, the engine takes the highest
    level, so the lower levels are mip data the converter regenerates):
      * font atlases  -> skip (bitmap glyph metrics must stay pixel-exact)
      * UI atlases    -> skip (drawn by the UI at fixed size; the HD texture setting is
                               not for the interface)
      * cube maps     -> skip (a 2-D upscaler has nothing sensible to do with 6 faces)
      * ``_l<d>`` below the base's highest level -> skip (redundant mip; converter's job)
      * longest side < MIN_SOURCE  -> skip (solid-colour/utility; upscaling magnifies noise)
      * longest side x scale > MAX_OUTPUT -> skip (no headroom under the cap)

    ``dim_cache`` (rel -> [w, h]) lets a resumed run reuse the dimensions measured on a
    previous pass instead of re-opening every file; entries it fills are the caller's to
    persist.
    """
    exts = {".dds", ".tga", ".png"}
    groups: dict[tuple[str, str], list[tuple[int, Path, str]]] = {}
    for path in sorted(root.rglob("*")):
        if not path.is_file() or path.suffix.lower() not in exts:
            continue
        rel = path.relative_to(root).as_posix()
        stem, ext = rel.rsplit(".", 1)
        m = _LEVEL_RE.match(stem.lower())
        level = int(m.group("level")) if m else -1
        base = m.group("base") if m else stem.lower()
        groups.setdefault((base, ext.lower()), []).append((level, path, rel))

    items: list[WorkItem] = []
    skips: list[SkipRecord] = []
    for (_base, _ext), variants in groups.items():
        variants.sort(key=lambda v: v[0])
        level, path, rel = variants[-1]
        if len(variants) > 1:
            for lv, _p, r in variants[:-1]:
                skips.append(SkipRecord(r, f"lower mip level _l{lv} (base kept: _l{level})"))
        cls = classify(rel)
        if cls == "font":
            skips.append(SkipRecord(rel, "font atlas (glyph metrics must stay exact)"))
            continue
        if cls == "ui":
            skips.append(SkipRecord(rel, "UI atlas (drawn at fixed size by the UI)"))
            continue
        if "cube" in path.name.lower():
            skips.append(SkipRecord(rel, "cube map (2-D upscaler has no sensible face pass)"))
            continue
        size = None
        if dim_cache is not None:
            cached = dim_cache.get(rel)
            if cached:
                size = (int(cached[0]), int(cached[1]))
        if size is None:
            try:
                with Image.open(path) as im:
                    size = (im.width, im.height)
            except Exception as exc:  # noqa: BLE001 - report, never crash
                skips.append(SkipRecord(rel, f"undecodable: {type(exc).__name__}: {exc}"))
                continue
            if dim_cache is not None:
                dim_cache[rel] = [size[0], size[1]]
        if max(size) < MIN_SOURCE:
            skips.append(SkipRecord(rel, f"tiny ({size[0]}x{size[1]} < {MIN_SOURCE})"))
            continue
        scale = choose_scale(size, args.max_size)
        if scale is None:
            skips.append(SkipRecord(rel, f"already at cap ({size[0]}x{size[1]} x2 > {args.max_size})"))
            continue
        if args.only and args.only.lower() not in rel.lower():
            skips.append(SkipRecord(rel, f"--only filter ({args.only})"))
            continue
        model = args.model or DEFAULT_MODEL_MAP.get(cls, DEFAULT_MODEL)
        if args.scale:
            scale = args.scale
        # Decided from the texels when the run hashes the source (`is_normal_map`), never from
        # the name: `figure_animal_buffalo_normal` is the colour map of the "normal" buffalo.
        normal = False
        tiled = cls in TILING_CLASSES
        items.append(
            WorkItem(
                rel=rel.rsplit(".", 1)[0],
                src=path,
                cls=cls,
                model=model,
                scale=scale,
                tiled=tiled,
                normal=normal,
                size=size,
                source_format=path.suffix.lower().lstrip("."),
                level=level,
            )
        )
    if args.limit:
        items = items[: args.limit]
    return items, skips


def listing_signature(root: Path) -> str:
    """A cheap fingerprint of the texture tree: path, size and mtime of every file."""
    exts = {".dds", ".tga", ".png"}
    rows = []
    for path in sorted(root.rglob("*")):
        if path.is_file() and path.suffix.lower() in exts:
            st = path.stat()
            rows.append(f"{path.relative_to(root).as_posix()}|{st.st_size}|{int(st.st_mtime)}")
    return hashlib.sha1("\n".join(rows).encode("utf-8")).hexdigest()


def load_dim_cache(cache_path: Path, signature: str) -> dict[str, list[int]]:
    data = read_json(cache_path)
    if data.get("signature") == signature:
        return {k: v for k, v in data.get("sizes", {}).items()}
    return {}


def save_dim_cache(cache_path: Path, signature: str, sizes: dict[str, list[int]]) -> None:
    atomic_write_json(cache_path, {"signature": signature, "sizes": sizes})


def enumerate_cached(
    root: Path, args: argparse.Namespace, gamedata: Path
) -> tuple[list[WorkItem], list[SkipRecord]]:
    """``enumerate_work`` with the on-disk dimension cache a resumed run reuses."""
    cache_path = gamedata / "textures_hd" / ".texture_index.json"
    signature = listing_signature(root)
    cache = load_dim_cache(cache_path, signature)
    items, skips = enumerate_work(root, args, cache)
    save_dim_cache(cache_path, signature, cache)
    return items, skips


# --------------------------------------------------------------------------------------
# The tool: download, verify, extract
# --------------------------------------------------------------------------------------


@dataclass
class Tool:
    exe: Path
    models_dir: Path
    version: str


def tool_paths(gamedata: Path) -> tuple[Path, Path]:
    tools = gamedata / "tools"
    return tools / "realesrgan" / f"{TOOL_NAME}.exe", tools / "realesrgan" / "models"


def tool_is_ready(gamedata: Path) -> bool:
    exe, models = tool_paths(gamedata)
    return exe.is_file() and models.is_dir() and any(models.glob("*.param"))


def download_tool(gamedata: Path, zip_sha: str, url: str) -> Path:
    tools = gamedata / "tools"
    tools.mkdir(parents=True, exist_ok=True)
    dest = tools / Path(url).name
    if dest.is_file() and sha256_file(dest).lower() == zip_sha.lower():
        return dest
    print(f"downloading {url}")
    tmp = dest.with_suffix(dest.suffix + ".part")
    with urllib.request.urlopen(url, timeout=300) as resp, open(tmp, "wb") as out:
        shutil.copyfileobj(resp, out)
    got = sha256_file(tmp).lower()
    if got != zip_sha.lower():
        tmp.unlink(missing_ok=True)
        raise SystemExit(f"checksum mismatch for {url}: got {got}, want {zip_sha}")
    os.replace(tmp, dest)
    return dest


def ensure_tool(gamedata: Path, args: argparse.Namespace) -> Tool:
    exe, models = tool_paths(gamedata)
    if not tool_is_ready(gamedata):
        if args.no_download:
            raise SystemExit(
                f"tool missing under {exe.parent} and --no-download was given; run `setup`"
            )
        zip_path = download_tool(gamedata, args.tool_sha256, args.tool_url)
        target = exe.parent
        target.mkdir(parents=True, exist_ok=True)
        with zipfile.ZipFile(zip_path) as zf:
            for member in zf.namelist():
                # The release ships two demo files and a video we do not need.
                if member in ("input.jpg", "input2.jpg", "onepiece_demo.mp4", "README_windows.md"):
                    continue
                zf.extract(member, target)
    return Tool(exe=exe, models_dir=models, version=TOOL_VERSION)


def vulkan_available(exe: Path, models_dir: Path, workdir: Path) -> bool:
    """Run one tiny image through the tool; a Vulkan device answers, else it fails."""
    probe_in = workdir / "probe_in.png"
    probe_out = workdir / "probe_out.png"
    Image.fromarray(np.zeros((16, 16, 3), dtype=np.uint8)).save(probe_in)
    try:
        proc = subprocess.run(
            [
                str(exe), "-i", str(probe_in), "-o", str(probe_out),
                "-s", "2", "-n", "realesrgan-x4plus", "-m", str(models_dir),
            ],
            capture_output=True, text=True, timeout=180,
        )
    except (OSError, subprocess.TimeoutExpired):
        return False
    return proc.returncode == 0 and probe_out.is_file()


# --------------------------------------------------------------------------------------
# Image pipeline
# --------------------------------------------------------------------------------------


def wrap_pad(arr: np.ndarray, pad: int) -> np.ndarray:
    if pad <= 0:
        return arr
    return np.pad(arr, ((pad, pad), (pad, pad), (0, 0)), mode="wrap")


def bleed_rgb(rgb: np.ndarray, alpha: np.ndarray, iterations: int) -> np.ndarray:
    """Push opaque colour into transparent pixels so the model has no black halo."""
    if iterations <= 0:
        return rgb
    known = alpha > 0
    if known.all():
        return rgb
    out = rgb.astype(np.float32)
    for _ in range(iterations):
        if known.all():
            break
        filled = known.copy()
        for dy, dx in ((1, 0), (-1, 0), (0, 1), (0, -1)):
            sk = np.roll(known, (dy, dx), (0, 1))
            so = np.roll(out, (dy, dx), (0, 1))
            take = sk & ~known
            out[take] = so[take]
            filled |= take
        known = filled
    return np.clip(out + 0.5, 0, 255).astype(np.uint8)


def renormalize(rgb: np.ndarray) -> np.ndarray:
    """Renormalise an upscaled tangent-space normal map back to unit length."""
    n = rgb.astype(np.float32) / 255.0 * 2.0 - 1.0
    length = np.sqrt(np.sum(n * n, axis=-1, keepdims=True))
    length[length == 0] = 1.0
    n = n / length
    return np.clip((n * 0.5 + 0.5) * 255.0 + 0.5, 0, 255).astype(np.uint8)


@dataclass
class Prepared:
    item: WorkItem
    key: str
    rgb_path: Path
    alpha_path: Path | None
    has_alpha: bool
    pad: int


def prepare(item: WorkItem, in_dir: Path, args: argparse.Namespace) -> Prepared:
    """Decode a texture and write the PNG(s) the upscaler consumes."""
    with Image.open(item.src) as im:
        rgba = np.asarray(im.convert("RGBA"))
    alpha = rgba[..., 3]
    has_alpha = bool((alpha != 255).any())
    pad = TILE_PAD if item.tiled else 0
    rgb = rgba[..., :3]
    if has_alpha:
        rgb = bleed_rgb(rgb, alpha, args.alpha_bleed)
    rgb = wrap_pad(rgb, pad)
    key = hashlib.sha1(item.rel.encode("utf-8")).hexdigest()[:16]
    rgb_path = in_dir / f"{key}_rgb.png"
    Image.fromarray(rgb).save(rgb_path)
    alpha_path = None
    if has_alpha:
        a3 = np.repeat(alpha[..., None], 3, axis=2)
        a3 = wrap_pad(a3, pad)
        alpha_path = in_dir / f"{key}_a.png"
        Image.fromarray(a3).save(alpha_path)
    return Prepared(item, key, rgb_path, alpha_path, has_alpha, pad)


def combine(prep: Prepared, out_dir: Path) -> np.ndarray:
    """Read the upscaled PNG(s), crop the tile pad, recombine; return the final RGBA/RGB array."""
    item = prep.item
    want = (item.size[0] * item.scale, item.size[1] * item.scale)

    def fit(arr: np.ndarray) -> np.ndarray:
        # The result is `factor` times the (padded) source: EXE_SCALE from the executable, the
        # item's scale from the CPU fallback. Crop the tile pad at that factor, then resample
        # to the wanted size when the factor is not the wanted scale.
        factor = arr.shape[1] // (item.size[0] + 2 * prep.pad)
        p = prep.pad * factor
        if p:
            arr = arr[p : arr.shape[0] - p, p : arr.shape[1] - p]
        if (arr.shape[1], arr.shape[0]) != want:
            mode = "L" if arr.ndim == 2 else "RGB"
            arr = np.asarray(Image.fromarray(arr, mode).resize(want, Image.LANCZOS))
        return arr

    rgb = fit(np.asarray(Image.open(out_dir / f"{prep.key}_rgb.png").convert("RGB")))
    if item.normal:
        rgb = renormalize(rgb)
    else:
        with Image.open(item.src) as im:
            source = np.asarray(im.convert("RGBA"))
        # A terrain ground level (`landscape_<ground>_l<N>`): its alpha is data (ground19).
        stem = item.rel.replace("\\", "/").rsplit("/", 1)[-1].rsplit(".", 1)[0].lower()
        ground_level = stem.startswith("landscape_") and stem.rsplit("_l", 1)[-1].isdigit()
        rgb = restore_source_colour(rgb, source, item.tiled, ground_level)
    if prep.has_alpha:
        a = fit(np.asarray(Image.open(out_dir / f"{prep.key}_a.png").convert("RGB"))[..., 0])
        return np.dstack([rgb, a])
    return rgb


def flat_png_name(rel: str) -> str:
    """The output's file name: the folder is flat, the texture's lower-case name + ``.png``."""
    return rel.rsplit("/", 1)[-1].lower() + ".png"


# A tangent-space normal map's texels decode to unit vectors: the mean distance of their length
# from 1 and its spread stay under this (the shipped `waternormal*`: 0.00; every colour texture
# with "normal" in its name - the "normal" variant of a creature - is above 0.2).
NORMAL_LENGTH_TOLERANCE = 0.1


def is_normal_map(rgba: np.ndarray) -> bool:
    """Whether the texture is a normal map, from its texels (ASSETS-02, render13-final)."""
    v = rgba[..., :3].astype(np.float32) / 255.0 * 2.0 - 1.0
    length = np.sqrt((v * v).sum(axis=-1))
    return bool(
        np.abs(length - 1.0).mean() < NORMAL_LENGTH_TOLERANCE
        and length.std() < NORMAL_LENGTH_TOLERANCE
        and v[..., 2].mean() > 0.5
    )


def restore_source_colour(
    rgb: np.ndarray, source: np.ndarray, tiled: bool, colour_under_alpha: bool = False
) -> np.ndarray:
    """Bring the upscale's low frequencies back to the source (ASSETS-02, render13-final).

    The models shift colour and brightness (realesrgan-x4plus darkens the terrain `...d` maps by
    13-19 grey levels). Per source texel the difference between the source colour and the mean of
    the upscale's block over it is taken where the source is visible (alpha-weighted), smoothed
    by a [1 2 1] kernel (normalised by the weight, so the transparent texels take their visible
    neighbours' correction), and added back bilinearly. The model's detail stays; its average over
    each source texel is the source's again. ``sfkit``'s converter applies the same rule
    (`restore_source_colour` in apps/sfkit/src/assets_convert.rs).
    """
    sh, sw = source.shape[:2]
    h, w = rgb.shape[:2]
    if sw == 0 or sh == 0 or w % sw or h % sh or w // sw != h // sh:
        return rgb
    k = w // sw
    # A terrain ground level (`colour_under_alpha`, ground19): its alpha is a blend strip and the
    # colour under a zero alpha is drawn, so every texel counts with weight 1.
    weight = (
        np.ones((sh, sw), dtype=np.float64)
        if colour_under_alpha
        else source[..., 3].astype(np.float64) / 255.0
    )
    if not weight.any():
        return rgb
    down = rgb.astype(np.float64).reshape(sh, k, sw, k, 3).mean(axis=(1, 3))
    delta = (source[..., :3].astype(np.float64) - down) * weight[..., None]
    mode = "wrap" if tiled else "edge"

    def blur(a: np.ndarray) -> np.ndarray:
        p = np.pad(a, ((1, 1), (1, 1)) + ((0, 0),) * (a.ndim - 2), mode=mode)
        a = (p[:-2] + 2 * p[1:-1] + p[2:]) / 4
        return (a[:, :-2] + 2 * a[:, 1:-1] + a[:, 2:]) / 4

    num, den = blur(delta), blur(weight)
    d = np.where(den[..., None] > 1e-3, num / np.maximum(den, 1e-3)[..., None], 0.0)
    # Bilinear onto the upscale's grid at texel centres.
    p = np.pad(d, ((1, 1), (1, 1), (0, 0)), mode=mode)
    ys = (np.arange(h) + 0.5) / k + 0.5
    xs = (np.arange(w) + 0.5) / k + 0.5
    y0 = np.floor(ys).astype(int)
    x0 = np.floor(xs).astype(int)
    fy = (ys - y0)[:, None, None]
    fx = (xs - x0)[None, :, None]
    top = p[y0][:, x0] * (1 - fx) + p[y0][:, x0 + 1] * fx
    bottom = p[y0 + 1][:, x0] * (1 - fx) + p[y0 + 1][:, x0 + 1] * fx
    up = top * (1 - fy) + bottom * fy
    return np.clip(rgb.astype(np.float64) + up + 0.5, 0, 255).astype(np.uint8)


REGISTRATION_LIMIT = 16.0


def check_registration(prep: Prepared, out: np.ndarray) -> None:
    """Refuse a result that is not the source made bigger (monument-r42).

    Both are brought to 64x64 and their mean absolute RGB difference is compared with
    REGISTRATION_LIMIT: a faithful upscale sits near 5, the misregistered `-s 2` output near 30.
    """
    src = np.asarray(Image.open(prep.rgb_path).convert("RGB"))
    if prep.pad:
        p = prep.pad
        src = src[p : src.shape[0] - p, p : src.shape[1] - p]

    def small(a: np.ndarray) -> np.ndarray:
        img = Image.fromarray(np.ascontiguousarray(a[..., :3]))
        return np.asarray(img.resize((64, 64), Image.BOX), dtype=np.float32)

    diff = float(np.abs(small(src) - small(out)).mean())
    if diff > REGISTRATION_LIMIT:
        raise ValueError(f"upscaled result is not registered to its source (mean diff {diff:.1f})")


def finalize(prep: Prepared, out_dir: Path, hd_root: Path, seconds: float) -> dict:
    """Combine the upscaled PNG(s) and save them into ``textures_hd``.

    The folder is flat, as the converter (``sfkit assets.convert``) and the renderer's lookup
    read it: the file is the texture's lower-case file name without extension, so a texture in a
    sub-folder of the install lands at ``textures_hd/<name>.png``.
    """
    out = combine(prep, out_dir)
    check_registration(prep, out)
    dest = hd_root / flat_png_name(prep.item.rel)
    dest.parent.mkdir(parents=True, exist_ok=True)
    Image.fromarray(out).save(dest, compress_level=3)
    return {
        "output": dest.name,
        "output_path": dest.relative_to(hd_root).as_posix(),
        "output_size": [int(out.shape[1]), int(out.shape[0])],
        "output_sha256": sha256_file(dest),
        "output_bytes": dest.stat().st_size,
        "seconds": round(seconds, 3),
    }


def run_exe(tool: Tool, exe_in: Path, exe_out: Path, model: str, scale: int, exe_j: str) -> tuple[bool, str]:
    exe_out.mkdir(parents=True, exist_ok=True)
    cmd = [
        str(tool.exe), "-i", str(exe_in), "-o", str(exe_out),
        "-s", str(EXE_SCALE), "-n", model, "-m", str(tool.models_dir), "-j", exe_j,
    ]
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True)
    except OSError as exc:
        return False, str(exc)
    if proc.returncode != 0:
        return False, (proc.stderr or proc.stdout or "").strip()[-500:]
    return True, ""


def cpu_upscale(prep: Prepared, out_dir: Path) -> None:
    """Fallback: Pillow Lanczos, same file layout the GPU pass produces."""
    for src, name in ((prep.rgb_path, f"{prep.key}_rgb.png"), (prep.alpha_path, f"{prep.key}_a.png")):
        if src is None:
            continue
        with Image.open(src) as im:
            up = im.resize(
                (im.width * prep.item.scale, im.height * prep.item.scale), Image.LANCZOS
            )
            up.save(out_dir / name)


# --------------------------------------------------------------------------------------
# The worker
# --------------------------------------------------------------------------------------


class Runner:
    def __init__(self, args: argparse.Namespace):
        self.args = args
        self.gamedata = resolve_gamedata(args)
        self.root = resolve_texture_root(args)
        self.hd_root = self.gamedata / "textures_hd"
        self.manifest_path = self.hd_root / "upscale_manifest.json"
        self.progress_path = Path(args.progress_file) if args.progress_file else (
            self.gamedata / "upscale_progress.json"
        )
        self.manifest = read_json(self.manifest_path)
        if self.manifest.get("format") != MANIFEST_FORMAT:
            self.manifest = {"format": MANIFEST_FORMAT, "entries": {}}
        self.manifest.setdefault("entries", {})
        self._stop = False
        self._t0 = time.time()
        self._counts = {"done": 0, "skipped": 0, "failed": 0, "resumed": 0}
        self._current = ""

    # -- progress ----------------------------------------------------------------

    def _write_progress(self, state: str, total: int, last_error: str | None = None) -> None:
        elapsed = time.time() - self._t0
        done = self._counts["done"] + self._counts["resumed"]
        remaining = max(0, total - done - self._counts["failed"])
        rate = elapsed / done if done else 0.0
        data = {
            "format": PROGRESS_FORMAT,
            "state": state,
            "tool": {"name": TOOL_NAME, "version": TOOL_VERSION},
            "backend": self.args._backend,
            "gamedata": str(self.gamedata),
            "texture_root": str(self.root),
            "total": total,
            "done": self._counts["done"],
            "resumed": self._counts["resumed"],
            "skipped": self._counts["skipped"],
            "failed": self._counts["failed"],
            "current": self._current,
            "started": getattr(self, "_started_iso", None),
            "updated": now_iso(),
            "elapsed_s": round(elapsed, 1),
            "eta_s": round(rate * remaining, 1) if rate else None,
            "last_error": last_error,
            # The worker's PID: `status` and a stuck-run check can tell a live run from a dead one.
            "pid": os.getpid(),
        }
        atomic_write_json(self.progress_path, data)

    # -- manifest ----------------------------------------------------------------

    def _up_to_date(self, item: WorkItem) -> bool:
        entry = self.manifest["entries"].get(item.rel)
        if not entry:
            return False
        want = {
            "source_sha256": item.source_hash,
            "model": item.model,
            "scale": item.scale,
            "max_size": self.args.max_size,
            "tiled": item.tiled,
            "normal": item.normal,
            "tool_version": TOOL_VERSION,
        }
        if any(entry.get(k) != v for k, v in want.items()):
            return False
        # A scale-2/3 result from before the native-scale fix is misregistered: redo it.
        if item.scale != EXE_SCALE and entry.get("pass") != PASS_NATIVE:
            return False
        # The folder is flat (`finalize`): a sub-folder texture's output is at the top.
        out = self.hd_root / flat_png_name(item.rel)
        return out.is_file() and sha256_file(out) == entry.get("output_sha256")

    def _record(self, item: WorkItem, result: dict) -> None:
        self.manifest["entries"][item.rel] = {
            "source": item.src.name,
            "source_path": item.rel + "." + item.source_format,
            "source_sha256": item.source_hash,
            "source_size": list(item.size),
            "source_format": item.source_format,
            "class": item.cls,
            "model": item.model,
            "scale": item.scale,
            "max_size": self.args.max_size,
            "tiled": item.tiled,
            "normal": item.normal,
            "tool_version": TOOL_VERSION,
            "pass": PASS_NATIVE,
            "date": now_iso(),
            **result,
        }

    # -- main --------------------------------------------------------------------

    def run(self) -> int:
        items, skips = enumerate_cached(self.root, self.args, self.gamedata)
        if getattr(self.args, "sample", 0):
            # A measured sample: N items spread evenly over the whole list (all classes mixed).
            step = max(1, len(items) // self.args.sample)
            items = items[::step][: self.args.sample]
        self._counts["skipped"] = len(skips)
        self._started_iso = now_iso()
        total = len(items)
        print(f"gamedata     : {self.gamedata}")
        print(f"texture root : {self.root}")
        print(f"output       : {self.hd_root}")
        print(f"to upscale   : {total} textures ({len(skips)} skipped)")
        if not items:
            self._write_progress("done", 0)
            return 0

        backend = "cpu" if self.args.force_cpu else "gpu"
        tool = None
        if backend == "gpu":
            tool = ensure_tool(self.gamedata, self.args)
            with tempfile.TemporaryDirectory(prefix="of-upscale-probe-") as probe:
                if not vulkan_available(tool.exe, tool.models_dir, Path(probe)):
                    print("no Vulkan GPU answered; falling back to CPU (Pillow Lanczos)")
                    backend = "cpu"
        self.args._backend = backend
        print(
            "backend      : gpu (realesrgan-ncnn-vulkan, Vulkan)"
            if backend == "gpu"
            else "backend      : cpu (Pillow Lanczos; --force-cpu or no Vulkan device)"
        )

        # Resume: hash sources and drop the finished ones.
        pending: list[WorkItem] = []
        for item in items:
            item.source_hash = sha256_file(item.src)
            try:
                with Image.open(item.src) as im:
                    item.normal = is_normal_map(np.asarray(im.convert("RGBA")))
            except Exception:  # noqa: BLE001 - prepare() reports an undecodable source
                item.normal = False
            if not self.args.force and self._up_to_date(item):
                self._counts["resumed"] += 1
                continue
            pending.append(item)
        print(f"resume       : {self._counts['resumed']} already done, {len(pending)} pending")
        self._write_progress("running", len(pending))
        if not pending:
            self._write_progress("done", 0)
            return 0

        try:
            if backend == "gpu":
                self._run_gpu(tool, pending)
            else:
                self._run_cpu(pending)
        except KeyboardInterrupt:
            print("\ninterrupted; progress saved, rerun `run` to resume")
            self._write_progress("interrupted", len(pending))
            self._save_manifest()
            return 130
        self._save_manifest()
        state = "done" if self._counts["failed"] == 0 else "done_with_failures"
        self._write_progress(state, len(pending))
        print(
            f"finished: {self._counts['done']} upscaled, {self._counts['resumed']} resumed, "
            f"{self._counts['failed']} failed in {human_secs(time.time() - self._t0)}"
        )
        return 0 if self._counts["failed"] == 0 else 1

    def _save_manifest(self) -> None:
        self.manifest["tool"] = {"name": TOOL_NAME, "version": TOOL_VERSION}
        self.manifest["settings"] = {
            "scale_default": 4,
            "max_size": self.args.max_size,
            "tile_pad": TILE_PAD,
            "min_source": MIN_SOURCE,
        }
        self.manifest["updated"] = now_iso()
        atomic_write_json(self.manifest_path, self.manifest)

    def _run_cpu(self, items: list[WorkItem]) -> None:
        with tempfile.TemporaryDirectory(prefix="of-upscale-cpu-") as tmp:
            tmp = Path(tmp)
            in_dir, out_dir = tmp / "in", tmp / "out"
            in_dir.mkdir(); out_dir.mkdir()
            for item in items:
                if self._stop:
                    break
                self._current = item.rel
                t = time.time()
                prep = prepare(item, in_dir, self.args)
                cpu_upscale(prep, out_dir)
                exe_share = time.time() - t
                self._finish(item, prep, out_dir, exe_share)
                # Bound the temp dir: the upscaled PNGs are no longer needed.
                for produced in (out_dir / f"{prep.key}_rgb.png", out_dir / f"{prep.key}_a.png"):
                    produced.unlink(missing_ok=True)
                for consumed in (prep.rgb_path, prep.alpha_path):
                    if consumed is not None:
                        consumed.unlink(missing_ok=True)
                self._write_progress("running", len(items))

    def _run_gpu(self, tool: Tool, items: list[WorkItem]) -> None:
        # Batch by (model, scale) so one tool launch amortises its startup over many
        # textures.  Chunk size bounds the GPU's working set.
        groups: dict[tuple[str, int], list[WorkItem]] = {}
        for item in items:
            groups.setdefault((item.model, item.scale), []).append(item)
        for (model, scale), group in groups.items():
            for i in range(0, len(group), self.args.chunk):
                if self._stop:
                    return
                chunk = group[i : i + self.args.chunk]
                self._process_chunk(tool, model, scale, chunk)
                self._save_manifest()
                self._write_progress("running", len(items))

    def _process_chunk(self, tool: Tool, model: str, scale: int, chunk: list[WorkItem]) -> None:
        with tempfile.TemporaryDirectory(prefix="of-upscale-") as tmp:
            tmp = Path(tmp)
            in_dir, out_dir = tmp / "in", tmp / "out"
            in_dir.mkdir(); out_dir.mkdir()
            preps: list[Prepared] = []
            for item in chunk:
                self._current = item.rel
                try:
                    preps.append(prepare(item, in_dir, self.args))
                except Exception as exc:  # noqa: BLE001
                    self._counts["failed"] += 1
                    print(f"  FAIL prepare {item.rel}: {exc}")
            if not preps:
                return
            t0 = time.time()
            ok, err = run_exe(tool, in_dir, out_dir, model, scale, self.args.exe_j)
            if not ok:
                # A whole chunk can fail on one bad image; retry one by one.
                print(f"  chunk failed ({err}); retrying per image")
                ok, err = True, ""
                for prep in preps:
                    one_in, one_out = tmp / "one_in", tmp / "one_out"
                    one_in.mkdir(exist_ok=True); one_out.mkdir(exist_ok=True)
                    shutil.copy2(prep.rgb_path, one_in / prep.rgb_path.name)
                    if prep.alpha_path:
                        shutil.copy2(prep.alpha_path, one_in / prep.alpha_path.name)
                    good, e = run_exe(tool, one_in, one_out, model, scale, self.args.exe_j)
                    if good:
                        for f in one_out.glob("*.png"):
                            shutil.copy2(f, out_dir / f.name)
                    else:
                        ok = False
                        err = e
                        print(f"  FAIL exe {prep.item.rel}: {e}")
            per_image = (time.time() - t0) / max(1, len(preps))
            for prep in preps:
                if not (out_dir / f"{prep.key}_rgb.png").is_file():
                    self._counts["failed"] += 1
                    continue
                self._finish(prep.item, prep, out_dir, per_image)

    def _finish(self, item: WorkItem, prep: Prepared, out_dir: Path, exe_share: float) -> None:
        t = time.time()
        try:
            result = finalize(prep, out_dir, self.hd_root, 0.0)
        except Exception as exc:  # noqa: BLE001
            self._counts["failed"] += 1
            print(f"  FAIL finalize {item.rel}: {exc}")
            return
        save_s = time.time() - t
        result["seconds"] = round(exe_share + save_s, 3)
        self._record(item, result)
        self._counts["done"] += 1
        print(
            f"  {item.rel} [{item.cls}] {item.size[0]}x{item.size[1]} x{item.scale} "
            f"-> {result['output_size'][0]}x{result['output_size'][1]} "
            f"{result['seconds']:.2f}s (gpu {exe_share:.2f} + save {save_s:.2f})"
        )


# --------------------------------------------------------------------------------------
# sfkit converter hand-off
# --------------------------------------------------------------------------------------


def call_sfkit_convert(gamedata: Path, args: argparse.Namespace) -> None:
    """Hand the PNGs to the texfmt lane's converter (`sfkit assets.convert --hd`).

    The command is `sfkit command call assets.convert --params <json>` on main. Only the HD
    folder is converted here (``install_textures`` false: the install's own textures are the
    texfmt lane's job and default to on). A failure is reported, never fatal, so the PNGs stay
    usable.
    """
    if args.no_sfkit:
        return
    sfkit = args.sfkit or shutil.which("sfkit")
    if not sfkit:
        print(
            "sfkit not on PATH; skipping the HD conversion step (run "
            "`sfkit command call assets.convert --params '{\"hd\":true,\"install_textures\":false}'` later)"
        )
        return
    params = {"gamedata": str(gamedata), "hd": True, "install_textures": False}
    cmd = [sfkit, "command", "call", "assets.convert", "--params", json.dumps(params)]
    print("converting HD textures:", " ".join(cmd))
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True)
    except OSError as exc:
        print(f"sfkit not runnable: {exc}")
        return
    if proc.returncode != 0:
        print(
            "sfkit command call assets.convert failed:\n"
            + (proc.stderr or proc.stdout or "").strip()[-800:]
        )
    else:
        print(proc.stdout.strip()[-800:])


# --------------------------------------------------------------------------------------
# Samples
# --------------------------------------------------------------------------------------


SAMPLE_PLAN = [
    # (class, how many, name predicate) - the owner asked for terrain, figure skin,
    # building and tree textures; the predicates avoid decals/normals/utility maps except
    # for the explicit normal-map rows, which show the renormalise path.
    ("terrain", 8, lambda n: "landscape_" in n and not any(
        x in n for x in ("decal", "blood", "attachment", "normal", "ripple"))),
    ("figure", 8, lambda n: "normal" not in n and "shadow" not in n),
    ("figure", 2, lambda n: "normal" in n),
    ("building", 7, lambda n: "decal" not in n and "normal" not in n),
    ("nature", 7, lambda n: "tree" in n and not any(
        x in n for x in ("normal", "cut", "decal"))),
]


def pick_samples(items: list[WorkItem]) -> list[WorkItem]:
    by_class: dict[str, list[WorkItem]] = {}
    for item in items:
        by_class.setdefault(item.cls, []).append(item)
    chosen: list[WorkItem] = []
    for cls, want, predicate in SAMPLE_PLAN:
        pool = [i for i in by_class.get(cls, []) if predicate(i.rel.rsplit("/", 1)[-1].lower())]
        if not pool:
            pool = by_class.get(cls, [])
        pool.sort(key=lambda i: (abs(max(i.size) - 256), i.rel))
        chosen += pool[:want]
    return chosen


def comparison_sheet(before: np.ndarray, after: np.ndarray, scale: int, display: int = 384) -> np.ndarray:
    """A crop of the source next to the matching crop of the HD, at equal display size."""
    crop = min(128, before.shape[0], before.shape[1])
    y = max(0, (before.shape[0] - crop) // 2)
    x = max(0, (before.shape[1] - crop) // 2)
    b = before[y : y + crop, x : x + crop]
    hy, hx = y * scale, x * scale
    a = after[hy : hy + crop * scale, hx : hx + crop * scale]
    b_img = Image.fromarray(b).resize((display, display), Image.NEAREST)
    a_img = Image.fromarray(a).resize((display, display), Image.LANCZOS)
    sheet = Image.new("RGB", (display * 2 + 4, display), (32, 32, 32))
    sheet.paste(b_img, (0, 0))
    sheet.paste(a_img, (display + 4, 0))
    return np.asarray(sheet)


def cmd_samples(args: argparse.Namespace) -> int:
    runner = Runner(args)
    runner.args._backend = "cpu" if args.force_cpu else "gpu"
    tool = None
    if runner.args._backend == "gpu":
        tool = ensure_tool(runner.gamedata, runner.args)
        with tempfile.TemporaryDirectory(prefix="of-upscale-probe-") as probe:
            if not vulkan_available(tool.exe, tool.models_dir, Path(probe)):
                runner.args._backend = "cpu"
    items, _ = enumerate_cached(runner.root, args, runner.gamedata)
    samples = pick_samples(items)
    out_root = Path(args.out).resolve()
    out_root.mkdir(parents=True, exist_ok=True)
    print(f"{len(samples)} samples -> {out_root} (backend={runner.args._backend})")
    timings = []
    with tempfile.TemporaryDirectory(prefix="of-upscale-samples-") as tmp:
        tmp = Path(tmp)
        in_dir, out_dir = tmp / "in", tmp / "out"
        in_dir.mkdir(); out_dir.mkdir()
        preps = {item.rel: prepare(item, in_dir, args) for item in samples}
        # One tool launch per (model, scale); the per-texture time is the launch time
        # divided by its batch, which is the marginal cost (the launch has a large fixed
        # model-load cost).
        groups: dict[tuple[str, int], list[WorkItem]] = {}
        for item in samples:
            groups.setdefault((item.model, item.scale), []).append(item)
        exe_share: dict[str, float] = {}
        for (model, scale), group in groups.items():
            t0 = time.time()
            if runner.args._backend == "gpu":
                ok, err = run_exe(tool, in_dir, out_dir, model, scale, args.exe_j)
                if not ok:
                    print(f"  exe failed for {model} x{scale}: {err}")
                    continue
            else:
                for it in group:
                    cpu_upscale(preps[it.rel], out_dir)
            per = (time.time() - t0) / max(1, len(group))
            for it in group:
                exe_share[it.rel] = per
        for item in samples:
            prep = preps[item.rel]
            if not (out_dir / f"{prep.key}_rgb.png").is_file():
                continue
            t = time.time()
            after = combine(prep, out_dir)
            save_s = time.time() - t
            with Image.open(item.src) as im:
                before = np.asarray(im.convert("RGB"))
            stem = item.rel.replace("/", "__")
            Image.fromarray(after).save(out_root / f"{stem}__after.png", compress_level=3)
            sheet = comparison_sheet(before, after, item.scale)
            Image.fromarray(sheet).save(out_root / f"{stem}__cmp.png", compress_level=3)
            total = exe_share.get(item.rel, 0.0) + save_s
            timings.append(
                {
                    "rel": item.rel,
                    "class": item.cls,
                    "model": item.model,
                    "scale": item.scale,
                    "source_size": list(item.size),
                    "output_size": [int(after.shape[1]), int(after.shape[0])],
                    "exe_marginal_s": round(exe_share.get(item.rel, 0.0), 3),
                    "save_s": round(save_s, 3),
                    "total_s": round(total, 3),
                }
            )
            print(
                f"  {item.rel} [{item.cls}] {item.model} {item.size[0]}x{item.size[1]} "
                f"x{item.scale} gpu {exe_share.get(item.rel, 0):.2f}s save {save_s:.2f}s"
            )
    atomic_write_json(
        out_root / "timings.json",
        {"backend": runner.args._backend, "samples": timings},
    )
    if timings:
        avg = sum(t["total_s"] for t in timings) / len(timings)
        print(f"average {avg:.2f}s/texture over {len(timings)} samples (backend={runner.args._backend})")
    return 0


# --------------------------------------------------------------------------------------
# Commands
# --------------------------------------------------------------------------------------


def cmd_setup(args: argparse.Namespace) -> int:
    gamedata = resolve_gamedata(args)
    tool = ensure_tool(gamedata, args)
    ok = vulkan_available(tool.exe, tool.models_dir, Path(tempfile.mkdtemp(prefix="of-upscale-")))
    print(f"tool   : {tool.exe}")
    print(f"models : {tool.models_dir}")
    print(f"vulkan : {'yes' if ok else 'no (CPU fallback will be used)'}")
    return 0


def cmd_list(args: argparse.Namespace) -> int:
    root = resolve_texture_root(args)
    items, skips = enumerate_cached(root, args, resolve_gamedata(args))
    import collections

    by_cls = collections.Counter(i.cls for i in items)
    by_skip = collections.Counter(s.reason.split(" (")[0].split(":")[0] for s in skips)
    print(f"texture root : {root}")
    print(f"to upscale   : {len(items)}")
    for k, v in by_cls.most_common():
        print(f"    {v:6d}  {k}")
    print(f"skipped      : {len(skips)}")
    for k, v in by_skip.most_common():
        print(f"    {v:6d}  {k}")
    return 0


def cmd_status(args: argparse.Namespace) -> int:
    gamedata = resolve_gamedata(args)
    path = Path(args.progress_file) if args.progress_file else gamedata / "upscale_progress.json"
    data = read_json(path)
    if not data:
        print(f"no progress file at {path}")
        return 1
    for k in ("state", "backend", "total", "done", "resumed", "skipped", "failed",
              "current", "elapsed_s", "eta_s", "updated", "last_error"):
        print(f"{k:10s}: {data.get(k)}")
    return 0


def cmd_start(args: argparse.Namespace) -> int:
    """Spawn the worker detached and return at once."""
    argv = [sys.executable, "-u", str(Path(__file__).resolve()), "run"]
    # Forward every run option that carries a value, so the child's configuration is
    # exactly the one that was asked for.
    for opt, attr in (
        ("--gamedata", "gamedata"), ("--texture-root", "texture_root"),
        ("--corpus", "corpus"), ("--install", "install"),
        ("--max-size", "max_size"), ("--scale", "scale"), ("--model", "model"),
        ("--only", "only"), ("--limit", "limit"), ("--progress-file", "progress_file"),
        ("--exe-j", "exe_j"), ("--alpha-bleed", "alpha_bleed"),
        ("--tool-url", "tool_url"), ("--tool-sha256", "tool_sha256"),
        ("--sfkit", "sfkit"), ("--chunk", "chunk"),
    ):
        value = getattr(args, attr, None)
        if value is not None:
            argv += [opt, str(value)]
    for flag, attr in (
        ("--no-download", "no_download"), ("--force", "force"),
        ("--force-cpu", "force_cpu"), ("--no-sfkit", "no_sfkit"),
    ):
        if getattr(args, attr, False):
            argv.append(flag)
    creationflags = 0
    if platform.system() == "Windows":
        creationflags = 0x00000008 | 0x00000200  # DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
    gamedata = resolve_gamedata(args)
    log = gamedata / "upscale.log"
    log.parent.mkdir(parents=True, exist_ok=True)
    logfh = open(log, "ab")
    proc = subprocess.Popen(argv, stdout=logfh, stderr=logfh, creationflags=creationflags)
    print(f"started pid {proc.pid}; progress: {gamedata / 'upscale_progress.json'}")
    print(f"log: {log}")
    return 0


def cmd_run(args: argparse.Namespace) -> int:
    runner = Runner(args)
    rc = runner.run()
    if rc == 0:
        call_sfkit_convert(runner.gamedata, args)
    return rc


# --------------------------------------------------------------------------------------
# CLI
# --------------------------------------------------------------------------------------


def add_common(p: argparse.ArgumentParser) -> None:
    p.add_argument("--gamedata", help="curated game folder (default $OPENFORCE_GAMEDATA or "
                                      "%LOCALAPPDATA%/OpenForce/gamedata)")
    p.add_argument("--texture-root", help="directory of shipped textures (default "
                                          "$SPELLFORCE_CORPUS/texture)")
    p.add_argument("--corpus", help="unpacked corpus root (default $SPELLFORCE_CORPUS)")
    p.add_argument("--install", help="installation root (default $SPELLFORCE_INSTALL)")
    p.add_argument("--max-size", type=int, default=MAX_OUTPUT,
                   help=f"output size cap in pixels (default {MAX_OUTPUT})")
    p.add_argument("--scale", type=int, choices=SCALE_CHOICES,
                   help="force a scale instead of the capped default")
    p.add_argument("--model", help="force one model for every texture")
    p.add_argument("--only", help="only textures whose relative path contains this text")
    p.add_argument("--limit", type=int, help="stop after N textures (debug)")
    p.add_argument("--progress-file", help="progress JSON path (default <gamedata>/upscale_progress.json)")
    p.add_argument("--exe-j", default="1:2:2", help="tool load:proc:save thread counts")
    p.add_argument("--alpha-bleed", type=int, default=4,
                   help="pixels of opaque colour to bleed into transparent areas (0 = off)")


def add_run_options(sp: argparse.ArgumentParser) -> None:
    """The options both `run` and `start` accept."""
    sp.add_argument("--tool-url", default=TOOL_ZIP_URL)
    sp.add_argument("--tool-sha256", default=TOOL_ZIP_SHA256)
    sp.add_argument("--no-download", action="store_true")
    sp.add_argument("--force", action="store_true", help="redo even finished entries")
    sp.add_argument("--force-cpu", action="store_true", help="skip the GPU, use Pillow Lanczos")
    sp.add_argument("--no-sfkit", action="store_true", help="do not call the converter at the end")
    sp.add_argument("--sfkit", help="path to the sfkit binary")
    sp.add_argument("--chunk", type=int, default=64, help="textures per tool launch")
    sp.add_argument("--sample", type=int, default=0,
                    help="upscale only N items spread evenly over the list (a measured sample)")


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="command", required=True)

    s = sub.add_parser("setup", help="download + verify the upscaler tool")
    add_common(s)
    s.add_argument("--tool-url", default=TOOL_ZIP_URL)
    s.add_argument("--tool-sha256", default=TOOL_ZIP_SHA256)
    s.add_argument("--no-download", action="store_true")
    s.set_defaults(func=cmd_setup)

    for name, fn in (("list", cmd_list), ("run", cmd_run)):
        sp = sub.add_parser(name)
        add_common(sp)
        if name == "run":
            add_run_options(sp)
        sp.set_defaults(func=fn)

    sp = sub.add_parser("status", help="print the progress file")
    add_common(sp)
    sp.set_defaults(func=cmd_status)

    sp = sub.add_parser("start", help="spawn `run` detached")
    add_common(sp)
    add_run_options(sp)
    sp.set_defaults(func=cmd_start)

    sp = sub.add_parser("samples", help="upscale a sample and write before/after crops")
    add_common(sp)
    sp.add_argument("--out", required=True, help="output directory for the crops")
    sp.add_argument("--force-cpu", action="store_true")
    sp.add_argument("--tool-url", default=TOOL_ZIP_URL)
    sp.add_argument("--tool-sha256", default=TOOL_ZIP_SHA256)
    sp.add_argument("--no-download", action="store_true")
    sp.set_defaults(func=cmd_samples)
    return p


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    if not hasattr(args, "_backend"):
        args._backend = "cpu"
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main())
