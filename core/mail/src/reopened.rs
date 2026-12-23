//! How much an HTML parser would add to a message by opening formatting tags again.
//!
//! HTML lets a formatting tag (`<b>`, `<font>`, `<a>`...) go on after the block it was opened in has ended: the parser
//! opens every such tag again, attributes and all, in the next block. Real mail does this with a tag or two. With many
//! tags and many blocks the result grows as one times the other, so a small message could need more memory than the
//! computer has. [`too_much`] tells before the message is parsed, in one pass over its tags that builds nothing.
//!
//! It follows the parser's rules (<https://html.spec.whatwg.org/multipage/parsing.html>) for the tags mail is made of
//! and never counts too little: where it can't be sure that a formatting tag has ended, the tag is taken as still open,
//! and from the first tag whose rules it doesn't follow (a template, HTML inside a drawing) nothing is taken as ended any
//! more.

use std::cell::Cell;

/// The most memory, roughly, that tags opened again may take: 100 MB, some 250,000 elements. Real mails, the badly made
/// ones too, stay far below it.
const MAX_BYTES: u64 = 100 * 1024 * 1024;
/// About what one element takes in the parsed tree, and each attribute of it. (Values are shared there, but written out
/// again for each element.)
const ELEMENT_BYTES: u64 = 240;
const ATTRIBUTE_BYTES: u64 = 64;
const SOURCE_FACTOR: u64 = 4;
/// The most steps spent on finding what a tag ends (a fraction of a second): tags nested so deep that it takes more are
/// as slow for the parser.
const MAX_STEPS: usize = 200_000_000;

/// Whether parsing `html` would open so many formatting tags again that it isn't safe to do.
pub fn too_much(html: &str) -> bool {
    bytes_added(html.as_bytes(), MAX_BYTES) > MAX_BYTES
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Opened again after the block it stood in.
    Formatting,
    /// Nothing inside, no end tag (or, for a form, an end tag that ends nothing else).
    Void,
    /// Its content is text, not tags.
    Raw,
    /// A block that ends an open paragraph.
    Block,
    Heading,
    /// li, dd, dt: ends the one before it.
    Item,
    Table,
    /// table's own parts.
    Part,
    /// html, head, body: nothing to follow.
    Page,
    /// Its rules aren't followed here.
    Other,
    /// Everything else (span, o:p...).
    Plain,
}

fn kind(name: &str) -> Kind {
    match name {
        "a" | "b" | "big" | "code" | "em" | "font" | "i" | "nobr" | "s" | "small" | "strike" | "strong" | "tt"
        | "u" => Kind::Formatting,
        "area" | "base" | "basefont" | "bgsound" | "br" | "embed" | "form" | "hr" | "image" | "img" | "input"
        | "keygen" | "link" | "meta" | "param" | "source" | "track" | "wbr" => Kind::Void,
        "iframe" | "noembed" | "noframes" | "noscript" | "script" | "style" | "textarea" | "title" | "xmp" => Kind::Raw,
        "address" | "article" | "aside" | "blockquote" | "button" | "center" | "details" | "dialog" | "dir" | "div"
        | "dl" | "fieldset" | "figcaption" | "figure" | "footer" | "header" | "hgroup" | "listing" | "main"
        | "menu" | "nav" | "ol" | "p" | "pre" | "search" | "section" | "summary" | "ul" => Kind::Block,
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => Kind::Heading,
        "dd" | "dt" | "li" => Kind::Item,
        "table" => Kind::Table,
        "caption" | "col" | "colgroup" | "tbody" | "td" | "tfoot" | "th" | "thead" | "tr" => Kind::Part,
        "body" | "head" | "html" => Kind::Page,
        "applet" | "frame" | "frameset" | "marquee" | "math" | "object" | "optgroup" | "option" | "plaintext"
        | "select" | "svg" | "template" => Kind::Other,
        _ => Kind::Plain,
    }
}

/// An element that is open (formatting ones are in `Count::formatting`).
struct Open {
    name: String,
    kind: Kind,
    /// How many formatting tags there were when it was opened.
    formatting: usize,
    /// `Count::moved` then.
    moved: usize,
}

struct Formatting {
    name: String,
    /// What opening it once more takes.
    bytes: u64,
    /// How many of `Count::open` it stands in, at least.
    depth: usize,
    /// How many it stood in when it was last opened, and whether something around it has ended since.
    at: usize,
    closed: bool,
    /// `Count::moved` when it was opened.
    moved: usize,
    /// The tag as it is written.
    source: (usize, usize),
}

#[derive(Default)]
struct Count<'h> {
    html: &'h [u8],
    open: Vec<Open>,
    formatting: Vec<Formatting>,
    /// Goes up whenever something other than the innermost element may have ended: what was opened since the last time
    /// is known to be open, in that order.
    moved: usize,
    /// Tags have ended in an order (or stand where they may not) that makes the parser move elements about: from then on,
    /// to the end of the table cell, every formatting tag is taken as closed by any other tag.
    unsure: bool,
    /// Of `open`, the table cells: where each stands, how many formatting tags there were before it, and `unsure` there.
    cells: Vec<(usize, usize, bool)>,
    added: u64,
    steps: Cell<usize>,
}

struct Tag {
    name: String,
    end: bool,
    bytes: u64,
    source: (usize, usize),
}

const CELLS: [&str; 3] = ["td", "th", "caption"];

impl Count<'_> {
    /// Where the formatting tags of the table cell (or page) we are in start: those outside it aren't opened again in it.
    fn cell_start(&self) -> usize {
        self.cells.last().map_or(0, |c| c.1)
    }

    fn step(&self, n: usize) {
        self.steps.set(self.steps.get().saturating_add(n));
    }

    fn bytes_from(&self, i: usize) -> u64 {
        let from = self.formatting.get(i..).unwrap_or_default();
        self.step(from.len());
        from.iter().map(|f| f.bytes).sum()
    }

    /// The place of the innermost open element that `is`.
    fn innermost(&self, is: impl Fn(&Open) -> bool) -> Option<usize> {
        let i = self.open.iter().rposition(is);
        self.step(self.open.len() - i.unwrap_or(0));
        i
    }

    /// The formatting tags from `i` on may have been closed, and are then opened again.
    fn reopen(&mut self, i: usize) {
        self.moved += 1;
        let from = self.formatting.get(i..).unwrap_or_default();
        self.step(from.len());
        let bytes: u64 = from.iter().filter(|f| self.unsure || f.closed).map(|f| f.bytes).sum();
        self.added = self.added.saturating_add(bytes);
    }

    /// Those that were closed are opened again here.
    fn go_on(&mut self) {
        let (here, from) = (self.open.len(), self.cell_start());
        self.step(self.formatting.len() - from);
        for f in self.formatting[from..].iter_mut().filter(|f| f.closed) {
            f.at = here;
            f.closed = false;
        }
    }

    /// The innermost open part of a table, or the table.
    fn table_part(&self) -> Option<usize> {
        self.innermost(|o| matches!(o.kind, Kind::Table | Kind::Part))
    }

    fn table_part_name(&self) -> &str {
        self.table_part().map_or("", |i| &self.open[i].name)
    }

    /// The innermost open element that `is`, unless a table part (or what `stops`) stands between.
    fn within(&self, is: impl Fn(&Open) -> bool, stops: impl Fn(&Open) -> bool) -> Option<usize> {
        let i = self.innermost(|o| is(o) || stops(o) || matches!(o.kind, Kind::Table | Kind::Part))?;
        is(&self.open[i]).then_some(i)
    }

    /// Closes the element at `i` and all in it. A table cell takes the formatting tags opened in it along.
    fn close(&mut self, i: usize) {
        while let Some((_, formatting, unsure)) = self.cells.pop_if(|c| c.0 >= i) {
            self.formatting.truncate(formatting);
            self.unsure = unsure;
        }
        self.open.truncate(i);
        self.step(self.formatting.len());
        for f in &mut self.formatting {
            f.depth = f.depth.min(i);
            f.closed |= f.at > i;
            f.at = f.at.min(i);
        }
    }

    fn push(&mut self, name: &str, kind: Kind) {
        if CELLS.contains(&name) {
            self.cells.push((self.open.len(), self.formatting.len(), self.unsure));
        }
        let (name, formatting, moved) = (name.to_string(), self.formatting.len(), self.moved);
        self.open.push(Open { name, kind, formatting, moved });
    }

    fn close_paragraph(&mut self) {
        if let Some(i) = self.within(|o| o.name == "p", |o| o.name == "button") {
            self.close(i);
        }
    }

    /// Ends the innermost formatting tag `name`: with blocks open in it the parser moves it into each of them, up to
    /// eight times, and what is still open after that stays.
    fn end_formatting(&mut self, name: &str) {
        let i = self.formatting.iter().rposition(|f| f.name == name);
        self.step(self.formatting.len() - i.unwrap_or(0));
        let Some(i) = i else {
            // it may end one that isn't opened again itself, and closes those in it
            self.reopen(self.cell_start());
            return;
        };
        let f = &self.formatting[i];
        if i + 1 == self.formatting.len() && f.moved == self.moved && f.depth == self.open.len() {
            // the innermost one: nothing else ends
            self.formatting.remove(i);
            return;
        }
        let inside = &self.open[self.formatting[i].depth..];
        self.step(inside.len());
        if inside.iter().any(|o| matches!(o.kind, Kind::Table | Kind::Part)) {
            // out of reach from in here
            return;
        }
        let blocks = inside.iter().filter(|o| o.kind != Kind::Plain).count() as u64;
        if blocks == 0 && !self.unsure {
            // all that was opened in it ends with it
            let (at, closed) = (self.formatting[i].at, self.formatting[i].closed);
            if !closed {
                self.close(at);
                self.formatting[i..].iter_mut().for_each(|f| f.closed = true);
            }
            self.formatting.remove(i);
            self.reopen(self.cell_start());
            return;
        }
        self.unsure = true;
        self.added = self.added.saturating_add(blocks.min(8).saturating_mul(self.bytes_from(i)));
        if blocks < 8 {
            self.formatting.remove(i);
        }
        self.reopen(self.cell_start());
    }

    /// Takes in one tag; false when its rules aren't followed here.
    fn tag(&mut self, t: &Tag) -> bool {
        let kind = kind(&t.name);
        let before = self.cell_start();
        match (t.end, kind) {
            (_, Kind::Other) => return false,
            (_, Kind::Page) | (false, Kind::Raw) => {}
            (false, Kind::Formatting) => {
                if t.name == "a" || t.name == "nobr" {
                    // one in another ends the outer one
                    self.end_formatting(&t.name);
                }
                self.go_on();
                // of tags written exactly alike, no more than three stay open
                let alike = |f: &Formatting| self.html[f.source.0..f.source.1] == self.html[t.source.0..t.source.1];
                let mut same = (before..self.formatting.len()).rev().filter(|i| alike(&self.formatting[*i]));
                self.step(self.formatting.len() - before);
                if let Some(oldest) = same.nth(2) {
                    self.formatting.remove(oldest);
                    self.moved += 1;
                    self.unsure = true;
                }
                let (name, depth) = (t.name.clone(), self.open.len());
                let (bytes, moved, source) = (t.bytes, self.moved, t.source);
                self.formatting.push(Formatting { name, bytes, depth, at: depth, closed: false, moved, source });
                return true;
            }
            (true, Kind::Formatting) => {
                self.end_formatting(&t.name);
                return true;
            }
            (false, Kind::Plain) => {
                self.go_on();
                self.push(&t.name, kind);
                if ["rb", "rp", "rt", "rtc"].contains(&t.name.as_str()) {
                    // the parts of a <ruby> end each other
                    self.unsure = true;
                    self.reopen(before);
                }
                return true;
            }
            (true, Kind::Plain) => {
                let i = self.within(|o| o.name == t.name, |o| o.kind != Kind::Plain);
                match i {
                    // opened since anything else ended: only the formatting tags in it end with it
                    Some(i) if self.open[i].moved == self.moved => {
                        let first = self.open[i].formatting;
                        self.close(i);
                        if first < self.formatting.len() {
                            self.reopen(first);
                        }
                    }
                    _ => {
                        if let Some(i) = i {
                            self.close(i);
                        }
                        self.reopen(before);
                    }
                }
                return true;
            }
            (false, Kind::Void) if t.name != "hr" && t.name != "form" => return true,
            (false, Kind::Void) => {
                self.unsure |= t.name == "form";
                self.close_paragraph();
            }
            (false, Kind::Block) => {
                self.unsure |= ["button", "dialog", "search"].contains(&t.name.as_str());
                if t.name != "button" {
                    self.close_paragraph();
                } else if let Some(i) = self.within(|o| o.name == "button", |_| false) {
                    self.close(i);
                }
                self.push(&t.name, kind);
            }
            (false, Kind::Heading) => {
                // (one directly in another ends that; it is taken as still open here, which counts no less)
                self.close_paragraph();
                self.unsure |= self.within(|o| o.kind == Kind::Heading, |_| false).is_some();
                self.push(&t.name, kind);
            }
            (false, Kind::Item) => {
                let same = |o: &Open| o.kind == Kind::Item && (o.name == "li") == (t.name == "li");
                let stops = |o: &Open| !(o.kind == Kind::Plain || ["address", "div", "p"].contains(&o.name.as_str()));
                if let Some(i) = self.within(same, |o| !same(o) && stops(o)) {
                    self.close(i);
                }
                self.close_paragraph();
                self.push(&t.name, kind);
            }
            (true, Kind::Heading) => {
                if let Some(i) = self.within(|o| o.kind == Kind::Heading, |_| false) {
                    self.close(i);
                }
            }
            (true, Kind::Block | Kind::Item) => {
                let list = |o: &Open| t.name == "li" && (o.name == "ul" || o.name == "ol");
                if let Some(i) = self.within(|o| o.name == t.name, list) {
                    self.close(i);
                }
            }
            (true, Kind::Void | Kind::Raw) => {}
            (false, Kind::Table) => {
                if !["", "td", "th", "caption"].contains(&self.table_part_name()) {
                    // directly in another table: that one ends
                    if let Some(i) = self.innermost(|o| o.kind == Kind::Table) {
                        self.close(i);
                    }
                    self.unsure = true;
                }
                self.close_paragraph();
                self.push(&t.name, kind);
            }
            (true, Kind::Table) => {
                if let Some(i) = self.innermost(|o| o.kind == Kind::Table) {
                    let before = self.open[i].formatting;
                    self.close(i);
                    self.unsure |= self.formatting.len() > before;
                }
            }
            (false, Kind::Part) => {
                if !self.start_part(&t.name) {
                    return false;
                }
            }
            (true, Kind::Part) => self.end_part(&t.name),
        }
        self.reopen(before.min(self.cell_start()));
        true
    }

    /// A part of a table starts: what is open of the parts before it ends.
    fn start_part(&mut self, name: &str) -> bool {
        let ends: &[&str] = match name {
            "td" | "th" => &["td", "th", "colgroup"],
            "tr" => &["td", "th", "tr", "colgroup"],
            "tbody" | "thead" | "tfoot" => &["td", "th", "tr", "tbody", "thead", "tfoot", "colgroup"],
            _ if ["", "table", "colgroup"].contains(&self.table_part_name()) => &["colgroup"],
            _ => return false,
        };
        if self.table_part_name() == "caption" {
            return false;
        }
        if name == "col" && self.table_part_name() == "colgroup" {
            return true;
        }
        while let Some(i) = self.table_part().filter(|i| ends.contains(&self.open[*i].name.as_str())) {
            self.close(i);
        }
        // outside a table it is no tag at all
        let Some(i) = self.table_part() else { return true };
        self.unsure |= self.formatting.len() > self.open[i].formatting;
        // what stood loose in the table is closed
        if i + 1 < self.open.len() {
            self.close(i + 1);
        }
        // the parts between are there without their tags
        let between: &[&str] = match (name, self.open[i].name.as_str()) {
            ("td" | "th", "table") => &["tbody", "tr"],
            ("td" | "th", "tbody" | "thead" | "tfoot") => &["tr"],
            ("tr", "table") => &["tbody"],
            ("col", _) => &["colgroup"],
            _ => &[],
        };
        for n in between {
            self.push(n, Kind::Part);
        }
        if name != "col" {
            self.push(name, Kind::Part);
        }
        true
    }

    fn end_part(&mut self, name: &str) {
        let Some(table) = self.innermost(|o| o.kind == Kind::Table) else { return };
        let Some(inner) = self.table_part() else { return };
        let inner_name = self.open[inner].name.clone();
        let found = self.open[table..].iter().rposition(|o| o.name == name).map(|i| table + i);
        match name {
            "td" | "th" | "caption" | "colgroup" if inner_name == name => self.close(inner),
            "tr" | "tbody" | "thead" | "tfoot" if !["caption", "colgroup"].contains(&inner_name.as_str()) => {
                if let Some(i) = found {
                    self.close(i);
                }
            }
            _ => {}
        }
    }
}

fn is_space(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | 0x0c | b'\r' | b' ')
}

fn find(html: &[u8], from: usize, what: &[u8]) -> Option<usize> {
    html.get(from..)?.windows(what.len()).position(|w| w.eq_ignore_ascii_case(what)).map(|i| from + i)
}

fn name_at(html: &[u8], at: usize) -> (String, usize) {
    let end = html[at..].iter().position(|b| is_space(*b) || *b == b'/' || *b == b'>').map_or(html.len(), |n| at + n);
    // (no name that matters is longer)
    (String::from_utf8_lossy(&html[at..end.min(at + 32)]).to_ascii_lowercase(), end)
}

/// The tag whose name starts at `at` and where it ends, as the parser reads it; None when it doesn't end.
fn read_tag(html: &[u8], at: usize, end: bool) -> Option<(Tag, usize)> {
    let (name, mut i) = name_at(html, at);
    let mut attributes = 0;
    let skip_space = |mut i: usize| {
        while html.get(i).is_some_and(|b| is_space(*b)) {
            i += 1;
        }
        i
    };
    loop {
        while html.get(i).is_some_and(|b| is_space(*b) || *b == b'/') {
            i += 1;
        }
        if *html.get(i)? == b'>' {
            let bytes = ELEMENT_BYTES + ATTRIBUTE_BYTES * attributes + SOURCE_FACTOR * (i - at) as u64;
            return Some((Tag { name, end, bytes, source: (at, i) }, i + 1));
        }
        attributes += 1;
        i += 1; // the first character of a name may be anything, '=' too
        while html.get(i).is_some_and(|b| !is_space(*b) && !matches!(b, b'/' | b'>' | b'=')) {
            i += 1;
        }
        i = skip_space(i);
        if html.get(i) != Some(&b'=') {
            continue;
        }
        i = skip_space(i + 1);
        match *html.get(i)? {
            q @ (b'"' | b'\'') => i = i + 2 + html[i + 1..].iter().position(|b| *b == q)?,
            _ => {
                while html.get(i).is_some_and(|b| !is_space(*b) && *b != b'>') {
                    i += 1;
                }
            }
        }
    }
}

/// Where the comment that starts at `at` (`<!--`) ends.
fn comment_end(html: &[u8], at: usize) -> Option<usize> {
    let mut i = at + 2;
    loop {
        i = find(html, i, b"--")?;
        match (html.get(i + 2), html.get(i + 3)) {
            (Some(b'>'), _) => return Some(i + 3),
            (Some(b'!'), Some(b'>')) if i >= at + 4 => return Some(i + 4),
            _ => i += 1,
        }
    }
}

/// Where the text-only content of the element `name` that starts at `at` ends.
fn raw_end(html: &[u8], at: usize, name: &str) -> usize {
    let close = format!("</{name}");
    let mut i = at;
    while let Some(e) = find(html, i, close.as_bytes()) {
        i = e + close.len();
        if html.get(i).is_some_and(|b| is_space(*b) || matches!(b, b'/' | b'>')) {
            return e;
        }
    }
    html.len()
}

/// What may stand in a drawing, a list of choices or an embedded object for it to be passed over as a whole: none of it
/// is a formatting tag, and none ends it early.
fn passed_over(name: &str) -> &'static [&'static str] {
    match name {
        "svg" => &[
            "circle",
            "clippath",
            "defs",
            "ellipse",
            "g",
            "image",
            "line",
            "lineargradient",
            "mask",
            "path",
            "pattern",
            "polygon",
            "polyline",
            "radialgradient",
            "rect",
            "stop",
            "symbol",
            "text",
            "tspan",
            "use",
        ],
        "select" => &["option", "optgroup"],
        "object" => &["embed", "param"],
        _ => &[],
    }
}

/// Where the element `t`, whose start tag ends at `at`, ends when it can be passed over as a whole.
fn whole_end(html: &[u8], t: &Tag, at: usize) -> Option<usize> {
    let inside = passed_over(&t.name);
    if t.end || inside.is_empty() {
        return None;
    }
    if t.name == "svg" && html[..at].ends_with(b"/>") {
        // (`<svg a=b/>` has no end here either: the slash belongs to the value, so it isn't known)
        return html[..at].ends_with(b" />").then_some(at);
    }
    let mut i = at;
    loop {
        i += html.get(i..)?.iter().position(|b| *b == b'<')?;
        if html[i..].starts_with(b"<!--") {
            i = comment_end(html, i)?;
            continue;
        }
        let end = html.get(i + 1) == Some(&b'/');
        let name = i + 1 + usize::from(end);
        if !html.get(name)?.is_ascii_alphabetic() {
            return None;
        }
        let (inner, e) = read_tag(html, name, end)?;
        i = e;
        if inner.end && inner.name == t.name {
            return Some(i);
        }
        if t.name == "svg" && !end && ["desc", "style", "title"].contains(&inner.name.as_str()) {
            // words only, to its own end tag
            let next = i + html[i..].iter().position(|b| *b == b'<')?;
            let close = format!("</{}>", inner.name);
            if !html[next..].get(..close.len())?.eq_ignore_ascii_case(close.as_bytes()) {
                return None;
            }
            i = next + close.len();
        } else if !inside.contains(&inner.name.as_str()) {
            return None;
        }
    }
}

/// What tags opened again take at most; stops once that is over `limit`.
fn bytes_added(html: &[u8], limit: u64) -> u64 {
    let mut c = Count { html, ..Count::default() };
    let mut i = 0;
    while let Some(n) = html[i..].iter().position(|b| *b == b'<') {
        i += n;
        let start = i;
        match (html.get(i + 1), html.get(i + 2)) {
            (Some(b'!'), _) if html[i..].starts_with(b"<!--") => match comment_end(html, i) {
                Some(e) => i = e,
                None => return c.added,
            },
            (Some(b'/'), Some(b)) if b.is_ascii_alphabetic() => match read_tag(html, i + 2, true) {
                Some((t, e)) => {
                    if !c.tag(&t) {
                        return added_at_most(c, html, start, limit);
                    }
                    i = e;
                }
                None => return c.added,
            },
            (Some(b'!' | b'?'), _) | (Some(b'/'), Some(_)) => match find(html, i + 2, b">") {
                Some(e) => i = e + 1,
                None => return c.added,
            },
            (Some(b), _) if b.is_ascii_alphabetic() => {
                let Some((t, e)) = read_tag(html, i + 1, false) else { return c.added };
                if let Some(whole) = whole_end(html, &t, e) {
                    i = whole;
                    c.reopen(c.cell_start());
                    continue;
                }
                if !c.tag(&t) {
                    return added_at_most(c, html, start, limit);
                }
                i = e;
                if kind(&t.name) == Kind::Raw {
                    if t.name == "xmp" {
                        c.close_paragraph();
                        c.reopen(c.cell_start());
                    }
                    i = raw_end(html, e, &t.name);
                    let script = &html[e..i];
                    if t.name == "script" && find(script, 0, b"<!--").is_some() && find(script, 0, b"<script").is_some()
                    {
                        // where such a script ends has rules of its own
                        return added_at_most(c, html, e, limit);
                    }
                }
            }
            _ => i += 1,
        }
        if c.steps.get() > MAX_STEPS {
            return u64::MAX;
        }
        if c.added > limit {
            break;
        }
    }
    c.added
}

/// The rest of `html` from `at` when what is a tag there can't be told: everything that looks like one counts, and no
/// formatting tag ends.
fn added_at_most(c: Count<'_>, html: &[u8], at: usize, limit: u64) -> u64 {
    let mut open = c.bytes_from(0);
    let mut added = c.added;
    // tags inside what may be another tag are read again: not without end
    let mut to_read = html.len().saturating_mul(8);
    let mut i = at;
    while let Some(n) = html[i..].iter().position(|b| *b == b'<') {
        i += n + 1;
        let end = html.get(i) == Some(&b'/');
        let name_start = i + usize::from(end);
        if !html.get(name_start).is_some_and(u8::is_ascii_alphabetic) {
            continue;
        }
        let (name, _) = name_at(html, name_start);
        let formatting = kind(&name) == Kind::Formatting;
        // each may close all of them, and ending one may move it and those in it eight times
        let times = if formatting && (end || name == "a" || name == "nobr") { 10 } else { 1 };
        added = added.saturating_add(open.saturating_mul(times));
        if formatting && !end {
            let tag = read_tag(html, name_start, false);
            let read = tag.as_ref().map_or(html.len(), |(_, e)| *e) - name_start;
            // (one that doesn't end is no tag)
            open = open.saturating_add(tag.map_or(0, |(t, _)| t.bytes));
            match to_read.checked_sub(read) {
                Some(left) => to_read = left,
                None => return u64::MAX,
            }
        }
        if added > limit {
            break;
        }
    }
    added
}

#[cfg(test)]
mod tests {
    use super::*;

    fn elements(html: &str) -> u64 {
        bytes_added(html.as_bytes(), u64::MAX) / ELEMENT_BYTES
    }

    /// Against the cleaner itself: whatever tags stand in whatever order, it never opens more tags again than counted.
    #[test]
    fn never_counts_less_than_the_parser_opens_again() {
        let mut seed: u64 = 20;
        let mut random = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as usize % n
        };
        let formatting = ["b", "i", "font", "a", "u", "nobr", "em"];
        let others = [
            "div",
            "p",
            "li",
            "ul",
            "td",
            "tr",
            "table",
            "tbody",
            "th",
            "caption",
            "span",
            "h1",
            "h2",
            "dd",
            "dt",
            "form",
            "button",
            "hr",
            "br",
            "img",
            "input",
            "colgroup",
            "col",
            "o:p",
            "thead",
            "dialog",
            "svg",
            "select",
            "option",
            "object",
            "marquee",
            "style",
            "math",
            "template",
            "textarea",
            "applet",
            "center",
            "ruby",
            "rt",
            "script",
            "noscript",
            "foreignObject",
            "title",
            "desc",
            "iframe",
            "pre",
            "body",
        ];
        let odd = ["<!--", "-->", "<!-- <b> -->", "<!>", "</ >", "<b title='", "'", "\">", "<svg/>", "x", "x", "x"];
        let shown = others.iter().filter(|t| !["script", "style", "svg", "math", "textarea"].contains(t));
        let mut cleaner = ammonia::Builder::empty();
        cleaner.tags(formatting.iter().chain(shown).copied().collect());
        let count = |html: &str| -> u64 {
            formatting
                .iter()
                .map(|f| html.matches(&format!("<{f}>")).count() + html.matches(&format!("<{f} ")).count())
                .sum::<usize>() as u64
        };
        for _ in 0..1500 {
            let few: Vec<&str> = (0..1 + random(5)).map(|_| others[random(others.len())]).collect();
            let mut html = String::new();
            for _ in 0..1 + random(3) {
                let mut piece = String::new();
                for _ in 0..1 + random(9) {
                    let name =
                        if random(3) == 0 { formatting[random(formatting.len())] } else { few[random(few.len())] };
                    match random(12) {
                        0..=2 => piece += &format!("<{name}>"),
                        3..=5 => piece += &format!("<{name} color=#>"),
                        6..=9 => piece += &format!("</{name}>"),
                        _ => piece += odd[random(odd.len())],
                    }
                }
                for n in 0..1 + random(40) {
                    html += &piece.replace('#', &n.to_string());
                }
            }
            let opened_again = count(&cleaner.clean(&html).to_string()).saturating_sub(count(&html));
            let counted = elements(&html);
            assert!(opened_again <= counted * 11 / 10 + 5, "{opened_again} opened again, {counted} counted: {html}");
        }
    }

    #[test]
    fn mail_as_it_is_written_opens_next_to_nothing_again() {
        let row = "<tr><td style=\"x\"><p class=\"MsoNormal\"><b><span lang=\"SV\">A</span></b><o:p></o:p></p><a href=\"https://x.test\"><img src=\"x\"></a></td></tr>";
        let list = "<ul><li><b>a</b><li><i>b</i></ul><h2><font size=2>c</font></h2><button><b>d</b></button><form><input><select><option>1<option>2</select></form>";
        let svg = "<svg viewBox=\"0 0 1 1\"><title>Logo</title><g><path d=\"M0\"/></g></svg><style><!-- p {} --></style><script><!-- x --></script>";
        let page = format!(
            "<!doctype html><html><body><!--[if mso]><table><![endif]--><table>{}</table>{}",
            row.repeat(2000),
            [list, svg].concat().repeat(1000)
        );
        assert_eq!(elements(&page), 0);
        // tags left open, as old programs do: three alike at most, in each block
        let old = format!("{}{}", "<font face=Arial>".repeat(500), "<p>word<br>".repeat(3000));
        assert!(elements(&old) < 20_000);
        assert!(!too_much(&old));
        // a whole mail in a few tags that end last, or never
        for end in ["</b></i></font>", "</font>", ""] {
            let page = format!("<div><font size=2><i><b>{}{end}", "<div><p>word<br><u>x</u></p></div>".repeat(5000));
            assert!(elements(&page) < 10, "{}", elements(&page));
        }
        // a cell keeps its own open tags
        assert!(elements(&format!("<table>{}</table>", "<tr><td><font size=2><b>x".repeat(3000))) < 20_000);
    }

    #[test]
    fn many_open_tags_times_many_blocks_is_too_much() {
        let tags: String = (0..2000).map(|i| format!("<p><b title={i}>")).collect();
        for block in [
            "<p>x",
            "<div>x</div>",
            "</i>x",
            "<h1>x</h1>",
            "<li>x",
            "<table><td>x</table>",
            "<template><p>x</p></template><p>x",
        ] {
            assert!(too_much(&format!("{tags}{}", block.repeat(2000))), "{block}");
        }
        let long = format!("<p><font face=\"{}\">", "x".repeat(100_000));
        assert!(too_much(&format!("{long}{}", "<p>x".repeat(1000))), "one tag with a long value");
        assert!(!too_much(&format!("{long}{}", "<p>x".repeat(10))));
        // tags that never end, and comments that end in odd ways
        assert!(!too_much(&"<b title=\"x".repeat(20_001)));
        let (plain, odd) = ("<p><b><i><p>x<p>x<p>x", "<p><b><i><!--><p>x<!-- --!><p>x<!--- ><p> --><p>x");
        assert_eq!((elements(plain), elements(odd)), (6, 6));
    }
}
