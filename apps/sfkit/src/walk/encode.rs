// SPDX-License-Identifier: GPL-3.0-or-later
//! `walk.encode`: encode a numbered PNG frame sequence (what `aiwalk_greyfell.scn`'s
//! `set frame_dir` writes) into an MP4 with ffmpeg (H15). The encoder is the same one the
//! intro transcoder locates (`sf_io::bik_transcode::Transcoder`, `SPELLFORCE_FFMPEG` then
//! `PATH`), so a machine without ffmpeg is refused by name instead of writing a half video.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};
use sf_core::error::{Error, ErrorKind, R};
use sf_io::bik_transcode::Transcoder;

use crate::commands::Context;

fn fail(kind: ErrorKind, message: impl Into<String>) -> Error {
    Error::new(kind).context(message.into())
}

/// Resolve a caller path against the session directory.
fn resolve(ctx: &Context, value: &str) -> PathBuf {
    let path = Path::new(value);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        ctx.cwd.join(path)
    }
}

/// `walk.encode {frames, out, fps?, pattern?, ffmpeg?}`: encode `frames` (a directory) into
/// `out` (an `.mp4`). The frame names are `pattern` (`%05d.png` by default, what the recording
/// scenario writes).
pub fn run(ctx: &Context, params: &Value) -> R<Value> {
    let frames = params
        .get("frames")
        .and_then(Value::as_str)
        .map(|s| resolve(ctx, s))
        .ok_or_else(|| {
            fail(
                ErrorKind::Schema,
                "walk.encode needs `frames` (a directory)",
            )
        })?;
    if !frames.is_dir() {
        return Err(fail(
            ErrorKind::Io,
            format!("frames directory {} does not exist", frames.display()),
        ));
    }
    let out = params
        .get("out")
        .and_then(Value::as_str)
        .map(|s| resolve(ctx, s))
        .ok_or_else(|| fail(ErrorKind::Schema, "walk.encode needs `out` (an .mp4 path)"))?;
    // A parameterless probe is a reach, not a job (`crate::probe`): an `.mp4` path that is a
    // directory selects no output, so the answer is a refusal instead of creating directories
    // (and starting ffmpeg) in a parameterless call.
    if out.is_dir() {
        return Err(fail(
            ErrorKind::Schema,
            format!(
                "walk.encode: `out` names the directory {}; it needs an .mp4 path",
                out.display()
            ),
        ));
    }
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| fail(ErrorKind::Io, format!("create {}: {e}", parent.display())))?;
    }
    let fps = params
        .get("fps")
        .and_then(Value::as_u64)
        .unwrap_or(30)
        .max(1);
    let pattern = params
        .get("pattern")
        .and_then(Value::as_str)
        .unwrap_or("%05d.png");
    let transcoder = match params.get("ffmpeg").and_then(Value::as_str) {
        Some(program) => Transcoder::with_program(program),
        None => Transcoder::locate()?,
    };
    let input = frames.join(pattern);
    let input = input.to_string_lossy().to_string();
    let fps_s = fps.to_string();
    let status = Command::new(transcoder.program())
        .args([
            "-y",
            "-framerate",
            &fps_s,
            "-i",
            &input,
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
        ])
        .arg(&out)
        .status()
        .map_err(|e| {
            fail(
                ErrorKind::Io,
                format!("run {}: {e}", transcoder.program().display()),
            )
        })?;
    if !status.success() {
        return Err(fail(
            ErrorKind::Internal,
            format!("ffmpeg exited with {status} encoding {input}"),
        ));
    }
    let bytes = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
    if bytes == 0 {
        return Err(fail(
            ErrorKind::Internal,
            format!("the encoder wrote no bytes to {}", out.display()),
        ));
    }
    Ok(json!({
        "frames": frames.to_string_lossy(),
        "pattern": pattern,
        "fps": fps,
        "out": out.to_string_lossy(),
        "bytes": bytes,
        "ffmpeg": transcoder.program().to_string_lossy(),
    }))
}
