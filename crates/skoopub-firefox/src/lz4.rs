//! mozLz4: the 8-byte magic, a u32 little-endian size, then one LZ4 block.

const MOZLZ4_MAGIC: &[u8; 8] = b"mozLz40\0";

pub(crate) fn mozlz4_decode(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() < 12 || &data[..8] != MOZLZ4_MAGIC {
        // Plain JSON is still accepted by Firefox, and by us.
        return Ok(data.to_vec());
    }
    lz4_block_decode(&data[12..])
}

fn lz4_block_decode(src: &[u8]) -> Result<Vec<u8>, String> {
    let mut out: Vec<u8> = Vec::with_capacity(src.len().saturating_mul(4));
    let mut at = 0;
    while at < src.len() {
        let token = src[at];
        at += 1;
        let mut literals = (token >> 4) as usize;
        if literals == 15 {
            loop {
                let byte = *src.get(at).ok_or("truncated literal length")?;
                at += 1;
                literals += byte as usize;
                if byte != 255 {
                    break;
                }
            }
        }
        if at + literals > src.len() {
            return Err("truncated literals".into());
        }
        out.extend_from_slice(&src[at..at + literals]);
        at += literals;
        if at == src.len() {
            break;
        }
        let low = *src.get(at).ok_or("truncated match offset")? as usize;
        let high = *src.get(at + 1).ok_or("truncated match offset")? as usize;
        at += 2;
        let offset = low | (high << 8);
        if offset == 0 || offset > out.len() {
            return Err(format!("match offset {offset} is out of range"));
        }
        let mut length = (token & 0x0f) as usize;
        if length == 15 {
            loop {
                let byte = *src.get(at).ok_or("truncated match length")?;
                at += 1;
                length += byte as usize;
                if byte != 255 {
                    break;
                }
            }
        }
        length += 4;
        let start = out.len() - offset;
        for step in 0..length {
            let byte = out[start + step];
            out.push(byte);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lz4_block_reads_literals_then_an_overlapping_match() {
        // token 0x20: 2 literals, match length 0 (+4) at offset 2 -> "aaaaaa"
        let block = [0x20, b'a', b'a', 0x02, 0x00];
        assert_eq!(lz4_block_decode(&block).unwrap(), b"aaaaaa");
        // token 0x50: 5 literals, end of block -> "hello"
        let block = [0x50, b'h', b'e', b'l', b'l', b'o'];
        assert_eq!(lz4_block_decode(&block).unwrap(), b"hello");
    }

    #[test]
    fn mozlz4_decodes_the_magic_header_and_passes_plain_json_through() {
        let mut data = Vec::new();
        data.extend_from_slice(MOZLZ4_MAGIC);
        data.extend_from_slice(&5u32.to_le_bytes());
        data.extend_from_slice(&[0x50, b'h', b'e', b'l', b'l', b'o']);
        assert_eq!(mozlz4_decode(&data).unwrap(), b"hello");
        assert_eq!(mozlz4_decode(br#"{"a":1}"#).unwrap(), br#"{"a":1}"#);
    }
}
