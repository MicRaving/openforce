// SPDX-License-Identifier: GPL-3.0-or-later
// The exe's resources, shared by every app's `build.rs`
// (`#[path = ".../embed_icon.rs"] mod embed_icon;`).
//
// The `.ico` and the VERSIONINFO are turned into a compiled resource file (`.res`) here, and the
// MSVC linker takes it as an input (`link.exe` accepts `.res` files directly), so no resource
// compiler and no extra crate are needed. The `.res` holds one `RT_ICON` per image of the `.ico`,
// the `RT_GROUP_ICON` (id 1) that lists them - the group with the lowest id is the icon Explorer
// and the taskbar show - and one `RT_VERSION` (id 1): Explorer's Details tab reads the product
// name and the version from it instead of from the file name. Off Windows, or with another
// linker, nothing is done.

use std::path::{Path, PathBuf};

/// `RT_ICON`.
const RT_ICON: u16 = 3;
/// `RT_GROUP_ICON`.
const RT_GROUP_ICON: u16 = 14;
/// `RT_VERSION` (`VS_VERSIONINFO`).
const RT_VERSION: u16 = 16;
/// `MOVEABLE | DISCARDABLE`, the flags a resource compiler gives icon images.
const ICON_FLAGS: u16 = 0x1010;
/// `MOVEABLE | PURE | DISCARDABLE`, the flags of the icon group.
const GROUP_FLAGS: u16 = 0x1030;
/// `MOVEABLE | PURE`, the flags of a version block.
const VERSION_FLAGS: u16 = 0x0030;
/// English (United States), the language a resource compiler writes by default.
const LANGUAGE: u16 = 0x0409;
/// The code page the strings are in: Unicode (1200), written into the string table's key.
const CODEPAGE: u16 = 0x04B0;
/// `VS_FFI_SIGNATURE`: the first dword of `VS_FIXEDFILEINFO`.
const VS_SIGNATURE: u32 = 0xFEEF_04BD;
/// `VS_FFI_STRUCVERSION`: `VS_FIXEDFILEINFO` version 1.0.
const VS_STRUC_VERSION: u32 = 0x0001_0000;
/// `VS_FFI_FILEFLAGSMASK`.
const VS_FILE_FLAGS_MASK: u32 = 0x3F;
/// `VOS_NT_WINDOWS32`.
const VS_FILE_OS: u32 = 0x0004_0004;
/// `VFT_APP`.
const VS_FILE_TYPE: u32 = 1;
/// The bytes of `VS_FIXEDFILEINFO`.
const VS_FIXED_FILE_INFO_BYTES: u32 = 52;

fn le16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn le32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

/// Pad to a DWORD boundary, the alignment every version block's members start on.
fn pad4(out: &mut Vec<u8>) {
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

/// A NUL-terminated UTF-16 string (the form every version block's key and text value takes).
fn utf16z(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for unit in text.encode_utf16() {
        le16(&mut out, unit);
    }
    le16(&mut out, 0);
    out
}

/// One resource with an ordinal type and an ordinal name, padded to a DWORD.
fn resource(out: &mut Vec<u8>, kind: u16, id: u16, flags: u16, data: &[u8]) {
    le32(out, data.len() as u32);
    le32(out, 32); // the header's size: two ordinals keep it fixed
    le16(out, 0xFFFF);
    le16(out, kind);
    le16(out, 0xFFFF);
    le16(out, id);
    le32(out, 0); // data version
    le16(out, flags);
    le16(out, LANGUAGE);
    le32(out, 0); // version
    le32(out, 0); // characteristics
    out.extend_from_slice(data);
    pad4(out);
}

/// The `.res` bytes of an `.ico` file, or the reason it cannot be read.
pub fn res_from_ico(ico: &[u8]) -> Result<Vec<u8>, String> {
    let word = |at: usize| -> Result<u16, String> {
        ico.get(at..at + 2)
            .and_then(|b| b.try_into().ok())
            .map(u16::from_le_bytes)
            .ok_or_else(|| format!("the icon ends at byte {at}"))
    };
    let dword = |at: usize| -> Result<u32, String> {
        ico.get(at..at + 4)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_le_bytes)
            .ok_or_else(|| format!("the icon ends at byte {at}"))
    };
    if word(0)? != 0 || word(2)? != 1 {
        return Err("not an .ico file".to_string());
    }
    let count = word(4)?;
    let mut out = Vec::new();
    // The empty resource every `.res` file starts with.
    resource(&mut out, 0, 0, 0, &[]);
    let mut group = Vec::new();
    le16(&mut group, 0);
    le16(&mut group, 1);
    le16(&mut group, count);
    for index in 0..count {
        let entry = 6 + 16 * usize::from(index);
        let head = ico
            .get(entry..entry + 8)
            .ok_or_else(|| "a truncated icon directory".to_string())?;
        let size = dword(entry + 8)?;
        let offset = dword(entry + 12)? as usize;
        let image = ico
            .get(offset..offset + size as usize)
            .ok_or_else(|| format!("icon image {index} runs past the file"))?;
        let id = index + 1;
        resource(&mut out, RT_ICON, id, ICON_FLAGS, image);
        // The group entry: the directory entry with the resource id in place of the offset.
        group.extend_from_slice(head);
        le32(&mut group, size);
        le16(&mut group, id);
    }
    resource(&mut out, RT_GROUP_ICON, 1, GROUP_FLAGS, &group);
    Ok(out)
}

/// What an exe's VERSIONINFO says: Explorer's Details tab, the task manager and every version
/// query read these strings (`SETUP-01-18-7`).
#[derive(Clone, Copy, Debug)]
pub struct ExeInfo<'a> {
    /// The product the exe belongs to (`ProductName`): `OpenForce`, `OpenForce Editor`.
    pub product: &'a str,
    /// What the exe is (`FileDescription`).
    pub description: &'a str,
    /// The file name the exe ships as (`OriginalFilename`), `openforce-setup.exe` and so on.
    pub original: &'a str,
    /// The package's version (`0.2.0`), as `FileVersion` and `ProductVersion`.
    pub version: &'a str,
}

/// A version string (`0.2.0`, `v1.2.3.4`, `0.2.0-beta`) as the four 16-bit numbers
/// `VS_FIXEDFILEINFO` holds; a part the string omits is 0, and a string without numbers is an
/// error (a build that cannot say its version must not pass silently).
pub fn version_quad(version: &str) -> Result<[u16; 4], String> {
    let text = version.trim().trim_start_matches(['v', 'V']);
    let core = text.split(['-', '+']).next().unwrap_or(text);
    let mut quad = [0u16; 4];
    let mut any = false;
    for (index, part) in core.split('.').enumerate() {
        let value = part
            .parse::<u16>()
            .map_err(|_| format!("{version} is not a version"))?;
        let Some(slot) = quad.get_mut(index) else {
            return Err(format!("{version} has more than four version parts"));
        };
        *slot = value;
        any = true;
    }
    if any {
        Ok(quad)
    } else {
        Err(format!("{version} is not a version"))
    }
}

/// One version block: its header (length, value length, type), the UTF-16 key, the optional value
/// and the children. Every field of a block starts on a DWORD boundary of the **block**, whose
/// 6-byte header is part of that count (the resource compiler writes it the same way, so
/// `VS_FIXEDFILEINFO` starts at 40 and `StringFileInfo` right after it). `value_len` is the text's
/// length in units (NUL included) for a text block and the value's length in bytes for a binary
/// one.
fn version_block(
    key: &str,
    kind: u16,
    value: &[u8],
    value_len: u16,
    children: &[Vec<u8>],
) -> Vec<u8> {
    /// The block header: `wLength`, `wValueLength` and `wType`.
    const HEADER: usize = 6;
    let mut body = utf16z(key);
    let align = |body: &mut Vec<u8>| {
        while !(HEADER + body.len()).is_multiple_of(4) {
            body.push(0);
        }
    };
    align(&mut body);
    body.extend_from_slice(value);
    if !value.is_empty() {
        align(&mut body);
    }
    for (index, child) in children.iter().enumerate() {
        body.extend_from_slice(child);
        // The last child's own length already ends the block; only the gaps need the padding.
        if index + 1 < children.len() {
            align(&mut body);
        }
    }
    let mut out = Vec::new();
    le16(&mut out, (HEADER + body.len()) as u16);
    le16(&mut out, value_len);
    le16(&mut out, kind);
    out.extend(body);
    out
}

/// One `String` of the string table: a text value, its length in UTF-16 units including the NUL.
fn string_block(key: &str, value: &str) -> Vec<u8> {
    let text = utf16z(value);
    let units = text.len() / 2;
    version_block(key, 1, &text, units as u16, &[])
}

/// The `RT_VERSION` payload (`VS_VERSIONINFO`) for an exe.
pub fn version_data(info: &ExeInfo) -> Result<Vec<u8>, String> {
    let quad = version_quad(info.version)?;
    let file_ms = (u32::from(quad[0]) << 16) | u32::from(quad[1]);
    let file_ls = (u32::from(quad[2]) << 16) | u32::from(quad[3]);
    let mut fixed = Vec::new();
    le32(&mut fixed, VS_SIGNATURE);
    le32(&mut fixed, VS_STRUC_VERSION);
    le32(&mut fixed, file_ms);
    le32(&mut fixed, file_ls);
    le32(&mut fixed, file_ms);
    le32(&mut fixed, file_ls);
    le32(&mut fixed, VS_FILE_FLAGS_MASK);
    le32(&mut fixed, 0);
    le32(&mut fixed, VS_FILE_OS);
    le32(&mut fixed, VS_FILE_TYPE);
    le32(&mut fixed, 0);
    le32(&mut fixed, 0);
    le32(&mut fixed, 0);

    let internal = info.original.trim_end_matches(".exe");
    let strings = [
        ("FileDescription", info.description),
        ("FileVersion", info.version),
        ("InternalName", internal),
        ("OriginalFilename", info.original),
        ("ProductName", info.product),
        ("ProductVersion", info.version),
    ];
    let members: Vec<Vec<u8>> = strings
        .iter()
        .map(|(key, value)| string_block(key, value))
        .collect();
    let table_key = format!("{LANGUAGE:04X}{CODEPAGE:04X}");
    let table = version_block(&table_key, 1, &[], 0, &members);
    let string_file_info = version_block("StringFileInfo", 1, &[], 0, &[table]);

    let mut translation = Vec::new();
    le32(
        &mut translation,
        (u32::from(CODEPAGE) << 16) | u32::from(LANGUAGE),
    );
    let var = version_block("Translation", 0, &translation, 4, &[]);
    let var_file_info = version_block("VarFileInfo", 1, &[], 0, &[var]);

    Ok(version_block(
        "VS_VERSION_INFO",
        0,
        &fixed,
        VS_FIXED_FILE_INFO_BYTES as u16,
        &[string_file_info, var_file_info],
    ))
}

/// The `.res` bytes of an exe: its icon (all images and the group) and its VERSIONINFO.
pub fn exe_res(ico: &[u8], info: &ExeInfo) -> Result<Vec<u8>, String> {
    let mut out = res_from_ico(ico)?;
    let version = version_data(info)?;
    resource(&mut out, RT_VERSION, 1, VERSION_FLAGS, &version);
    Ok(out)
}

/// Embed `assets/icon/openforce.ico` and `info`'s VERSIONINFO (relative to the workspace root
/// `root`) in this package's binaries. A build that cannot embed them says so as a warning and
/// goes on without them.
pub fn embed_exe(root: &Path, info: &ExeInfo) {
    let ico_path = root.join("assets").join("icon").join("openforce.ico");
    println!("cargo:rerun-if-changed={}", ico_path.display());
    let windows = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows");
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "msvc");
    if !(windows && msvc) {
        return;
    }
    let Some(out_dir) = std::env::var_os("OUT_DIR").map(PathBuf::from) else {
        return;
    };
    let res = std::fs::read(&ico_path)
        .map_err(|e| format!("{}: {e}", ico_path.display()))
        .and_then(|ico| exe_res(&ico, info));
    match res {
        Ok(bytes) => {
            let res_path = out_dir.join("openforce-exe.res");
            if let Err(e) = std::fs::write(&res_path, bytes) {
                println!("cargo:warning=the exe resources were not embedded: {e}");
                return;
            }
            println!("cargo:rustc-link-arg-bins={}", res_path.display());
        }
        Err(e) => println!("cargo:warning=the exe resources were not embedded: {e}"),
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    fn info() -> ExeInfo<'static> {
        ExeInfo {
            product: "OpenForce",
            description: "OpenForce Setup and Launcher",
            original: "openforce-setup.exe",
            version: "0.2.0",
        }
    }

    /// A minimal `.ico` with the given (size, image) entries.
    fn ico_bytes(images: &[&[u8]]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend([0u8, 0, 1, 0]);
        le16(&mut out, images.len() as u16);
        let mut offset = 6 + 16 * images.len();
        for image in images {
            out.extend([16u8, 16, 0, 0]);
            le16(&mut out, 1);
            le16(&mut out, 32);
            le32(&mut out, image.len() as u32);
            le32(&mut out, offset as u32);
            offset += image.len();
        }
        for image in images {
            out.extend_from_slice(image);
        }
        out
    }

    /// Every record of a `.res` file: (type, id, data).
    fn read_res(res: &[u8]) -> Vec<(u16, u16, Vec<u8>)> {
        let mut out = Vec::new();
        let mut at = 0usize;
        while at + 40 <= res.len() {
            let size =
                u32::from_le_bytes(res.get(at..at + 4).unwrap().try_into().unwrap()) as usize;
            let header =
                u32::from_le_bytes(res.get(at + 4..at + 8).unwrap().try_into().unwrap()) as usize;
            // `HeaderSize` counts from the record's first byte (its two DWORDs included).
            let data = at + header;
            let kind = u16::from_le_bytes(res.get(at + 10..at + 12).unwrap().try_into().unwrap());
            let id = u16::from_le_bytes(res.get(at + 14..at + 16).unwrap().try_into().unwrap());
            out.push((kind, id, res.get(data..data + size).unwrap_or(&[]).to_vec()));
            at = data + size;
            at += (4 - at % 4) % 4;
        }
        out
    }

    /// The UTF-16 units of a block, in order (every key and text value).
    fn units(data: &[u8]) -> Vec<u16> {
        data.as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect()
    }

    fn has_text(data: &[u8], text: &str) -> bool {
        let wanted: Vec<u16> = text.encode_utf16().collect();
        units(data)
            .windows(wanted.len())
            .any(|window| window == wanted.as_slice())
    }

    #[test]
    fn the_version_quad_is_the_packages_numbers() {
        assert_eq!(version_quad("0.2.0").unwrap(), [0, 2, 0, 0]);
        assert_eq!(version_quad("1.2.3.4").unwrap(), [1, 2, 3, 4]);
        assert_eq!(version_quad("v2").unwrap(), [2, 0, 0, 0]);
        assert_eq!(version_quad("0.2.0-beta.1").unwrap(), [0, 2, 0, 0]);
        assert!(version_quad("nightly").is_err());
        assert!(version_quad("1.2.3.4.5").is_err());
    }

    /// SETUP-01-18-7: the exe's details are its own - the product name, the description and the
    /// file name a player sees in Explorer - and the numbers are the package's.
    #[test]
    fn the_version_block_names_the_programme_and_its_numbers() {
        let data = version_data(&info()).unwrap();
        assert_eq!(
            u16::from_le_bytes([data[0], data[1]]) as usize,
            data.len(),
            "the block's length is the whole payload"
        );
        // The header is three words (wLength, wValueLength, wType); the key follows it.
        let key: Vec<u16> = "VS_VERSION_INFO".encode_utf16().collect();
        assert_eq!(
            units(&data)[3..3 + key.len()],
            key[..],
            "the key sits after the block's header"
        );
        for text in [
            "VS_VERSION_INFO",
            "StringFileInfo",
            "040904B0",
            "VarFileInfo",
            "Translation",
            "FileDescription",
            "OpenForce Setup and Launcher",
            "FileVersion",
            "0.2.0",
            "InternalName",
            "openforce-setup",
            "OriginalFilename",
            "openforce-setup.exe",
            "ProductName",
            "OpenForce",
            "ProductVersion",
        ] {
            assert!(has_text(&data, text), "{text} is in the block");
        }
        // VS_FIXEDFILEINFO: the signature, then 0.2.0.0 as the file and product version.
        let at = data
            .windows(4)
            .position(|w| w == VS_SIGNATURE.to_le_bytes())
            .expect("the fixed info's signature");
        assert_eq!(
            at, 40,
            "the fixed info starts on the block's DWORD boundary"
        );
        // The first child follows the fixed info; a block's fields are aligned to its own start.
        let needle: Vec<u16> = "StringFileInfo".encode_utf16().collect();
        let child = units(&data)
            .windows(needle.len())
            .position(|window| window == needle.as_slice())
            .expect("the first child");
        let child_at = child * 2 - 6;
        assert_eq!(
            child_at, 92,
            "StringFileInfo starts right after the fixed info"
        );
        assert_eq!(child_at % 4, 0);
        let dword = |offset: usize| {
            u32::from_le_bytes(
                data.get(at + offset..at + offset + 4)
                    .unwrap()
                    .try_into()
                    .unwrap(),
            )
        };
        assert_eq!(dword(0), VS_SIGNATURE);
        assert_eq!(dword(4), VS_STRUC_VERSION);
        assert_eq!(dword(8), 0x0000_0002, "file version 0.2");
        assert_eq!(dword(12), 0x0000_0000, "file build 0");
        assert_eq!(dword(16), 0x0000_0002, "product version 0.2");
        assert_eq!(dword(24), VS_FILE_FLAGS_MASK);
        assert_eq!(dword(32), VS_FILE_OS);
        assert_eq!(dword(36), VS_FILE_TYPE);
    }

    /// The `.res` the linker takes: the icon group and one version resource, each with its own
    /// id, so Explorer shows the icon and the details together.
    #[test]
    fn the_res_holds_the_icon_and_the_version_resource() {
        let ico = ico_bytes(&[&[0xAA; 16], &[0xBB; 40]]);
        let res = exe_res(&ico, &info()).unwrap();
        let records = read_res(&res);
        let kinds: Vec<u16> = records.iter().map(|(kind, _, _)| *kind).collect();
        assert_eq!(
            kinds,
            vec![0, RT_ICON, RT_ICON, RT_GROUP_ICON, RT_VERSION],
            "the empty record, both icon images, the group and the version"
        );
        assert_eq!(records[1].2, vec![0xAA; 16]);
        assert_eq!(records[2].2, vec![0xBB; 40]);
        assert_eq!(records[4].1, 1, "the version resource's id");
        assert!(has_text(&records[4].2, "ProductName"));
        assert!(has_text(&records[4].2, "Translation"));
    }
}
