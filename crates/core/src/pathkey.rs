//! 路径键与文件名展示解码。
//!
//! 前端通过 JSON/IPC 传递路径，而 JSON 字符串必须是合法 UTF-8；但磁盘上的文件名可以是任意字节
//! （例如从 Windows 拷贝/解压来的 GBK 目录名）。这里把路径的**操作系统原生字节**用 base64url
//! 编码成“路径键”，保证前端原样回传即可无损还原；展示时再尝试按 UTF-8 → GB18030 解码。

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use crate::{Error, Result};

/// 把路径编码成可安全穿过 JSON 的字符串键（base64url，无填充）。
pub fn encode(path: &Path) -> String {
    URL_SAFE_NO_PAD.encode(os_to_bytes(path.as_os_str()))
}

/// 解码路径键。解码结果仍需经过 `Workspace::resolve` 的沙箱校验才能使用。
pub fn decode(key: &str) -> Result<PathBuf> {
    let bytes = URL_SAFE_NO_PAD
        .decode(key)
        .map_err(|_| Error::PathEscape(format!("非法路径键: {key}")))?;
    Ok(PathBuf::from(os_from_bytes(bytes)))
}

/// 把文件名的原始字节解码成可展示文本：UTF-8 优先，其次 GB18030（兼容 GBK/GB2312），最后替换非法字节。
///
/// 对合法 UTF-8 但明显是“二次编码”产生的乱码名（例如 GBK 字节被当成 Latin-1/CP1252 解读），
/// 会尝试还原成中文用于展示；路径键始终使用原始字节，不受展示修复影响。
pub fn display_name(name: &OsStr) -> String {
    match name.to_str() {
        Some(s) => repair_mojibake(s).unwrap_or_else(|| s.to_string()),
        None => decode_display_bytes(&os_to_bytes(name)),
    }
}

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x3000..=0x303F | 0xFF00..=0xFFEF | 0x20000..=0x2A6DF
    )
}

/// 尝试修复“UTF-8/GBK 字节被错误按单字节编码解读”的乱码名称。只用于展示。
fn repair_mojibake(s: &str) -> Option<String> {
    // 已经包含中日韩字符，视为正常名称
    if s.chars().any(is_cjk) {
        return None;
    }
    // CP1252 能编码说明字符都落在单字节范围内，才可能是二次编码乱码
    let (bytes, _, had_errors) = encoding_rs::WINDOWS_1252.encode(s);
    if had_errors {
        return None;
    }
    // 情况一：UTF-8 字节被当成 Latin-1/CP1252（如 "ä¸­æ–‡"）
    if let Ok(fixed) = std::str::from_utf8(&bytes) {
        if fixed != s && fixed.chars().any(is_cjk) {
            return Some(fixed.to_string());
        }
    }
    // 情况二：GBK 字节被当成 Latin-1/CP1252（如 "ÖÐÎÄ"）
    let (cow, had_errors) = encoding_rs::GB18030.decode_without_bom_handling(&bytes);
    if !had_errors && cow != s && cow.chars().any(is_cjk) {
        return Some(cow.into_owned());
    }
    None
}

fn decode_display_bytes(bytes: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    let (cow, had_errors) = encoding_rs::GB18030.decode_without_bom_handling(bytes);
    if !had_errors {
        return cow.into_owned();
    }
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(unix)]
fn os_to_bytes(s: &OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    s.as_bytes().to_vec()
}

#[cfg(unix)]
fn os_from_bytes(bytes: Vec<u8>) -> OsString {
    use std::os::unix::ffi::OsStringExt;
    OsString::from_vec(bytes)
}

#[cfg(windows)]
fn os_to_bytes(s: &OsStr) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;
    s.encode_wide().flat_map(u16::to_le_bytes).collect()
}

#[cfg(windows)]
fn os_from_bytes(bytes: Vec<u8>) -> OsString {
    use std::os::windows::ffi::OsStringExt;
    let wide: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    OsString::from_wide(&wide)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_plain_paths() {
        let path = Path::new("notes/中文 目录/a.md");
        let key = encode(path);
        assert!(!key.contains('/'), "路径键里不应含路径分隔符: {key}");
        assert_eq!(decode(&key).unwrap(), path);
        assert_eq!(decode(&encode(Path::new(""))).unwrap(), Path::new(""));
    }

    #[test]
    fn rejects_corrupted_key() {
        assert!(matches!(
            decode("not a valid key!!"),
            Err(Error::PathEscape(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn roundtrips_non_utf8_bytes_losslessly() {
        use std::os::unix::ffi::OsStringExt;
        // GBK 编码的 "中文"
        let raw = OsString::from_vec(vec![0xD6, 0xD0, 0xCE, 0xC4]);
        let path = PathBuf::from(&raw);
        let key = encode(&path);
        let decoded = decode(&key).unwrap();
        assert_eq!(
            decoded.as_os_str(),
            raw.as_os_str(),
            "路径键必须无损保留原始字节"
        );
        assert_eq!(display_name(&raw), "中文");
    }

    #[cfg(unix)]
    #[test]
    fn display_name_keeps_utf8_and_replaces_invalid() {
        assert_eq!(display_name(OsStr::new("笔记.md")), "笔记.md");
        use std::os::unix::ffi::OsStringExt;
        let garbage = OsString::from_vec(vec![0xFF, 0xFE, 0xFF]);
        // 无效字节序列退回 lossy，不 panic
        assert!(display_name(&garbage).contains('\u{FFFD}'));
    }

    #[test]
    fn repairs_double_encoded_mojibake_names() {
        // UTF-8 字节被当成 Windows-1252 解读产生的乱码名
        let (utf8_mojibake, _, _) = encoding_rs::WINDOWS_1252.decode("中文笔记".as_bytes());
        assert_ne!(utf8_mojibake.as_ref(), "中文笔记");
        assert_eq!(display_name(OsStr::new(utf8_mojibake.as_ref())), "中文笔记");

        // GBK 字节被当成 Windows-1252 解读产生的乱码名
        let gbk = vec![0xD6, 0xD0, 0xCE, 0xC4];
        let (gbk_mojibake, _, _) = encoding_rs::WINDOWS_1252.decode(&gbk);
        assert_eq!(display_name(OsStr::new(gbk_mojibake.as_ref())), "中文");

        // 正常的外文名称不受影响
        assert_eq!(display_name(OsStr::new("café")), "café");
        assert_eq!(display_name(OsStr::new("Résumé.pdf")), "Résumé.pdf");
        assert_eq!(display_name(OsStr::new("plain-name")), "plain-name");
    }
}
