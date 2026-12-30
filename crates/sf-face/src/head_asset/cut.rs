// SPDX-License-Identifier: GPL-3.0-or-later
//! Contract version 3 (ours; `docs/spec/FACE-02.md` FACE-02-72): a head whose skin is cut out of
//! the host's converted model.
//!
//! The skin's corners are not numbers of their own but **places on the host's triangles**: a
//! triangle of a host submesh and the shares of its second and third corner. Place, normal, uv
//! and bones are read off the model the game draws, so the head has no seam to what stays and at
//! rest is that model. A skin primitive names the host submesh whose material it wears.
//!
//! In the file: attribute `_SF_ON` (USHORT VEC4: the triangle's low and high half, the two
//! shares), `extras.sf_host_submesh` on the primitive, `host_hash` beside `hide`. Everything else
//! (own parts, pictures, morphs) is version 2.

use super::{bad, Bin, Doc, HeadTarget, Hide, MAX_INDICES, MAX_VERTICES};
use super::{u_of, usize_of, USHORT};
use serde_json::{json, Value};
use sf_core::error::R;

/// The contract version of a head cut out of its host.
pub const HEAD_VERSION_CUT: u64 = 3;

/// A whole share. 3 x 2^14: the halves of an edge halved 14 times and the thirds and quarters the
/// converter cuts edges into are exact.
pub const SHARE_ONE: u16 = 3 << 14;

/// A place on the host: a triangle of its submesh and the shares (of [`SHARE_ONE`]) of the
/// triangle's second and third corner; the first has the rest.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HostCorner {
    pub triangle: u32,
    pub shares: [u16; 2],
}

impl HostCorner {
    /// The weights of the triangle's three corners; exactly 1 where the place is a corner.
    pub fn weights(self) -> [f32; 3] {
        let [b, c] = self.shares;
        [SHARE_ONE.saturating_sub(b).saturating_sub(c), b, c]
            .map(|x| f32::from(x) / f32::from(SHARE_ONE))
    }
}

/// The part of the skin that lies on one host submesh and wears its material.
#[derive(Clone, Debug, PartialEq)]
pub struct CutSkin {
    /// The host part's submesh, counted from 0 as the game draws it.
    pub submesh: u32,
    pub corners: Vec<HostCorner>,
    pub indices: Vec<u32>,
    pub targets: Vec<HeadTarget>,
}

/// The skin of a version 3 head.
#[derive(Clone, Debug, PartialEq)]
pub struct CutHead {
    /// `sf_assets::gltf::topology_hash` of the model it was cut from.
    pub host_hash: u64,
    pub skins: Vec<CutSkin>,
}

impl CutHead {
    /// The version 3 part of the file's header, without its skins yet. It needs a hide list that
    /// names its host's triangle count.
    pub(super) fn header(head: &Value, hide: &Hide) -> R<CutHead> {
        if !matches!(
            hide,
            Hide::Triangles {
                host_triangles: Some(_),
                ..
            }
        ) {
            return Err(bad("a cut head needs a triangle list and host_triangles"));
        }
        let host_hash = head
            .get("host_hash")
            .and_then(Value::as_str)
            .filter(|s| s.len() == 16)
            .and_then(|s| u64::from_str_radix(s, 16).ok())
            .ok_or_else(|| bad("host_hash missing"))?;
        Ok(CutHead {
            host_hash,
            skins: Vec::new(),
        })
    }

    /// Skin primitive `p` on host submesh `submesh`, without its morph targets.
    pub(super) fn read_skin(&self, doc: &Doc<'_>, p: &Value, submesh: u64) -> R<CutSkin> {
        let submesh = u32::try_from(submesh).map_err(|_| bad("host submesh"))?;
        if self.skins.iter().any(|s| s.submesh == submesh) {
            return Err(bad(format!("host submesh {submesh} twice")));
        }
        let on = p
            .get("attributes")
            .and_then(|a| usize_of(a, "_SF_ON"))
            .ok_or_else(|| bad("_SF_ON missing"))?;
        let raw = doc.uints(on, 4, MAX_VERTICES)?;
        let mut corners = Vec::with_capacity(raw.len() / 4);
        for [low, high, b, c] in raw.as_chunks::<4>().0 {
            if [low, high, b, c].iter().any(|x| **x > u32::from(u16::MAX))
                || b + c > u32::from(SHARE_ONE)
            {
                return Err(bad("a skin corner outside its host triangle"));
            }
            corners.push(HostCorner {
                triangle: low | high << 16,
                shares: [*b as u16, *c as u16],
            });
        }
        let indices = doc.uints(
            usize_of(p, "indices").ok_or_else(|| bad("a skin without indices"))?,
            1,
            MAX_INDICES,
        )?;
        if indices.len() % 3 != 0 || indices.iter().any(|i| *i as usize >= corners.len()) {
            return Err(bad("a skin index outside its corners"));
        }
        if u_of(p, "mode").is_some_and(|m| m != 4) {
            return Err(bad("only triangle lists are read"));
        }
        Ok(CutSkin {
            submesh,
            corners,
            indices,
            targets: Vec::new(),
        })
    }
}

/// One skin as a primitive of material 0 (the host's own).
pub(super) fn write_skin(
    bin: &mut Bin,
    skin: &CutSkin,
    shapes: &[usize],
    packed: Option<(f32, f32)>,
) -> Value {
    let n = skin.corners.len();
    let on: Vec<u32> = skin
        .corners
        .iter()
        .flat_map(|c| {
            let [b, d] = c.shares;
            [
                c.triangle & 0xffff,
                c.triangle >> 16,
                u32::from(b),
                u32::from(d),
            ]
        })
        .collect();
    let on = bin.uints(&on, USHORT, "VEC4", n);
    let index_type = if n <= usize::from(u16::MAX) {
        USHORT
    } else {
        super::UINT
    };
    let indices = bin.uints(&skin.indices, index_type, "SCALAR", skin.indices.len());
    let targets = bin.targets(shapes, &skin.targets, n, packed);
    json!({
        "attributes": {"_SF_ON": on}, "indices": indices, "material": 0, "mode": 4,
        "extras": {"sf_host_submesh": skin.submesh}, "targets": targets
    })
}

/// A tiny version 3 head for tests: a strip on submesh 1 of a host of 12 triangles, moved by
/// `jawOpen`, and the synthetic head's eye quad as a part of its own.
pub fn synthetic_cut() -> super::HeadAsset {
    let mut a = super::synthetic();
    a.primitives.remove(0);
    a.hide = Hide::Triangles {
        ranges: vec![[1, 2, 2]],
        host_triangles: Some(12),
    };
    let on = |triangle, b, c| HostCorner {
        triangle,
        shares: [b, c],
    };
    a.cut = Some(CutHead {
        host_hash: 0xfedc_ba98_7654_3210,
        skins: vec![CutSkin {
            submesh: 1,
            corners: vec![
                on(2, 0, 0),
                on(2, SHARE_ONE, 0),
                on(2, SHARE_ONE / 2, SHARE_ONE / 2),
                on(70_003, SHARE_ONE / 3, SHARE_ONE / 4),
            ],
            indices: vec![0, 1, 2, 0, 2, 3],
            targets: vec![HeadTarget {
                shape: super::shape_index("jawOpen").unwrap_or(0),
                deltas: vec![super::TargetDelta {
                    vertex: 2,
                    position: [0.0, -0.02, 0.0],
                    normal: [0.0, 0.1, 0.0],
                }],
            }],
        }],
    });
    a
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::super::{chunks, read_glb, write_glb, write_glb_packed};
    use super::*;

    /// The packed file with its JSON changed by `f`.
    fn edit(f: impl Fn(&mut Value)) -> Vec<u8> {
        let bytes = write_glb_packed(&synthetic_cut()).unwrap();
        let (mut root, bin) = chunks(&bytes).unwrap();
        f(&mut root);
        sf_assets::gltf::encode_container(&serde_json::to_vec(&root).unwrap(), bin)
    }

    #[test]
    fn a_cut_head_reads_back_with_every_place() {
        let a = synthetic_cut();
        let bytes = write_glb_packed(&a).unwrap();
        assert_eq!(bytes, write_glb(&a).unwrap(), "a cut head is always packed");
        let b = read_glb(&bytes).unwrap();
        let (x, y) = (a.cut.unwrap(), b.cut.unwrap());
        assert_eq!(x.host_hash, y.host_hash);
        assert_eq!(x.skins.len(), y.skins.len());
        let (s, t) = (&x.skins[0], &y.skins[0]);
        assert_eq!((s.submesh, &s.indices), (t.submesh, &t.indices));
        assert_eq!(s.corners, t.corners, "also past 65535 triangles");
        assert_eq!(s.targets.len(), t.targets.len());
        let (d, e) = (s.targets[0].deltas[0], t.targets[0].deltas[0]);
        assert_eq!(d.vertex, e.vertex);
        assert!((d.position[1] - e.position[1]).abs() < 1e-6);
        assert_eq!(b.hide, a.hide);
        assert_eq!(b.primitives.len(), 1);
        assert_eq!(b.primitives[0].positions, a.primitives[0].positions);
    }

    #[test]
    fn damaged_cut_heads_are_refused() {
        assert!(read_glb(&edit(|_| ())).is_ok());
        let head = |r: &mut Value, k: &str, v: Value| r["asset"]["extras"]["sf_face_head"][k] = v;
        let prim = |r: &mut Value, k: &str, v: Value| r["meshes"][0]["primitives"][0][k] = v;
        for (what, bytes) in [
            ("a later version", edit(|r| head(r, "version", json!(4)))),
            ("no hash", edit(|r| head(r, "host_hash", json!(12)))),
            (
                "no triangle count",
                edit(|r| head(r, "hide", json!({"triangles": [[1, 2, 2]]}))),
            ),
            (
                "hidden by weight",
                edit(|r| head(r, "hide", json!({"head_weight_min": 0.5}))),
            ),
            ("no places", edit(|r| prim(r, "attributes", json!({})))),
            ("no indices", edit(|r| prim(r, "indices", json!(999)))),
            (
                "a submesh past u32",
                edit(|r| prim(r, "extras", json!({"sf_host_submesh": u64::MAX}))),
            ),
            (
                "no skin",
                edit(|r| {
                    r["meshes"][0]["primitives"]
                        .as_array_mut()
                        .unwrap()
                        .remove(0);
                }),
            ),
            (
                "one submesh twice",
                edit(|r| {
                    let p = r["meshes"][0]["primitives"].as_array_mut().unwrap();
                    let first = p[0].clone();
                    p.insert(0, first);
                }),
            ),
        ] {
            assert!(read_glb(&bytes).is_err(), "{what}");
        }
        let mut a = synthetic_cut();
        let skin = &mut a.cut.as_mut().unwrap().skins[0];
        skin.corners[0].shares = [SHARE_ONE, 1];
        assert!(
            read_glb(&write_glb(&a).unwrap()).is_err(),
            "off its triangle"
        );
        let mut a = synthetic_cut();
        a.cut.as_mut().unwrap().skins[0].indices[1] = 4;
        assert!(
            read_glb(&write_glb(&a).unwrap()).is_err(),
            "past the corners"
        );
    }

    #[test]
    fn every_truncation_of_a_cut_head_is_refused_without_a_panic() {
        let bytes = write_glb(&synthetic_cut()).unwrap();
        for at in (0..bytes.len()).step_by(5) {
            assert!(read_glb(&bytes[..at]).is_err(), "cut at {at}");
        }
    }
}
