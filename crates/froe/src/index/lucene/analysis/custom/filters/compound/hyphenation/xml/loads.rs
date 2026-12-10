//! When `XMLEntityScanner` loads, and how much each scan method carries
//! over: what `super::reads::Model` needs to place the reads.
//!
//! `peekChar`, `scanChar`, `skipChar` and `skipSpaces` load at the
//! buffer's end with nothing kept, but `scanChar` and `skipSpaces` keep a
//! line end that ends the buffer (and load at once). `scanName`,
//! `scanQName` and `scanNmtoken` keep the name so far, doubling the
//! buffer when it fills it. `scanContent` and `scanLiteral` load at their
//! start when one character is left, keeping it, and their
//! `normalizeNewlines` stops one short of the buffer's end, so a scan
//! continuing there loads. `scanData` keeps what is left when fewer
//! characters than its delimiter's remain. `skipString` (through
//! `arrangeCapacity`) loads after what the buffer holds, or first moves
//! the rest to its start when the string would not fit.

use super::XmlError;
use super::chars;
use super::input::Scanner;
use super::reads::Loaded;

/// `jdk.xml.maxXMLNameLimit` as the image's `jaxp.properties` sets it.
const NAME_LIMIT: usize = 1000;

/// A count as `MessageFormat` writes it: thousands grouped with commas.
fn grouped(count: usize) -> String {
    let digits = count.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// How the characters ahead meet a `scanData` delimiter.
enum Delimiter {
    /// All of it.
    Found,
    /// A start of it running to the buffer's end.
    Cut,
    /// Not it: the unit at this offset differs.
    Absent(usize),
}

/// The scan method in progress, for what a load at the buffer's end keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Scan {
    /// `peekChar`, `scanChar`, `skipChar`, `skipSpaces`: nothing kept.
    Char,
    /// A name starting at this unit: the name so far kept.
    Name(usize),
    /// `scanContent`, `scanLiteral` and `scanData`, which load where the
    /// scanner calls the hooks below: at the buffer's end nothing kept.
    Text,
}

impl Scanner<'_> {
    /// Sets the scan method in progress, returning the one before.
    pub(super) fn set_scan(&self, scan: Scan) -> Scan {
        self.scan.replace(scan)
    }

    /// `checkLimit(MAX_NAME_LIMIT)`: a name (or a namespace URI read by
    /// one `scanLiteral`) of `length` characters past the image's
    /// `jdk.xml.maxXMLNameLimit`, fatal where the scanner stands or at
    /// `at` (the name's start, before its column is counted).
    pub(super) fn check_name_limit(
        &self,
        length: usize,
        at: Option<(i32, i32)>,
    ) -> Result<(), XmlError> {
        if length <= NAME_LIMIT {
            return Ok(());
        }
        let mut error = self.fatal(format!(
            "JAXP00010005: The length of entity \"{}\" is \"{}\" that exceeds the \"1,000\" limit set by \"jaxp.properties\".",
            self.entity_display_name(),
            grouped(length)
        ));
        if let (Some((line, column)), XmlError::Fatal(fatal)) = (at, &mut error) {
            fatal.line = line;
            fatal.column = column;
        }
        Err(error)
    }

    /// `checkBeforeLoad`: a name that has `length` characters (from its
    /// colon, once it has one) when it reaches the buffer's end, checked
    /// before the load. Every reader of the image is followed
    /// (`super::java_reads` for the JDK's); an entity without a model (an
    /// internal one, or a stand-in charset's) has no buffer end.
    pub(super) fn check_name_before_load(
        &self,
        length: usize,
        start: (i32, i32),
    ) -> Result<(), XmlError> {
        match self.at_buffer_end() {
            Some(true) => self.check_name_limit(length, Some(start)),
            Some(false) | None => Ok(()),
        }
    }

    /// The innermost entity's position in its units.
    pub(super) fn position(&self) -> usize {
        self.top_model().0
    }

    /// The units the innermost entity's buffer holds from the position,
    /// `None` when Xerces' readers do not read it.
    pub(super) fn buffered(&self) -> Option<usize> {
        let (at, model) = self.top_model();
        model.map(|model| model.borrow().end() - at)
    }

    /// A load keeping `offset` characters: whether more came; the reader's
    /// exception raised here.
    pub(super) fn load_keeping(&self, offset: usize) -> Result<bool, XmlError> {
        let (_, model) = self.top_model();
        let Some(model) = model else {
            return Ok(false);
        };
        let loaded = {
            let mut model = model.borrow_mut();
            model.load(offset)
        };
        self.raise(loaded)
    }

    /// What a load gives, raised.
    ///
    /// # Panics
    ///
    /// At a read past the bytes the image's data carries of a file, which
    /// no grammar makes. A partly carried file is read with `UTF8Reader`
    /// and holds no markup (`<`, `&`) up to its first malformed sequence or
    /// character XML forbids
    /// (`super::sweep::partly_carried_resources_hold_no_markup_before_their_stop`),
    /// so no grammar steers its parse: read as a general entity it is
    /// character data, in the DTD it is text the grammar does not reach
    /// into (`super::subset::EXTERNAL_TEXT`). Its parse in each of the six
    /// contexts a file is read in is the one
    /// `super::sweep::image_files_load_as_in_the_image` runs, and none
    /// reads past the carried bytes.
    pub(super) fn raise(&self, loaded: Loaded) -> Result<bool, XmlError> {
        match loaded {
            Loaded::More => Ok(true),
            Loaded::End => Ok(false),
            Loaded::Failed(message) => Err(self.decode_failure(&message)),
            Loaded::Refused(refusal) => Err(refusal.into()),
            Loaded::Truncated => unreachable!(
                "no parse reads past the bytes the image's data carries: {}",
                self.truncation()
            ),
            Loaded::Diverged {
                occurrence,
                bytes,
                units,
            } => {
                super::decode::remember(occurrence, &bytes, units);
                Err(XmlError::Rerun)
            }
        }
    }

    /// A load at the buffer's end, keeping what the scan in progress
    /// keeps: whether more came.
    pub(super) fn fill(&self) -> Result<bool, XmlError> {
        let (at, model) = self.top_model();
        let Some(model) = model else {
            return Ok(false);
        };
        let offset = match self.scan.get() {
            Scan::Name(start) if start <= at => {
                let kept = at - start;
                if kept == model.borrow().capacity() {
                    model.borrow_mut().grow();
                }
                kept
            }
            _ => 0,
        };
        self.load_keeping(offset)
    }

    /// `scanContent` and `scanLiteral` starting with one character left:
    /// it is kept and more loaded.
    pub(super) fn enter_text(&self) -> Result<(), XmlError> {
        match self.buffered() {
            Some(0) => {
                self.fill()?;
            }
            Some(1) => {
                self.load_keeping(1)?;
            }
            _ => {}
        }
        Ok(())
    }

    /// `arrangeCapacity(length)` for `skipString`: loads after what the
    /// buffer holds until `length` characters are there or the entity
    /// ends, first moving the rest to the start when they would not fit.
    pub(super) fn arrange(&self, length: usize) -> Result<(), XmlError> {
        loop {
            let (at, model) = self.top_model();
            let Some(model) = model else {
                return Ok(());
            };
            let count = {
                let mut model = model.borrow_mut();
                let remaining = model.end() - at;
                if remaining >= length {
                    return Ok(());
                }
                let position = model.count() - remaining;
                if model.capacity() - position < length {
                    model.shift(at);
                }
                model.count()
            };
            if !self.load_keeping(count)? {
                return Ok(());
            }
        }
    }

    /// `scanData` starting an iteration: at the buffer's end a load, and
    /// while fewer characters than the delimiter's are left (in XML 1.1, no
    /// more than the delimiter's), a load keeping them. Whether more than
    /// that are there.
    pub(super) fn data_start(&self, delimiter: usize) -> Result<bool, XmlError> {
        let length = if self.xml11 { delimiter + 1 } else { delimiter };
        loop {
            let Some(remaining) = self.buffered() else {
                return Ok(true);
            };
            if remaining >= length && remaining > 0 {
                return Ok(true);
            }
            if !self.load_keeping(remaining)? {
                return Ok(self.buffered().unwrap_or(0) >= length);
            }
        }
    }

    /// A line end `scanChar` or `skipSpaces` took as the buffer's last
    /// character: it is kept and more loaded at once, the reader's
    /// exception raised at the next use.
    pub(super) fn keep_line_end(&self) {
        if self.scan.get() != Scan::Char || self.buffered() != Some(0) {
            return;
        }
        let (_, model) = self.top_model();
        if let Some(model) = model {
            let mut model = model.borrow_mut();
            let loaded = model.load(1);
            model.defer(loaded);
        }
    }

    /// The buffer read again from its start.
    pub(super) fn rewind_buffer(&self) {
        if let (_, Some(model)) = self.top_model() {
            model.borrow_mut().rewound();
        }
    }

    /// `scanData(delimiter)` as comments, processing instructions and
    /// CDATA sections call it until it finds the delimiter: the data to
    /// it in `data`, the delimiter consumed; an invalid character's
    /// message made by `message` from its code.
    pub(super) fn scan_delimited(
        &mut self,
        delimiter: &str,
        data: &mut Vec<u16>,
        message: &dyn Fn(&str) -> String,
    ) -> Result<(), XmlError> {
        let previous = self.set_scan(Scan::Text);
        let result = self.scan_data_calls(delimiter, data, message);
        self.set_scan(previous);
        result
    }

    fn scan_data_calls(
        &mut self,
        delimiter: &str,
        data: &mut Vec<u16>,
        message: &dyn Fn(&str) -> String,
    ) -> Result<(), XmlError> {
        let delimiter: Vec<u16> = delimiter.encode_utf16().collect();
        loop {
            let whole = self.data_start(delimiter.len())?;
            if !whole && self.buffered().is_some_and(|left| left > 0) {
                // Fewer characters than the delimiter's left at the end:
                // taken as they are.
                while self.buffered().is_some_and(|left| left > 0) {
                    if let Some(unit) = self.advance() {
                        data.push(unit);
                    }
                }
                continue;
            }
            if self.peek()?.is_some() && self.line_end_here() && self.take_line_ends(data)? {
                continue;
            }
            let mut first = true;
            loop {
                if !first && self.buffered() == Some(0) {
                    break;
                }
                first = false;
                let unit = self.require()?;
                if self.line_end_here() {
                    break;
                }
                if unit == delimiter[0] {
                    match self.delimiter_here(&delimiter, whole) {
                        Delimiter::Found => {
                            for _ in 0..delimiter.len() {
                                self.advance();
                            }
                            return Ok(());
                        }
                        Delimiter::Cut => break,
                        // `XML11EntityScanner.scanData` steps back one
                        // character from a mismatch, keeping the start of
                        // the delimiter matched so far consumed.
                        Delimiter::Absent(offset) if self.xml11 && offset > 1 => {
                            data.extend((0..offset).filter_map(|_| self.advance()));
                            continue;
                        }
                        Delimiter::Absent(_) => {}
                    }
                }
                if !chars::is_valid_literal(unit, self.xml11) {
                    self.take_valid(data, message)?;
                    break;
                }
                self.advance();
                data.push(unit);
            }
        }
    }

    /// Whether the delimiter is ahead; one cut by the buffer's end only
    /// while the entity has more (`whole`).
    fn delimiter_here(&self, delimiter: &[u16], whole: bool) -> Delimiter {
        let ahead = self.buffered().filter(|_| whole);
        for (offset, &unit) in delimiter.iter().enumerate().skip(1) {
            if ahead == Some(offset) {
                return Delimiter::Cut;
            }
            if self.peek_at(offset) != Some(unit) {
                return Delimiter::Absent(offset);
            }
        }
        Delimiter::Found
    }

    /// What the version detector reads ahead of the scanner from the
    /// document's start: `skipString("<?xml")` loading after what the
    /// buffer holds, then a character a load up to unit `read`; an
    /// exception kept for where the scanner meets it, but raised at once
    /// from `skipString`'s loads.
    pub(super) fn detector_reads(&self, read: usize) -> Result<(), XmlError> {
        let (_, Some(model)) = self.top_model() else {
            return Ok(());
        };
        let loaded = {
            let mut model = model.borrow_mut();
            loop {
                if model.ended() || (model.end() >= 5 && model.end() >= read) {
                    return Ok(());
                }
                let opening = model.end() < 5;
                let offset = if opening { model.count() } else { 0 };
                let loaded = model.load(offset);
                if matches!(loaded, Loaded::More | Loaded::End) {
                    continue;
                }
                if !opening {
                    model.defer(loaded);
                    return Ok(());
                }
                break loaded;
            }
        };
        self.raise(loaded).map(|_| ())
    }
}
