//! 文本文件编码探测与转换：UTF-8 优先，兼容 UTF-16（带 BOM）和 GBK/GB18030 等中文常见编码。

use encoding_rs::{Encoding, GB18030, UTF_8, UTF_16BE, UTF_16LE};

use crate::{Error, Result};

#[derive(Debug)]
pub struct Decoded {
    pub content: String,
    pub encoding: &'static Encoding,
    pub has_bom: bool,
}

/// 把原始字节解码为字符串。无法当作文本时返回 `Error::Other`。
pub fn decode(bytes: &[u8]) -> Result<Decoded> {
    // 1. 带 BOM 的文件：UTF-8 / UTF-16LE / UTF-16BE
    if let Some((encoding, bom_len)) = Encoding::for_bom(bytes) {
        let (cow, had_errors) = encoding.decode_without_bom_handling(&bytes[bom_len..]);
        if had_errors {
            return Err(Error::Other("文件带有 BOM，但内容不是合法文本".into()));
        }
        return Ok(Decoded {
            content: cow.into_owned(),
            encoding,
            has_bom: true,
        });
    }

    // 2. 合法 UTF-8（绝大多数情况）
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Ok(Decoded {
            content: text.to_string(),
            encoding: UTF_8,
            has_bom: false,
        });
    }

    // 3. 含 NUL 字节且不是 UTF-16（UTF-16 已在 BOM 分支处理）视为二进制
    if bytes.contains(&0) {
        return Err(Error::Other(
            "这看起来是二进制文件，无法作为文本打开".into(),
        ));
    }

    // 4. 编码探测：GBK / Big5 / Shift_JIS / EUC-KR 等
    let mut detector = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
    detector.feed(bytes, true);
    // UTF-8 已在上一步排除；探测结果若仍是 UTF-8，按中文最常见的 GB18030 处理
    let guessed = detector.guess(None, chardetng::Utf8Detection::Deny);
    let encoding = if guessed == UTF_8 { GB18030 } else { guessed };

    let (cow, had_errors) = encoding.decode_without_bom_handling(bytes);
    if had_errors {
        // GB18030 覆盖全部字节序列，作为兜底总能产出字符串（极少数非法字节显示为替换符）
        let (cow, _) = GB18030.decode_without_bom_handling(bytes);
        return Ok(Decoded {
            content: cow.into_owned(),
            encoding: GB18030,
            has_bom: false,
        });
    }
    Ok(Decoded {
        content: cow.into_owned(),
        encoding,
        has_bom: false,
    })
}

/// 按原文件编码把字符串写回字节，保留 BOM。
pub fn encode(content: &str, encoding_label: &str, has_bom: bool) -> Vec<u8> {
    let encoding = Encoding::for_label(encoding_label.as_bytes()).unwrap_or(UTF_8);
    if encoding == UTF_8 {
        let mut out = Vec::with_capacity(content.len() + 3);
        if has_bom {
            out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
        }
        out.extend_from_slice(content.as_bytes());
        return out;
    }

    // encoding_rs 的 encode() 面向 Web 表单，UTF-16 会退化成 UTF-8 输出，这里手动编码
    if encoding == UTF_16LE || encoding == UTF_16BE {
        let mut out = Vec::with_capacity(content.len() * 2 + 2);
        if has_bom {
            out.extend_from_slice(if encoding == UTF_16LE {
                &[0xFF, 0xFE]
            } else {
                &[0xFE, 0xFF]
            });
        }
        for unit in content.encode_utf16() {
            let pair = if encoding == UTF_16LE {
                unit.to_le_bytes()
            } else {
                unit.to_be_bytes()
            };
            out.extend_from_slice(&pair);
        }
        return out;
    }

    let (bytes, _, _) = encoding.encode(content);
    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(&bytes);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_utf8() {
        let d = decode("你好，世界".as_bytes()).unwrap();
        assert_eq!(d.content, "你好，世界");
        assert_eq!(d.encoding, UTF_8);
        assert!(!d.has_bom);
    }

    #[test]
    fn decodes_utf8_with_bom() {
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice("标题".as_bytes());
        let d = decode(&bytes).unwrap();
        assert_eq!(d.content, "标题");
        assert!(d.has_bom);
        // 写回时保留 BOM
        assert_eq!(encode(&d.content, d.encoding.name(), d.has_bom), bytes);
    }

    #[test]
    fn decodes_gbk_and_roundtrips() {
        // "中文笔记" 的 GBK 编码
        let gbk = vec![0xD6, 0xD0, 0xCE, 0xC4, 0xB1, 0xCA, 0xBC, 0xC7];
        let d = decode(&gbk).unwrap();
        assert_eq!(d.content, "中文笔记");
        assert_ne!(d.encoding, UTF_8);
        let encoded = encode(&d.content, d.encoding.name(), d.has_bom);
        assert_eq!(encoded, gbk, "按探测到的编码写回应得到原始字节");
    }

    #[test]
    fn decodes_utf16le_with_bom() {
        let mut bytes = vec![0xFF, 0xFE];
        for unit in "笔记".encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        let d = decode(&bytes).unwrap();
        assert_eq!(d.content, "笔记");
        assert_eq!(d.encoding, UTF_16LE);
        assert_eq!(encode(&d.content, d.encoding.name(), d.has_bom), bytes);
    }

    #[test]
    fn rejects_binary() {
        let err = decode(&[0x89, 0x50, 0x4E, 0x47, 0x00, 0x1A, 0x0A]).unwrap_err();
        assert!(err.to_string().contains("二进制"));
    }
}
