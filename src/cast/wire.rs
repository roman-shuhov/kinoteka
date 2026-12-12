//! The envelope a Chromecast's messages travel in (Cast V2).
//!
//! Each message is a small protobuf record, sent after its length as four
//! bytes, most significant first. The record names who sends, who should get
//! it, and a namespace that says what the text inside is about; the text is
//! JSON. Only this one record is ever needed, so it is written and read by
//! hand here rather than through a protobuf library.

/// Longer than any message a television sends; a length above this is a broken stream.
pub const MAX_LEN: usize = 1 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub source: String,
    pub destination: String,
    pub namespace: String,
    pub payload: String,
}

fn varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8 & 0x7f) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn text(out: &mut Vec<u8>, field: u8, s: &str) {
    out.push((field << 3) | 2);
    varint(out, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
}

/// The message as it goes on the wire, its length first.
pub fn encode(m: &Message) -> Vec<u8> {
    let mut body = Vec::with_capacity(m.payload.len() + m.namespace.len() + 64);
    body.extend_from_slice(&[0x08, 0x00]); // protocol_version = CASTV2_1_0
    text(&mut body, 2, &m.source);
    text(&mut body, 3, &m.destination);
    text(&mut body, 4, &m.namespace);
    body.extend_from_slice(&[0x28, 0x00]); // payload_type = STRING
    text(&mut body, 6, &m.payload);
    let mut out = Vec::with_capacity(body.len() + 4);
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
    out
}

fn read_varint(b: &[u8], at: &mut usize) -> Option<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *b.get(*at)?;
        *at += 1;
        v |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

/// Reads one record (without its length). Fields this server has no use for
/// are skipped; a record that does not parse gives `None`.
pub fn decode(b: &[u8]) -> Option<Message> {
    let mut m = Message { source: String::new(), destination: String::new(), namespace: String::new(), payload: String::new() };
    let mut at = 0;
    while at < b.len() {
        let tag = read_varint(b, &mut at)?;
        match tag & 7 {
            0 => {
                read_varint(b, &mut at)?;
            }
            1 => at = at.checked_add(8)?,
            5 => at = at.checked_add(4)?,
            2 => {
                let len = usize::try_from(read_varint(b, &mut at)?).ok()?;
                let end = at.checked_add(len)?;
                let bytes = b.get(at..end)?;
                at = end;
                let value = || String::from_utf8_lossy(bytes).into_owned();
                match tag >> 3 {
                    2 => m.source = value(),
                    3 => m.destination = value(),
                    4 => m.namespace = value(),
                    6 => m.payload = value(),
                    _ => {}
                }
            }
            _ => return None,
        }
        if at > b.len() {
            return None;
        }
    }
    Some(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_survives_the_wire() {
        let m = Message {
            source: "sender-0".into(),
            destination: "receiver-0".into(),
            namespace: "urn:x-cast:com.google.cast.tp.connection".into(),
            payload: r#"{"type":"CONNECT"}"#.into(),
        };
        let wire = encode(&m);
        assert_eq!(u32::from_be_bytes(wire[..4].try_into().unwrap()) as usize, wire.len() - 4);
        assert_eq!(decode(&wire[4..]), Some(m.clone()));
        // The bytes are what every other Cast sender writes for the same message.
        assert_eq!(&wire[4..18], b"\x08\x00\x12\x08sender-0\x1a\x0a");
        // A long payload needs a length of more than one byte.
        let long = Message { payload: "x".repeat(70_000), ..m };
        assert_eq!(decode(&encode(&long)[4..]), Some(long));
    }

    #[test]
    fn what_is_not_a_message_is_refused_and_unknown_fields_are_skipped() {
        assert_eq!(decode(b"\x12\x05ab"), None); // says five bytes, has two
        assert_eq!(decode(b"\x13"), None); // a wire type that does not exist here
        assert_eq!(decode(&[0x80; 12]), None); // a number that never ends
                                               // payload_binary (field 7), a fixed 32-bit and a fixed 64-bit field, then the namespace.
        let m = decode(b"\x3a\x02\x01\x02\x4d\x00\x00\x00\x00\x51\x00\x00\x00\x00\x00\x00\x00\x00\x22\x02ns").unwrap();
        assert_eq!(m.namespace, "ns");
    }
}
