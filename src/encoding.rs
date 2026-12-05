use chardetng::EncodingDetector;

use crate::error::{ImportError, Stage};

fn malformed() -> ImportError {
    ImportError {
        stage: Stage::Coercion,
        code: "decoding.malformed",
        field: None,
        message: "file is not valid text in the detected encoding".into(),
    }
}

/// Decode raw file bytes to a String. Honors a leading BOM; otherwise detects the
/// encoding with chardetng. Rejects malformed byte sequences rather than replacing them.
pub fn decode(bytes: &[u8]) -> Result<String, ImportError> {
    // BOM sniffing: encoding_rs recognizes UTF-8/UTF-16 BOMs.
    if let Some((enc, bom_len)) = encoding_rs::Encoding::for_bom(bytes) {
        let (cow, had_errors) = enc.decode_without_bom_handling(&bytes[bom_len..]);
        if had_errors {
            return Err(malformed());
        }
        return Ok(cow.into_owned());
    }

    let mut det = EncodingDetector::new();
    det.feed(bytes, true);
    let enc = det.guess(None, true);

    let (cow, had_errors) = enc.decode_without_bom_handling(bytes);
    if had_errors {
        return Err(malformed());
    }
    Ok(cow.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_plain_utf8() {
        assert_eq!(decode(b"name,email\n").unwrap(), "name,email\n");
    }

    #[test]
    fn strips_utf8_bom() {
        let mut v = vec![0xEF, 0xBB, 0xBF];
        v.extend_from_slice(b"a");
        assert_eq!(decode(&v).unwrap(), "a");
    }

    #[test]
    fn rejects_malformed_bytes() {
        // Real Shift_JIS-encoded Japanese text (repeated, to give chardetng enough
        // signal to confidently detect Shift_JIS) followed by 0xFD, which is an
        // undefined/invalid lead byte under Shift_JIS. This reliably produces
        // had_errors == true from encoding_rs's decode, proving genuine rejection
        // of malformed bytes (rather than silently falling back to a single-byte
        // encoding like windows-1252, which maps every byte and never errors).
        let (sjis_bytes, _, _) = encoding_rs::SHIFT_JIS.encode("こんにちは世界。今日はとても良い天気です。");
        let mut bytes = sjis_bytes.into_owned();
        bytes.extend_from_slice(&bytes.clone());
        bytes.push(0xFD);

        let err = decode(&bytes).unwrap_err();
        assert_eq!(err.code, "decoding.malformed");
    }
}
