// This file is subject to the terms and conditions defined
// in file 'LICENSE', which is part of this source code package.

//! Minimal Steam KeyValues (VDF) parser, used for PICS app/package info.
//! Port of the subset of SteamKit2's `KeyValue` that DepotDownloader uses.

#[derive(Debug, Clone, PartialEq)]
pub enum KeyValue {
    Str(String),
    Invalid,
}

#[derive(Debug, Clone, Default)]
pub struct Node {
    pub name: String,
    pub value: Option<String>,
    pub children: Vec<Node>,
}

impl Node {
    pub fn invalid() -> Self {
        Self { name: String::new(), value: None, children: vec![] }
    }

    /// Port of `KeyValue.Children.FirstOrDefault(c => c.Name == name)`.
    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }

    /// Port of indexer access `kv[name]` (returns Invalid when missing).
    pub fn index(&self, name: &str) -> Node {
        self.child(name).cloned().unwrap_or_else(Node::invalid)
    }

    /// Port of `KeyValue.AsUnsignedInteger` (0 when not parseable).
    pub fn as_unsigned_integer(&self) -> u32 {
        self.value.as_deref().and_then(|v| v.parse().ok()).unwrap_or(0)
    }

    /// Port of `KeyValue.AsUInt64`.
    pub fn as_u64(&self) -> u64 {
        self.value.as_deref().and_then(|v| v.parse().ok()).unwrap_or(0)
    }

    /// Port of `KeyValue.AsBoolean` ("1"/"true" case-insensitive).
    pub fn as_boolean(&self) -> bool {
        self.value
            .as_deref()
            .map(|v| v.eq_ignore_ascii_case("1") || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
    }

    /// Port of `KeyValue.AsString`.
    pub fn as_string(&self) -> String {
        self.value.clone().unwrap_or_default()
    }
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn skip_ws(&mut self) {
        while self.i < self.b.len() && (self.b[self.i] as char).is_ascii_whitespace() {
            self.i += 1;
        }
        // comments
        if self.i + 1 < self.b.len() && self.b[self.i] == b'/' && self.b[self.i + 1] == b'/' {
            while self.i < self.b.len() && self.b[self.i] != b'\n' {
                self.i += 1;
            }
            self.skip_ws();
        }
    }

    fn read_token(&mut self) -> Option<String> {
        self.skip_ws();
        if self.i >= self.b.len() {
            return None;
        }
        if self.b[self.i] == b'"' {
            self.i += 1;
            let mut s = Vec::new();
            while self.i < self.b.len() && self.b[self.i] != b'"' {
                if self.b[self.i] == b'\\' && self.i + 1 < self.b.len() {
                    self.i += 1;
                    let c = self.b[self.i];
                    s.push(match c {
                        b'n' => b'\n',
                        b't' => b'\t',
                        b'r' => b'\r',
                        _ => c,
                    });
                } else {
                    s.push(self.b[self.i]);
                }
                self.i += 1;
            }
            self.i += 1; // closing quote
            Some(String::from_utf8_lossy(&s).into_owned())
        } else {
            let start = self.i;
            while self.i < self.b.len() {
                let c = self.b[self.i] as char;
                if c.is_ascii_whitespace() || c == '{' || c == '}' {
                    break;
                }
                self.i += 1;
            }
            if self.i == start {
                // Binary/unexpected byte: consume it so callers can never loop.
                self.i += 1;
                return Some(String::new());
            }
            Some(String::from_utf8_lossy(&self.b[start..self.i]).into_owned())
        }
    }

    fn parse_node(&mut self) -> Option<Node> {
        let name = self.read_token()?;
        let mut node = Node { name, value: None, children: vec![] };
        self.skip_ws();
        if self.i >= self.b.len() {
            return Some(node);
        }
        match self.b[self.i] {
            b'{' => {
                self.i += 1;
                loop {
                    self.skip_ws();
                    if self.i >= self.b.len() {
                        break;
                    }
                    if self.b[self.i] == b'}' {
                        self.i += 1;
                        break;
                    }
                    let child = self.parse_node()?;
                    node.children.push(child);
                }
            }
            _ => {
                node.value = self.read_token();
            }
        }
        Some(node)
    }
}

/// Parse a KeyValues document (e.g. PICS `appinfo.buffer`).
pub fn parse(input: &[u8]) -> Option<Node> {
    let mut p = Parser { b: input, i: 0 };
    let mut root: Option<Node> = None;
    loop {
        p.skip_ws();
        if p.i >= p.b.len() {
            break;
        }
        let n = p.parse_node()?;
        root = Some(match root {
            None => n,
            Some(mut r) => {
                r.children.push(n);
                r
            }
        });
    }
    root
}


// ── Binary VDF (Valve binary KeyValues, as used in PICS product info) ──────
//
// Layout: [4-byte header][type byte][name\0][value...], children of a map
// (type 0x00) terminated by the 0x08 end marker. Types observed in the wild:
//   0x00 map · 0x01 string · 0x02 int32 · 0x03 pointer · 0x04 wstring
//   0x05 color · 0x06 uint64 · 0x08 end-of-map

struct BinaryParser<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> BinaryParser<'a> {
    fn cstring(&mut self) -> Option<String> {
        let start = self.i;
        while self.i < self.b.len() && self.b[self.i] != 0 {
            self.i += 1;
        }
        if self.i >= self.b.len() {
            return None;
        }
        let s = String::from_utf8_lossy(&self.b[start..self.i]).into_owned();
        self.i += 1; // NUL
        Some(s)
    }

    fn parse_node(&mut self, depth: u32) -> Option<Node> {
        if depth > 64 || self.i >= self.b.len() {
            return None;
        }
        let type_byte = self.b[self.i];
        self.i += 1;
        let name = self.cstring()?;
        let mut node = Node { name, value: None, children: vec![] };
        match type_byte {
            0x00 => {
                // map: children until the end marker
                loop {
                    if self.i >= self.b.len() {
                        break;
                    }
                    if self.b[self.i] == 0x08 {
                        self.i += 1;
                        break;
                    }
                    let child = self.parse_node(depth + 1)?;
                    node.children.push(child);
                }
            }
            0x01 => {
                node.value = Some(self.cstring()?);
            }
            0x02 | 0x03 | 0x05 => {
                if self.i + 4 > self.b.len() {
                    return None;
                }
                let v = i32::from_le_bytes(self.b[self.i..self.i + 4].try_into().ok()?);
                node.value = Some(v.to_string());
                self.i += 4;
            }
            0x04 => {
                // wstring: u32 length then UTF-16 data; rare in package info
                if self.i + 4 > self.b.len() {
                    return None;
                }
                let len = u32::from_le_bytes(self.b[self.i..self.i + 4].try_into().ok()?) as usize;
                self.i += 4 + len * 2;
                node.value = Some(String::new());
            }
            0x06 => {
                if self.i + 8 > self.b.len() {
                    return None;
                }
                let v = u64::from_le_bytes(self.b[self.i..self.i + 8].try_into().ok()?);
                node.value = Some(v.to_string());
                self.i += 8;
            }
            0x08 => return None, // stray end marker
            _ => return None,    // unknown type: fail rather than misparse
        }
        Some(node)
    }
}

/// Parse a binary-VDF buffer, skipping the 4-byte header that precedes the
/// root node (the byte at offset 4 is the root's type marker).
pub fn parse_binary(buf: &[u8]) -> Option<Node> {
    if buf.len() < 5 {
        return None;
    }
    let mut p = BinaryParser { b: buf, i: 4 };
    p.parse_node(0)
}
