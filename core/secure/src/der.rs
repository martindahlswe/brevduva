//! Just enough DER (ASN.1) to take certificates and CMS structures apart and to build the few NCMail writes. Like
//! node-forge's `asn1`, values are kept as their exact bytes, so a signed part can be checked over what was sent.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerError(pub &'static str);

impl fmt::Display for DerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for DerError {}

pub type Result<T> = std::result::Result<T, DerError>;

pub const UNIVERSAL: u8 = 0;
pub const CONTEXT: u8 = 2;

pub const INTEGER: u32 = 2;
pub const BIT_STRING: u32 = 3;
pub const OCTET_STRING: u32 = 4;
pub const NULL: u32 = 5;
pub const OID: u32 = 6;
pub const UTF8_STRING: u32 = 12;
pub const SEQUENCE: u32 = 16;
pub const SET: u32 = 17;
pub const PRINTABLE_STRING: u32 = 19;
pub const T61_STRING: u32 = 20;
pub const IA5_STRING: u32 = 22;
pub const UTC_TIME: u32 = 23;
pub const GENERALIZED_TIME: u32 = 24;
pub const UNIVERSAL_STRING: u32 = 28;
pub const BMP_STRING: u32 = 30;

/// One element: its tag, and both its whole encoding and its contents.
#[derive(Clone, Copy)]
pub struct Node<'a> {
    pub class: u8,
    pub constructed: bool,
    pub tag: u32,
    /// The whole element (header and contents).
    pub raw: &'a [u8],
    /// The contents only.
    pub body: &'a [u8],
}

impl fmt::Debug for Node<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Node(class {}, tag {}, {} bytes)", self.class, self.tag, self.body.len())
    }
}

/// How deeply BER elements of indefinite length (and OCTET STRINGs sent in pieces) may sit inside each other.
/// Each level makes the reader call itself once more, and every call uses some stack. Without a limit, a message
/// holding tens of KB of `30 80 30 80 ...` (2 bytes per level) used up the whole stack and crashed the app.
/// Real S/MIME messages nest about 10 to 15 levels deep, so 64 leaves plenty of room.
pub const MAX_DEPTH: usize = 64;

/// The error when an element is nested deeper than [`MAX_DEPTH`].
const TOO_DEEP: DerError = DerError("ASN.1 structure is nested too deeply.");

/// The element at the start of `data`, and what follows it.
pub fn read(data: &[u8]) -> Result<(Node<'_>, &[u8])> {
    read_at(data, 0)
}

/// `read`, `depth` levels down inside other indefinite-length elements.
fn read_at(data: &[u8], depth: usize) -> Result<(Node<'_>, &[u8])> {
    // node-forge's wording, which NCMail showed in "could not be processed (…)"
    let bad = DerError("Too few bytes to read ASN.1 value.");
    let first = *data.first().ok_or(bad.clone())?;
    let class = first >> 6;
    let constructed = first & 0x20 != 0;
    let mut i = 1;
    let mut tag = u32::from(first & 0x1f);
    if tag == 0x1f {
        tag = 0;
        loop {
            let b = *data.get(i).ok_or(bad.clone())?;
            i += 1;
            tag = tag.checked_mul(128).ok_or(bad.clone())? | u32::from(b & 0x7f);
            if b & 0x80 == 0 {
                break;
            }
        }
    }
    let l = *data.get(i).ok_or(bad.clone())?;
    i += 1;
    let len = if l < 0x80 {
        usize::from(l)
    } else if l == 0x80 {
        // indefinite length (BER, as some old S/MIME clients send): contents end at two zero bytes
        let (end, _) = indefinite_end(&data[i..], depth + 1)?;
        let body = &data[i..i + end];
        return Ok((Node { class, constructed, tag, raw: &data[..i + end + 2], body }, &data[i + end + 2..]));
    } else {
        let n = usize::from(l & 0x7f);
        if n > 4 {
            return Err(bad);
        }
        let mut v = 0usize;
        for _ in 0..n {
            v = (v << 8) | usize::from(*data.get(i).ok_or(bad.clone())?);
            i += 1;
        }
        v
    };
    let end = i.checked_add(len).ok_or(bad.clone())?;
    if end > data.len() {
        return Err(bad);
    }
    Ok((Node { class, constructed, tag, raw: &data[..end], body: &data[i..end] }, &data[end..]))
}

/// Where the contents of an indefinite-length element end (the offset of its end-of-contents marker).
fn indefinite_end(data: &[u8], depth: usize) -> Result<(usize, ())> {
    if depth > MAX_DEPTH {
        return Err(TOO_DEEP);
    }
    let mut at = 0;
    loop {
        if data.get(at..at + 2) == Some(&[0, 0]) {
            return Ok((at, ()));
        }
        let (n, _) = read_at(&data[at..], depth)?;
        at += n.raw.len();
    }
}

/// The one element `data` holds (anything after it is an error).
pub fn parse(data: &[u8]) -> Result<Node<'_>> {
    let (n, rest) = read(data)?;
    if !rest.is_empty() {
        return Err(DerError("extra data after the DER structure"));
    }
    Ok(n)
}

impl<'a> Node<'a> {
    pub fn is(&self, class: u8, tag: u32) -> bool {
        self.class == class && self.tag == tag
    }
    pub fn is_context(&self, tag: u32) -> bool {
        self.class == CONTEXT && self.tag == tag
    }
    /// The elements inside a constructed one.
    pub fn children(&self) -> Result<Vec<Node<'a>>> {
        let mut out = Vec::new();
        let mut rest = self.body;
        while !rest.is_empty() {
            if rest.starts_with(&[0, 0]) {
                break;
            }
            let (n, r) = read(rest)?;
            out.push(n);
            rest = r;
        }
        Ok(out)
    }
    pub fn child(&self, i: usize) -> Result<Node<'a>> {
        self.children()?.get(i).copied().ok_or(DerError("missing element"))
    }
    pub fn oid(&self) -> Result<String> {
        if !self.is(UNIVERSAL, OID) {
            return Err(DerError("expected an OID"));
        }
        oid_string(self.body)
    }
    /// An OCTET STRING's bytes, joined when it is sent in pieces (constructed, as BER allows).
    pub fn octets(&self) -> Result<Vec<u8>> {
        self.octets_at(0)
    }
    /// `octets`, `depth` pieces down (pieces inside pieces are limited to [`MAX_DEPTH`] levels).
    fn octets_at(&self, depth: usize) -> Result<Vec<u8>> {
        if depth > MAX_DEPTH {
            return Err(TOO_DEEP);
        }
        if !self.constructed {
            return Ok(self.body.to_vec());
        }
        let mut out = Vec::new();
        for c in self.children()? {
            out.extend(c.octets_at(depth + 1)?);
        }
        Ok(out)
    }
    /// An INTEGER's bytes without a leading zero added for the sign.
    pub fn uint(&self) -> &'a [u8] {
        let mut b = self.body;
        while b.len() > 1 && b[0] == 0 {
            b = &b[1..];
        }
        b
    }
    /// A small INTEGER (None when it doesn't fit).
    pub fn small(&self) -> Option<u64> {
        let b = self.uint();
        if b.len() > 8 {
            return None;
        }
        Some(b.iter().fold(0u64, |v, x| (v << 8) | u64::from(*x)))
    }
    /// A string of any of the string types, as text.
    pub fn text(&self) -> String {
        match self.tag {
            BMP_STRING => {
                let units: Vec<u16> =
                    self.body.chunks(2).map(|c| u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)])).collect();
                String::from_utf16_lossy(&units)
            }
            UNIVERSAL_STRING => self
                .body
                .chunks(4)
                .filter_map(|c| {
                    (c.len() == 4).then(|| char::from_u32(u32::from_be_bytes([c[0], c[1], c[2], c[3]]))).flatten()
                })
                .collect(),
            // T61 and similar: Latin-1 as OpenSSL shows them
            T61_STRING => self.body.iter().map(|b| char::from(*b)).collect(),
            _ => String::from_utf8_lossy(self.body).into_owned(),
        }
    }
}

pub fn oid_string(b: &[u8]) -> Result<String> {
    let mut parts: Vec<u64> = Vec::new();
    let mut v: u64 = 0;
    for (i, x) in b.iter().enumerate() {
        v = v.checked_mul(128).ok_or(DerError("OID too long"))? | u64::from(x & 0x7f);
        if x & 0x80 == 0 {
            if parts.is_empty() {
                let first = if v < 40 {
                    0
                } else if v < 80 {
                    1
                } else {
                    2
                };
                parts.push(first);
                parts.push(v - first * 40);
            } else {
                parts.push(v);
            }
            v = 0;
        } else if i == b.len() - 1 {
            return Err(DerError("malformed OID"));
        }
    }
    Ok(parts.iter().map(u64::to_string).collect::<Vec<_>>().join("."))
}

// ------------------------------------------------------------------ writing

fn len_bytes(n: usize) -> Vec<u8> {
    if n < 0x80 {
        return vec![n as u8];
    }
    let b: Vec<u8> = n.to_be_bytes().iter().copied().skip_while(|x| *x == 0).collect();
    let mut out = vec![0x80 | b.len() as u8];
    out.extend(b);
    out
}

/// An element with this class, form and tag around `body`.
pub fn element(class: u8, constructed: bool, tag: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 6);
    let first = (class << 6) | if constructed { 0x20 } else { 0 };
    if tag < 31 {
        out.push(first | tag as u8);
    } else {
        out.push(first | 0x1f);
        let mut t = Vec::new();
        let mut v = tag;
        t.push((v & 0x7f) as u8);
        v >>= 7;
        while v > 0 {
            t.push(0x80 | (v & 0x7f) as u8);
            v >>= 7;
        }
        t.reverse();
        out.extend(t);
    }
    out.extend(len_bytes(body.len()));
    out.extend_from_slice(body);
    out
}

pub fn seq(items: &[Vec<u8>]) -> Vec<u8> {
    element(UNIVERSAL, true, SEQUENCE, &items.concat())
}

pub fn set(items: &[Vec<u8>]) -> Vec<u8> {
    element(UNIVERSAL, true, SET, &items.concat())
}

pub fn octet_string(b: &[u8]) -> Vec<u8> {
    element(UNIVERSAL, false, OCTET_STRING, b)
}

pub fn null() -> Vec<u8> {
    vec![5, 0]
}

/// An unsigned INTEGER from big-endian bytes.
pub fn uint(b: &[u8]) -> Vec<u8> {
    let mut b = b;
    while b.len() > 1 && b[0] == 0 {
        b = &b[1..];
    }
    let mut v = Vec::new();
    if b.first().is_some_and(|x| x & 0x80 != 0) {
        v.push(0);
    }
    v.extend_from_slice(b);
    if v.is_empty() {
        v.push(0);
    }
    element(UNIVERSAL, false, INTEGER, &v)
}

pub fn small_int(n: u64) -> Vec<u8> {
    uint(&n.to_be_bytes())
}

pub fn oid(dotted: &str) -> Vec<u8> {
    let parts: Vec<u64> = dotted.split('.').filter_map(|p| p.parse().ok()).collect();
    let mut body = Vec::new();
    let mut push = |mut v: u64| {
        let mut t = vec![(v & 0x7f) as u8];
        v >>= 7;
        while v > 0 {
            t.push(0x80 | (v & 0x7f) as u8);
            v >>= 7;
        }
        t.reverse();
        body.extend(t);
    };
    if parts.len() >= 2 {
        push(parts[0] * 40 + parts[1]);
        for p in &parts[2..] {
            push(*p);
        }
    }
    element(UNIVERSAL, false, OID, &body)
}

/// `[n] EXPLICIT` around an element.
pub fn explicit(n: u32, inner: &[u8]) -> Vec<u8> {
    element(CONTEXT, true, n, inner)
}

/// An algorithm identifier: the OID and its parameters (NULL when none are given).
pub fn algorithm(oid_s: &str, params: Option<Vec<u8>>) -> Vec<u8> {
    seq(&[oid(oid_s), params.unwrap_or_else(null)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let o = oid("1.2.840.113549.1.7.2");
        assert_eq!(parse(&o).unwrap().oid().unwrap(), "1.2.840.113549.1.7.2");
        let s = seq(&[small_int(300), octet_string(b"hi"), explicit(0, &null())]);
        let n = parse(&s).unwrap();
        let c = n.children().unwrap();
        assert_eq!(c[0].small(), Some(300));
        assert_eq!(c[1].octets().unwrap(), b"hi");
        assert!(c[2].is_context(0));
        assert_eq!(uint(&[0x80]), vec![2, 2, 0, 0x80]);
    }

    /// Tens of KB of `30 80` (a SEQUENCE of indefinite length inside another, over and
    /// over) must give an error, not use up the stack. Run on a thread with a normal 2 MB stack, as the app does:
    /// without the depth limit the whole test program aborts with a stack overflow.
    #[test]
    fn deeply_nested_indefinite_length_is_refused() {
        let t = std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(|| {
                let levels = 50_000;
                let mut data = [0x30, 0x80].repeat(levels);
                data.extend(std::iter::repeat_n(0u8, 2 * levels));
                let deep = parse(&data).map(|_| ());
                // the same for an OCTET STRING sent in pieces inside pieces (definite lengths, so read() is fine
                // but octets() would recurse once per level)
                // built from the inside out: a header per level, each length counting everything inside it
                let inner = octet_string(b"x");
                let mut len = inner.len();
                let mut headers = Vec::new();
                for _ in 0..50_000 {
                    let mut h = vec![0x24];
                    h.extend(len_bytes(len));
                    len += h.len();
                    headers.push(h);
                }
                headers.reverse();
                let mut o = headers.concat();
                o.extend(inner);
                let pieces = parse(&o).unwrap().octets().map(|_| ());
                (deep, pieces)
            })
            .unwrap();
        let (deep, pieces) = t.join().unwrap();
        assert_eq!(deep, Err(TOO_DEEP));
        assert_eq!(pieces, Err(TOO_DEEP));
        // nesting within the limit still reads
        let mut ok = [0x30, 0x80].repeat(MAX_DEPTH);
        ok.extend(std::iter::repeat_n(0u8, 2 * MAX_DEPTH));
        assert!(parse(&ok).is_ok());
    }

    /// Everything a reader may ask of an element and of the elements inside it, a few levels down.
    fn walk(n: Node<'_>, depth: usize) {
        let _ = (n.oid(), n.octets(), n.text(), n.small(), n.uint(), n.is_context(0), format!("{n:?}"));
        if depth < 8
            && let Ok(children) = n.children()
        {
            for c in children {
                walk(c, depth + 1);
            }
        }
    }

    /// Every truncation of real DER (a certificate, CMS messages, a PKCS#12 archive), and a one-bit change in every
    /// byte of it, reads or gives an error, and whatever reads can be walked: nothing panics. The bit changed moves
    /// along with the byte (bit 0 in byte 0, bit 1 in byte 1, …) so tags, lengths and contents all get hit.
    #[test]
    fn damaged_der_never_panics() {
        let cert = crate::x509::Cert::from_pem(include_str!("../testdata/import-erin.pem")).unwrap().raw;
        let samples: [&[u8]; 4] = [
            &cert,
            include_bytes!("../testdata/import-erin-aes256gcm.cms"),
            include_bytes!("../testdata/import-erin-aes128cbc.cms"),
            include_bytes!("../testdata/import-rc2-40-iter1.p12"),
        ];
        for good in samples {
            walk(parse(good).unwrap(), 0);
            for n in 0..good.len() {
                assert!(parse(&good[..n]).is_err());
                if let Ok((node, _)) = read(&good[..n]) {
                    walk(node, 0);
                }
            }
            let mut data = good.to_vec();
            for i in 0..data.len() {
                data[i] ^= 1 << (i % 8);
                if let Ok((node, _)) = read(&data) {
                    walk(node, 0);
                }
                data[i] ^= 1 << (i % 8);
            }
        }
    }

    /// Odd encodings the reader must get through without panicking: lengths that run past the end, long-form lengths
    /// of five bytes and more, tags in many bytes that overflow, OIDs cut off, and empty strings of every type.
    #[test]
    fn odd_encodings_are_errors_or_values() {
        assert!(parse(&[]).is_err());
        assert!(parse(&[0x30]).is_err());
        assert!(parse(&[0x30, 0x05, 0x00]).is_err(), "length past the end");
        assert!(parse(&[0x04, 0x85, 0, 0, 0, 0, 1, 0]).is_err(), "five length bytes");
        assert!(parse(&[0x04, 0x84, 0xff, 0xff, 0xff, 0xff]).is_err(), "four length bytes, far too long");
        assert!(parse(&[0x1f, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f, 0x00]).is_err(), "a tag that overflows");
        assert!(parse(&[0x1f, 0x81]).is_err(), "a tag cut off");
        assert_eq!(parse(&[0x5f, 0x81, 0x00, 0x00]).unwrap().tag, 128, "a tag in two bytes");
        assert!(parse(&[0x30, 0x80, 0x04, 0x00]).is_err(), "indefinite length without its end");
        assert!(parse(&[0x30, 0x02, 0x00, 0x00, 0x00]).is_err(), "extra data after it");
        assert_eq!(oid_string(&[0x2a, 0x86]), Err(DerError("malformed OID")));
        assert_eq!(oid_string(&[]), Ok(String::new()));
        assert!(oid_string(&[0xff; 12]).is_err(), "an arc too big for 64 bits");
        assert!(parse(&[0x04, 0x00]).unwrap().oid().is_err(), "not an OID");
        for tag in [BMP_STRING, UNIVERSAL_STRING, T61_STRING, UTF8_STRING] {
            let n = Node { class: UNIVERSAL, constructed: false, tag, raw: &[], body: &[] };
            assert_eq!(n.text(), "");
        }
        // odd lengths for two- and four-byte strings keep what can be read
        let bmp = Node { class: UNIVERSAL, constructed: false, tag: BMP_STRING, raw: &[], body: &[0, 0x41, 0] };
        assert_eq!(bmp.text(), "A\0");
        let univ = Node {
            class: UNIVERSAL,
            constructed: false,
            tag: UNIVERSAL_STRING,
            raw: &[],
            body: &[0, 0, 0, 0x41, 0, 0xd8, 0, 0, 1],
        };
        assert_eq!(univ.text(), "A", "a surrogate and a cut-off character are left out");
        let t61 = Node { class: UNIVERSAL, constructed: false, tag: T61_STRING, raw: &[], body: &[0xe9] };
        assert_eq!(t61.text(), "\u{e9}");
        assert_eq!(parse(&small_int(u64::MAX)).unwrap().small(), Some(u64::MAX));
        assert_eq!(parse(&uint(&[1, 0, 0, 0, 0, 0, 0, 0, 0])).unwrap().small(), None);
        assert_eq!(parse(&element(CONTEXT, false, 1000, b"x")).unwrap().tag, 1000, "a long tag round trip");
        assert_eq!(parse(&octet_string(&[7; 300])).unwrap().body.len(), 300, "a long length round trip");
    }
}
