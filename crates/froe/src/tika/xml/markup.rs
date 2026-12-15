//! `XMLScanner`: the markup both the document and the DTD scanner read —
//! the XML declaration, processing instructions, comments, attribute
//! values, character references and external IDs.

use super::chars;
use super::state::{NameType, Parser};
use super::{Error, Result};

/// `"?>"`.
const PI_END: [u16; 2] = [b'?' as u16, b'>' as u16];
/// `"--"`.
const COMMENT_END: [u16; 2] = [b'-' as u16, b'-' as u16];

fn fatal<T>(key: &str) -> Result<T> {
    Err(Error::Fatal(key.to_owned()))
}

/// `(version, encoding, standalone)` of an XML or text declaration.
pub(super) type Declaration = (Option<String>, Option<String>, Option<String>);

impl Parser<'_, '_> {
    /// `fEntityDepth` of the scanner at work.
    fn scanner_entity_depth(&self) -> usize {
        if self.in_dtd {
            self.dtd_entity_depth
        } else {
            self.entity_depth
        }
    }

    /// `scanXMLDeclOrTextDecl(scanningTextDecl, values)`.
    #[allow(
        clippy::too_many_lines,
        reason = "one Java method, kept whole so its error order can be compared"
    )]
    pub(super) fn scan_xml_decl(&mut self, text_decl: bool) -> Result<Declaration> {
        let mut version = None;
        let mut encoding = None;
        let mut standalone = None;
        let mut state = 0;
        let mut data_found = false;
        let mut saw_space = self.skip_spaces()?;
        let literal = self.cur()?.literal;
        self.cur_mut()?.literal = false;
        while self.peek_char()? != i32::from(b'?') {
            data_found = true;
            let (name, value) = self.scan_pseudo_attribute(text_decl)?;
            let value = String::from_utf16_lossy(&value);
            match state {
                0 => match name {
                    "version" => {
                        if !saw_space {
                            return fatal("SpaceRequiredBeforeVersionInXMLDecl");
                        }
                        state = 1;
                        if value != "1.0" && value != "1.1" {
                            return fatal("VersionNotSupported");
                        }
                        version = Some(value);
                    }
                    "encoding" => {
                        if !text_decl {
                            return fatal("VersionInfoRequired");
                        }
                        if !saw_space {
                            return fatal("SpaceRequiredBeforeEncodingInTextDecl");
                        }
                        encoding = Some(value);
                        state = if text_decl { 3 } else { 2 };
                    }
                    _ => {
                        return fatal(if text_decl {
                            "EncodingDeclRequired"
                        } else {
                            "VersionInfoRequired"
                        });
                    }
                },
                1 => {
                    if name == "encoding" {
                        if !saw_space {
                            return fatal("SpaceRequiredBeforeEncodingInXMLDecl");
                        }
                        encoding = Some(value);
                        state = if text_decl { 3 } else { 2 };
                    } else if !text_decl && name == "standalone" {
                        if !saw_space {
                            return fatal("SpaceRequiredBeforeStandalone");
                        }
                        state = 3;
                        if value != "yes" && value != "no" {
                            return fatal("SDDeclInvalid");
                        }
                        standalone = Some(value);
                    } else {
                        return fatal("EncodingDeclRequired");
                    }
                }
                2 => {
                    if name == "standalone" {
                        if !saw_space {
                            return fatal("SpaceRequiredBeforeStandalone");
                        }
                        state = 3;
                        if value != "yes" && value != "no" {
                            return fatal("SDDeclInvalid");
                        }
                        standalone = Some(value);
                    } else {
                        return fatal("SDDeclNameInvalid");
                    }
                }
                _ => return fatal("NoMorePseudoAttributes"),
            }
            saw_space = self.skip_spaces()?;
        }
        if literal {
            self.cur_mut()?.literal = true;
        }
        if text_decl && state != 3 {
            return fatal("MorePseudoAttributes");
        }
        if text_decl {
            if !data_found && encoding.is_none() {
                return fatal("EncodingDeclRequired");
            }
        } else if !data_found && version.is_none() {
            return fatal("VersionInfoRequired");
        }
        if !self.skip_char(b'?', None)? || !self.skip_char(b'>', None)? {
            return fatal("XMLDeclUnterminated");
        }
        Ok((version, encoding, standalone))
    }

    /// `scanPseudoAttribute(scanningTextDecl, value)`.
    fn scan_pseudo_attribute(&mut self, text_decl: bool) -> Result<(&'static str, Vec<u16>)> {
        let name = match u8::try_from(self.peek_char()?).unwrap_or(0) {
            b'v' if self.skip_string("version")? => "version",
            b'e' if self.skip_string("encoding")? => "encoding",
            b's' if self.skip_string("standalone")? => "standalone",
            _ => return fatal("PseudoAttrNameExpected"),
        };
        self.skip_spaces()?;
        if !self.skip_char(b'=', None)? {
            return fatal(if text_decl {
                "EqRequiredInTextDecl"
            } else {
                "EqRequiredInXMLDecl"
            });
        }
        self.skip_spaces()?;
        let quote = self.peek_char()?;
        if quote != i32::from(b'\'') && quote != i32::from(b'"') {
            return fatal("QuoteRequiredInXMLDecl");
        }
        self.scan_char(Some(NameType::Attribute))?;
        let (mut value, mut c, _) = self.scan_literal(quote, false)?;
        if c != quote {
            let mut buffer = Vec::new();
            loop {
                buffer.extend_from_slice(&value);
                if c != -1 {
                    if b"&%<]".iter().any(|b| c == i32::from(*b)) {
                        let scanned = self.scan_char(Some(NameType::Attribute))?;
                        buffer.push(scanned as u16);
                    } else if chars::is_high_surrogate(c) {
                        self.scan_surrogates(&mut buffer)?;
                    } else if self.is_invalid_literal(c) {
                        return fatal("InvalidCharInXMLDecl");
                    }
                }
                (value, c, _) = self.scan_literal(quote, false)?;
                if c == quote {
                    break;
                }
            }
            buffer.extend_from_slice(&value);
            value = buffer;
        }
        if !self.skip_char(quote as u8, None)? {
            return fatal("CloseQuoteMissingInXMLDecl");
        }
        Ok((name, value))
    }

    /// `scanPI(data)`: the target and data.
    pub(super) fn scan_pi(&mut self) -> Result<(String, Vec<u16>)> {
        let Some(target) = self.scan_name(NameType::Pi)? else {
            return fatal("PITargetRequired");
        };
        let data = self.scan_pi_data(&target)?;
        Ok((target, data))
    }

    /// `XMLScanner.scanPIData(target, data)`.
    pub(super) fn scan_pi_data(&mut self, target: &str) -> Result<Vec<u16>> {
        let mut data = Vec::new();
        if target.len() == 3 && target.eq_ignore_ascii_case("xml") {
            return fatal("ReservedPITarget");
        }
        if !self.skip_spaces()? {
            if self.skip_string("?>")? {
                return Ok(data);
            }
            return fatal("SpaceRequiredInPI");
        }
        if self.scan_data(&PI_END, &mut data)? {
            loop {
                let c = self.peek_char()?;
                if c != -1 {
                    if chars::is_high_surrogate(c) {
                        self.scan_surrogates(&mut data)?;
                    } else if self.is_invalid_literal(c) {
                        return fatal("InvalidCharInPI");
                    }
                }
                if !self.scan_data(&PI_END, &mut data)? {
                    break;
                }
            }
        }
        Ok(data)
    }

    /// `scanComment(text)`.
    pub(super) fn scan_comment_text(&mut self) -> Result<Vec<u16>> {
        let mut text = Vec::new();
        while self.scan_data(&COMMENT_END, &mut text)? {
            let c = self.peek_char()?;
            if c != -1 {
                if chars::is_high_surrogate(c) {
                    self.scan_surrogates(&mut text)?;
                } else if self.is_invalid_literal(c) {
                    return fatal("InvalidCharInComment");
                }
            }
        }
        if !self.skip_char(b'>', Some(NameType::Comment))? {
            return fatal("DashDashInComment");
        }
        Ok(text)
    }

    /// `normalizeWhitespace(value)` on a literal that started at `start`.
    fn normalize_whitespace(&self, value: &mut [u16], start: usize) {
        if self.xml11 {
            Self::normalize_all_whitespace(value, 0);
            return;
        }
        for &position in &self.white_space {
            if let Some(index) = position.checked_sub(start)
                && index < value.len()
            {
                value[index] = u16::from(b' ');
            }
        }
    }

    /// `scanAttributeValue(value, nonNormalized, atName, attributes, ...,
    /// checkEntities, eleName, isNSURI)`.
    pub(super) fn scan_attribute_value(
        &mut self,
        check_entities: bool,
        is_ns_uri: bool,
    ) -> Result<Vec<u16>> {
        let quote = self.peek_char()?;
        if quote != i32::from(b'\'') && quote != i32::from(b'"') {
            return fatal("OpenQuoteExpected");
        }
        self.scan_char(Some(NameType::Attribute))?;
        let entity_depth = self.scanner_entity_depth();
        let (mut value, mut c, start) = self.scan_literal(quote, is_ns_uri)?;
        if !self.white_space.is_empty() {
            self.normalize_whitespace(&mut value, start);
        }
        if c == quote {
            return self.close_attribute_value(quote, value);
        }
        self.scanning_attribute = true;
        let mut buffer = Vec::new();
        loop {
            buffer.extend_from_slice(&value);
            if c == i32::from(b'&') {
                self.skip_char(b'&', Some(NameType::Reference))?;
                if self.skip_char(b'#', Some(NameType::Reference))? {
                    self.scan_char_reference_value(&mut buffer)?;
                } else {
                    let Some(name) = self.scan_name(NameType::Entity)? else {
                        return fatal("NameRequiredInReference");
                    };
                    if !self.skip_char(b';', Some(NameType::Reference))? {
                        return fatal("SemicolonRequiredInReference");
                    }
                    if self.resolve_character(&name, &mut buffer)? {
                        let entity = self.cur()?.name.clone();
                        self.check_declared_entity_limit(false, &entity, 1)?;
                    } else if matches!(
                        self.entities.get(&name),
                        Some(super::state::EntityDecl::External { .. })
                    ) {
                        return fatal("ReferenceToExternalEntity");
                    } else {
                        if !self.entities.contains_key(&name) && !check_entities {
                            return fatal("EntityNotDeclared");
                        }
                        self.start_entity(true, &name, true)?;
                    }
                }
            } else if c == i32::from(b'<') {
                return fatal("LessthanInAttValue");
            } else if c == i32::from(b'%') || c == i32::from(b']') {
                self.scan_char(None)?;
                buffer.push(c as u16);
            } else if c != -1 && chars::is_high_surrogate(c) {
                let mut pair = Vec::new();
                if self.scan_surrogates(&mut pair)? {
                    buffer.extend_from_slice(&pair);
                }
            } else if c != -1 && self.is_invalid_literal(c) {
                return fatal("InvalidCharInAttValue");
            }
            let start;
            (value, c, start) = self.scan_literal(quote, is_ns_uri)?;
            if !self.white_space.is_empty() {
                self.normalize_whitespace(&mut value, start);
            }
            if c == quote && entity_depth == self.scanner_entity_depth() {
                break;
            }
        }
        buffer.extend_from_slice(&value);
        self.scanning_attribute = false;
        self.close_attribute_value(quote, buffer)
    }

    /// The closing quote of `scanAttributeValue`.
    fn close_attribute_value(&mut self, quote: i32, value: Vec<u16>) -> Result<Vec<u16>> {
        let close = self.scan_char(Some(NameType::Attribute))?;
        if close != quote {
            return fatal("CloseQuoteExpected");
        }
        Ok(value)
    }

    /// `resolveCharacter(entityName, stringBuffer)`.
    pub(super) fn resolve_character(&mut self, name: &str, buffer: &mut Vec<u16>) -> Result<bool> {
        let c = match name {
            "amp" => b'&',
            "apos" => b'\'',
            "lt" => b'<',
            "gt" => b'>',
            "quot" => b'"',
            _ => return Ok(false),
        };
        if c == b'>' || c == b'"' {
            let entity = self.cur()?.name.clone();
            self.check_declared_entity_limit(false, &entity, 1)?;
        }
        buffer.push(u16::from(c));
        Ok(true)
    }

    /// `scanExternalID(identifiers, optionalSystemId)`: `(systemId,
    /// publicId)`.
    pub(super) fn scan_external_id(
        &mut self,
        optional_system_id: bool,
    ) -> Result<(Option<String>, Option<String>)> {
        let mut public_id = None;
        if self.skip_string("PUBLIC")? {
            if !self.skip_spaces()? {
                return fatal("SpaceRequiredAfterPUBLIC");
            }
            public_id = Some(self.scan_pubid_literal()?);
            if !self.skip_spaces()? && !optional_system_id {
                return fatal("SpaceRequiredBetweenPublicAndSystem");
            }
        }
        let mut system_id = None;
        if public_id.is_some() || self.skip_string("SYSTEM")? {
            if public_id.is_none() && !self.skip_spaces()? {
                return fatal("SpaceRequiredAfterSYSTEM");
            }
            let quote = self.peek_char()?;
            if quote != i32::from(b'\'') && quote != i32::from(b'"') {
                if public_id.is_some() && optional_system_id {
                    return Ok((None, public_id));
                }
                return fatal("QuoteRequiredInSystemID");
            }
            self.scan_char(None)?;
            let (mut ident, c, _) = self.scan_literal(quote, false)?;
            if c != quote {
                let mut buffer = Vec::new();
                loop {
                    buffer.extend_from_slice(&ident);
                    let c = self.peek_char()?;
                    if b"<&%]".iter().any(|b| c == i32::from(*b)) {
                        let scanned = self.scan_char(None)?;
                        buffer.push(scanned as u16);
                    } else if c != -1 && chars::is_high_surrogate(c) {
                        self.scan_surrogates(&mut buffer)?;
                    } else if c != -1 && self.is_invalid_literal(c) {
                        return fatal("InvalidCharInSystemID");
                    }
                    let (next, c, _) = self.scan_literal(quote, false)?;
                    ident = next;
                    if c == quote {
                        break;
                    }
                }
                buffer.extend_from_slice(&ident);
                ident = buffer;
            }
            system_id = Some(String::from_utf16_lossy(&ident));
            if !self.skip_char(quote as u8, None)? {
                return fatal("SystemIDUnterminated");
            }
        }
        Ok((system_id, public_id))
    }

    /// `scanPubidLiteral(literal)`.
    fn scan_pubid_literal(&mut self) -> Result<String> {
        let quote = self.scan_char(None)?;
        if quote != i32::from(b'\'') && quote != i32::from(b'"') {
            return fatal("QuoteRequiredInPublicID");
        }
        let mut buffer: Vec<u16> = Vec::new();
        let mut skip_space = true;
        loop {
            let c = self.scan_char(None)?;
            if c == i32::from(b' ')
                || c == i32::from(b'\n')
                || c == i32::from(b'\r')
                || (self.xml11 && (c == 0x85 || c == 0x2028))
            {
                if !skip_space {
                    buffer.push(u16::from(b' '));
                    skip_space = true;
                }
            } else if c == quote {
                if skip_space && buffer.pop().is_none() {
                    return Err(Error::Runtime(
                        "StringIndexOutOfBoundsException: an empty public ID".into(),
                    ));
                }
                return Ok(String::from_utf16_lossy(&buffer));
            } else if chars::is_pubid(c) {
                buffer.push(c as u16);
                skip_space = false;
            } else {
                return fatal("InvalidCharInPublicID");
            }
        }
    }

    /// `scanCharReferenceValue(buf, null)`: appends the character and
    /// returns its value.
    pub(super) fn scan_char_reference_value(&mut self, buffer: &mut Vec<u16>) -> Result<i32> {
        let initial = buffer.len();
        let hex = self.skip_char(b'x', Some(NameType::Reference))?;
        let mut digits = String::new();
        let is_digit = |c: i32| {
            u8::try_from(c).is_ok_and(|b| {
                if hex {
                    b.is_ascii_hexdigit()
                } else {
                    b.is_ascii_digit()
                }
            })
        };
        let c = self.peek_char()?;
        if is_digit(c) {
            self.scan_char(Some(NameType::Reference))?;
            digits.push(c as u8 as char);
            loop {
                let c = self.peek_char()?;
                if !is_digit(c) {
                    break;
                }
                self.scan_char(Some(NameType::Reference))?;
                digits.push(c as u8 as char);
            }
        } else {
            return fatal(if hex {
                "HexdigitRequiredInCharRef"
            } else {
                "DigitRequiredInCharRef"
            });
        }
        if !self.skip_char(b';', Some(NameType::Reference))? {
            return fatal("SemicolonRequiredInCharRef");
        }
        let value = match i32::from_str_radix(&digits, if hex { 16 } else { 10 }) {
            Ok(value) if !self.is_invalid_char(value) => value,
            _ => return fatal("InvalidCharRef"),
        };
        if chars::is_supplemental(value) {
            let offset = value - 0x10000;
            buffer.push((0xD800 + (offset >> 10)) as u16);
            buffer.push((0xDC00 + (offset & 0x3FF)) as u16);
        } else {
            buffer.push(value as u16);
        }
        if self.cur()?.is_ge {
            let entity = self.cur()?.name.clone();
            self.check_declared_entity_limit(false, &entity, buffer.len() - initial)?;
        }
        Ok(value)
    }

    /// `scanSurrogates(buf)`.
    pub(super) fn scan_surrogates(&mut self, buffer: &mut Vec<u16>) -> Result<bool> {
        let high = self.scan_char(None)?;
        let low = self.peek_char()?;
        if !chars::is_low_surrogate(low) {
            return fatal("InvalidCharInContent");
        }
        self.scan_char(None)?;
        let c = ((high - 0xD800) << 10) + (low - 0xDC00) + 0x10000;
        if self.is_invalid_char(c) {
            return fatal("InvalidCharInContent");
        }
        buffer.push(high as u16);
        buffer.push(low as u16);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use crate::java_charset::JdkCharsets;
    use crate::tika::sink::Step;
    use crate::tika::xml::sax::{self, Attribute, ContentHandler};

    #[derive(Default)]
    struct RootRecorder {
        elements: Vec<String>,
    }

    impl ContentHandler for RootRecorder {
        fn start_element(&mut self, _: &str, _: &str, qname: &str, _: &[Attribute]) -> Step {
            self.elements.push(qname.to_owned());
            Ok(())
        }

        fn end_element(&mut self, _: &str, _: &str, _: &str) -> Step {
            Ok(())
        }

        fn characters(&mut self, _: &[u16]) -> Step {
            Ok(())
        }
    }

    #[test]
    fn system_id_accepts_supplementary_utf16_surrogates_in_xml10_and_xml11() {
        for xml in [
            "<?xml version=\"1.0\"?><!DOCTYPE r SYSTEM \"a\u{1F600}b\"><r/>",
            "<?xml version=\"1.1\"?><!DOCTYPE r SYSTEM \"a\u{1F600}b\"><r/>",
            "<!DOCTYPE r SYSTEM \"a\u{1F600}b\"><r/>",
        ] {
            let mut recorder = RootRecorder::default();
            let result = sax::parse(xml.as_bytes(), &mut recorder, &JdkCharsets);
            assert!(
                result.is_ok(),
                "expected clean parse for {xml}, got {result:?}"
            );
            assert_eq!(recorder.elements, vec!["r"]);
        }
    }
}
