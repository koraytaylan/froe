//! `XMLDTDScannerImpl` for the internal subset, with what
//! `XMLDTDProcessor` and `DTDGrammar` keep of it: element content types,
//! attribute defaults and entities. External subsets and external
//! parameter entities are never read (Tika turns them off).

use std::rc::Rc;

use super::chars;
use super::state::{
    AttributeDecl, ELEMENT_ATTRIBUTE_LIMIT, EntityDecl, EntityHandler, NameType, Parser,
};
use super::{Error, Result};

/// Maximum cumulative bytes stored across DTD `<!ATTLIST>` default values.
const MAX_DTD_DEFAULT_BYTES: usize = 8 * 1024 * 1024;

fn fatal<T>(key: &str) -> Result<T> {
    Err(Error::Fatal(key.to_owned()))
}

impl Parser<'_, '_> {
    /// `scanDTDInternalSubset(true, standalone, false)`.
    pub(super) fn scan_dtd_internal_subset(&mut self) -> Result<()> {
        self.in_dtd = true;
        self.entity_handler = EntityHandler::Dtd;
        self.dtd_markup_depth = 0;
        self.dtd_entity_depth = 0;
        self.pe_stack.clear();
        self.scan_decls()?;
        // fLimitAnalyzer.reset(GENERAL_ENTITY_SIZE_LIMIT / TOTAL_ENTITY_SIZE_LIMIT)
        self.limits.total_entity_size = 0;
        Ok(())
    }

    /// `XMLEntityHandler.startEntity` of the DTD scanner.
    pub(super) fn dtd_start_entity(&mut self, name: &str) {
        self.dtd_entity_depth += 1;
        if name.starts_with('%') {
            self.pe_stack.push(self.dtd_markup_depth);
        }
    }

    /// `XMLEntityHandler.endEntity` of the DTD scanner.
    pub(super) fn dtd_end_entity(&mut self, name: &str, last: bool) -> Result<()> {
        if self.dtd_entity_depth > 0 {
            self.dtd_entity_depth -= 1;
        }
        if name.starts_with('%') {
            let start = self.pe_stack.pop().unwrap_or(0);
            if start == 0 && start < self.dtd_markup_depth {
                return fatal("ILL_FORMED_PARAMETER_ENTITY_WHEN_USED_IN_DECL");
            }
        }
        if last && self.dtd_markup_depth != 0 {
            return Err(Error::Eof);
        }
        Ok(())
    }

    /// `startPE(name, literal)`.
    fn start_pe(&mut self, name: &str, literal: bool) -> Result<()> {
        self.start_entity(false, &format!("%{name}"), literal)
    }

    /// `skipSeparator(spaceRequired, lookForPERefs)`; inside declarations
    /// of the internal subset parameter entities are not looked for.
    fn skip_separator(&mut self, space_required: bool, look_for_pe_refs: bool) -> Result<bool> {
        let depth = self.pe_stack.len();
        let saw_space = self.skip_spaces()?;
        if !look_for_pe_refs || !self.skip_char(b'%', Some(NameType::Reference))? {
            return Ok(!space_required || saw_space || depth != self.pe_stack.len());
        }
        loop {
            let Some(name) = self.scan_name(NameType::Entity)? else {
                return fatal("NameRequiredInPEReference");
            };
            if !self.skip_char(b';', Some(NameType::Reference))? {
                return fatal("SemicolonRequiredInPEReference");
            }
            self.start_pe(&name, false)?;
            self.skip_spaces()?;
            if !self.skip_char(b'%', Some(NameType::Reference))? {
                return Ok(true);
            }
        }
    }

    /// `scanDecls(true)` until the `]` that ends the internal subset.
    fn scan_decls(&mut self) -> Result<()> {
        self.skip_separator(false, true)?;
        loop {
            if self.skip_char(b'<', None)? {
                self.dtd_markup_depth += 1;
                if self.skip_char(b'?', None)? {
                    self.scan_pi()?;
                    self.dtd_markup_depth -= 1;
                } else if self.skip_char(b'!', None)? {
                    if self.skip_char(b'-', None)? {
                        if !self.skip_char(b'-', None)? {
                            return fatal("MSG_MARKUP_NOT_RECOGNIZED_IN_DTD");
                        }
                        self.scan_comment_text()?;
                        self.dtd_markup_depth -= 1;
                    } else if self.skip_string("ELEMENT")? {
                        self.scan_element_decl()?;
                    } else if self.skip_string("ATTLIST")? {
                        self.scan_attlist_decl()?;
                    } else if self.skip_string("ENTITY")? {
                        self.scan_entity_decl()?;
                    } else if self.skip_string("NOTATION")? {
                        self.scan_notation_decl()?;
                    } else {
                        // `<![` is only a conditional section outside the
                        // internal subset.
                        self.skip_char(b'[', None)?;
                        return fatal("MSG_MARKUP_NOT_RECOGNIZED_IN_DTD");
                    }
                } else {
                    return fatal("MSG_MARKUP_NOT_RECOGNIZED_IN_DTD");
                }
            } else if self.peek_char()? == i32::from(b']') {
                return Ok(());
            } else if !self.skip_spaces()? {
                return fatal("MSG_MARKUP_NOT_RECOGNIZED_IN_DTD");
            }
            self.skip_separator(false, true)?;
        }
    }

    /// `scanElementDecl()`.
    fn scan_element_decl(&mut self) -> Result<()> {
        if !self.skip_separator(true, false)? {
            return fatal("MSG_SPACE_REQUIRED_BEFORE_ELEMENT_TYPE_IN_ELEMENTDECL");
        }
        let Some(name) = self.scan_name(NameType::ElementStart)? else {
            return fatal("MSG_ELEMENT_TYPE_REQUIRED_IN_ELEMENTDECL");
        };
        if !self.skip_separator(true, false)? {
            return fatal("MSG_SPACE_REQUIRED_BEFORE_CONTENTSPEC_IN_ELEMENTDECL");
        }
        let model = if self.skip_string("EMPTY")? {
            "EMPTY".to_owned()
        } else if self.skip_string("ANY")? {
            "ANY".to_owned()
        } else {
            if !self.skip_char(b'(', None)? {
                return fatal("MSG_OPEN_PAREN_OR_ELEMENT_TYPE_REQUIRED_IN_CHILDREN");
            }
            let mut model = String::from("(");
            self.dtd_markup_depth += 1;
            self.skip_separator(false, false)?;
            if self.skip_string("#PCDATA")? {
                self.scan_mixed(&mut model)?;
            } else {
                self.scan_children(&mut model)?;
            }
            model
        };
        self.skip_separator(false, false)?;
        if !self.skip_char(b'>', None)? {
            return fatal("ElementDeclUnterminated");
        }
        self.dtd_markup_depth -= 1;
        self.element_decl(&name, &model);
        Ok(())
    }

    /// `scanMixed(elName)`.
    fn scan_mixed(&mut self, model: &mut String) -> Result<()> {
        model.push_str("#PCDATA");
        self.skip_separator(false, false)?;
        let mut child = None;
        while self.skip_char(b'|', None)? {
            model.push('|');
            self.skip_separator(false, false)?;
            let Some(name) = self.scan_name(NameType::Entity)? else {
                return fatal("MSG_ELEMENT_TYPE_REQUIRED_IN_MIXED_CONTENT");
            };
            model.push_str(&name);
            child = Some(name);
            self.skip_separator(false, false)?;
        }
        if self.skip_string(")*")? {
            model.push_str(")*");
        } else if child.is_some() {
            return fatal("MixedContentUnterminated");
        } else if self.skip_char(b')', None)? {
            model.push(')');
        } else {
            return fatal("MSG_CLOSE_PAREN_REQUIRED_IN_CHILDREN");
        }
        self.dtd_markup_depth -= 1;
        Ok(())
    }

    /// `scanChildren(elName)`.
    fn scan_children(&mut self, model: &mut String) -> Result<()> {
        let mut stack = vec![0_u8];
        let mut current: u8 = 0;
        loop {
            if self.skip_char(b'(', None)? {
                self.dtd_markup_depth += 1;
                model.push('(');
                stack.push(current);
                current = 0;
                self.skip_separator(false, false)?;
                continue;
            }
            self.skip_separator(false, false)?;
            let Some(child) = self.scan_name(NameType::ElementStart)? else {
                return fatal("MSG_OPEN_PAREN_OR_ELEMENT_TYPE_REQUIRED_IN_CHILDREN");
            };
            model.push_str(&child);
            let c = self.peek_char()?;
            if c == i32::from(b'?') || c == i32::from(b'*') || c == i32::from(b'+') {
                self.scan_char(None)?;
                model.push(c as u8 as char);
            }
            loop {
                self.skip_separator(false, false)?;
                let c = self.peek_char()?;
                if c == i32::from(b',') && current != b'|' {
                    current = b',';
                    self.scan_char(None)?;
                    model.push(',');
                    break;
                } else if c == i32::from(b'|') && current != b',' {
                    current = b'|';
                    self.scan_char(None)?;
                    model.push('|');
                    break;
                } else if c != i32::from(b')') {
                    return fatal("MSG_CLOSE_PAREN_REQUIRED_IN_CHILDREN");
                }
                current = stack.pop().unwrap_or(0);
                if self.skip_string(")?")? {
                    model.push_str(")?");
                } else if self.skip_string(")+")? {
                    model.push_str(")+");
                } else if self.skip_string(")*")? {
                    model.push_str(")*");
                } else {
                    self.scan_char(None)?;
                    model.push(')');
                }
                self.dtd_markup_depth -= 1;
                if stack.is_empty() {
                    return Ok(());
                }
            }
            self.skip_separator(false, false)?;
        }
    }

    /// `DTDGrammar.elementDecl(name, contentModel)`.
    fn element_decl(&mut self, name: &str, model: &str) {
        let kind = if model == "EMPTY" {
            0
        } else if model == "ANY" {
            1
        } else if model.find("#PCDATA").is_some_and(|index| index > 0) {
            2
        } else {
            3
        };
        let grammar = self.grammar.get_or_insert_with(Default::default);
        let decl = grammar.entry(name.to_owned()).or_default();
        if decl.kind == -1 {
            decl.kind = kind;
        }
    }

    /// `scanAttlistDecl()`.
    fn scan_attlist_decl(&mut self) -> Result<()> {
        if !self.skip_separator(true, false)? {
            return fatal("MSG_SPACE_REQUIRED_BEFORE_ELEMENT_TYPE_IN_ATTLISTDECL");
        }
        let Some(element) = self.scan_name(NameType::ElementStart)? else {
            return fatal("MSG_ELEMENT_TYPE_REQUIRED_IN_ATTLISTDECL");
        };
        if !self.skip_separator(true, false)? {
            if self.skip_char(b'>', None)? {
                self.dtd_markup_depth -= 1;
                return Ok(());
            }
            return fatal("MSG_SPACE_REQUIRED_BEFORE_ATTRIBUTE_NAME_IN_ATTDEF");
        }
        while !self.skip_char(b'>', None)? {
            let Some(name) = self.scan_name(NameType::AttributeName)? else {
                return fatal("AttNameRequiredInAttDef");
            };
            if !self.skip_separator(true, false)? {
                return fatal("MSG_SPACE_REQUIRED_BEFORE_ATTTYPE_IN_ATTDEF");
            }
            let type_name = self.scan_att_type()?;
            if !self.skip_separator(true, false)? {
                return fatal("MSG_SPACE_REQUIRED_BEFORE_DEFAULTDECL_IN_ATTDEF");
            }
            let (default_type, default) = self.scan_att_default_decl()?;
            let default = match default_type {
                Some("#REQUIRED" | "#IMPLIED") => None,
                _ => Some(if type_name == "CDATA" {
                    default
                } else {
                    normalize_default_value(&default)
                }),
            };
            if let Some(ref units) = default {
                let bytes = units.len().saturating_mul(std::mem::size_of::<u16>());
                self.dtd_default_bytes = self.dtd_default_bytes.saturating_add(bytes);
                if self.dtd_default_bytes > MAX_DTD_DEFAULT_BYTES {
                    return Err(Error::Undecidable(
                        crate::tika::Undecidable::Heap,
                        "DTD attribute default values exceed memory limit".into(),
                    ));
                }
            }
            self.attribute_decl(
                &element,
                &name,
                type_name,
                default_type == Some("#REQUIRED"),
                default,
            )?;
            self.skip_separator(false, false)?;
        }
        self.dtd_markup_depth -= 1;
        Ok(())
    }

    /// `scanAttType(elName, atName)`: the type as `getAttributeTypeName`
    /// gives it.
    fn scan_att_type(&mut self) -> Result<&'static str> {
        for (keyword, name) in [
            ("CDATA", "CDATA"),
            ("IDREFS", "IDREFS"),
            ("IDREF", "IDREF"),
            ("ID", "ID"),
            ("ENTITY", "ENTITY"),
            ("ENTITIES", "ENTITIES"),
            ("NMTOKENS", "NMTOKENS"),
            ("NMTOKEN", "NMTOKEN"),
        ] {
            if self.skip_string(keyword)? {
                return Ok(name);
            }
        }
        if self.skip_string("NOTATION")? {
            if !self.skip_separator(true, false)? {
                return fatal("MSG_SPACE_REQUIRED_AFTER_NOTATION_IN_NOTATIONTYPE");
            }
            if self.scan_char(None)? != i32::from(b'(') {
                return fatal("MSG_OPEN_PAREN_REQUIRED_IN_NOTATIONTYPE");
            }
            self.dtd_markup_depth += 1;
            loop {
                self.skip_separator(false, false)?;
                if self.scan_name(NameType::AttributeName)?.is_none() {
                    return fatal("MSG_NAME_REQUIRED_IN_NOTATIONTYPE");
                }
                self.skip_separator(false, false)?;
                let c = self.scan_char(None)?;
                if c != i32::from(b'|') {
                    if c != i32::from(b')') {
                        return fatal("NotationTypeUnterminated");
                    }
                    break;
                }
            }
            self.dtd_markup_depth -= 1;
            return Ok("NOTATION");
        }
        if self.scan_char(None)? != i32::from(b'(') {
            return fatal("AttTypeRequiredInAttDef");
        }
        self.dtd_markup_depth += 1;
        loop {
            self.skip_separator(false, false)?;
            if self.scan_nmtoken()?.is_none() {
                return fatal("MSG_NMTOKEN_REQUIRED_IN_ENUMERATION");
            }
            self.skip_separator(false, false)?;
            let c = self.scan_char(None)?;
            if c != i32::from(b'|') {
                if c != i32::from(b')') {
                    return fatal("EnumerationUnterminated");
                }
                break;
            }
        }
        self.dtd_markup_depth -= 1;
        Ok("ENUMERATION")
    }

    /// `scanAttDefaultDecl(...)`: the default type and value.
    fn scan_att_default_decl(&mut self) -> Result<(Option<&'static str>, Vec<u16>)> {
        if self.skip_string("#REQUIRED")? {
            return Ok((Some("#REQUIRED"), Vec::new()));
        }
        if self.skip_string("#IMPLIED")? {
            return Ok((Some("#IMPLIED"), Vec::new()));
        }
        let mut default_type = None;
        if self.skip_string("#FIXED")? {
            default_type = Some("#FIXED");
            if !self.skip_separator(true, false)? {
                return fatal("MSG_SPACE_REQUIRED_AFTER_FIXED_IN_DEFAULTDECL");
            }
        }
        let check_entities = !self.standalone && self.seen_external_pe;
        let value = self.scan_attribute_value(check_entities, false)?;
        Ok((default_type, value))
    }

    /// `DTDGrammar.attributeDecl(...)`: the first definition wins.
    fn attribute_decl(
        &mut self,
        element: &str,
        name: &str,
        type_name: &'static str,
        required: bool,
        default: Option<Vec<u16>>,
    ) -> Result<()> {
        let grammar = self.grammar.get_or_insert_with(Default::default);
        let decl = grammar.entry(element.to_owned()).or_default();
        if decl.attribute_index.contains_key(name) {
            return Ok(());
        }
        if decl.attributes.len() >= ELEMENT_ATTRIBUTE_LIMIT {
            return fatal("ElementAttributeLimit");
        }
        let index = decl.attributes.len();
        decl.attribute_index.insert(name.to_owned(), index);
        decl.attributes.push(AttributeDecl {
            name: name.to_owned(),
            type_name,
            required,
            default,
        });
        Ok(())
    }

    /// `scanEntityDecl()`.
    fn scan_entity_decl(&mut self) -> Result<()> {
        let is_pe;
        if self.skip_spaces()? {
            if !self.skip_char(b'%', Some(NameType::Reference))? {
                is_pe = false;
            } else if self.skip_separator(true, false)? {
                is_pe = true;
            } else {
                return fatal("MSG_SPACE_REQUIRED_BEFORE_ENTITY_NAME_IN_ENTITYDECL");
            }
        } else {
            return fatal("MSG_SPACE_REQUIRED_BEFORE_ENTITY_NAME_IN_ENTITYDECL");
        }
        let Some(name) = self.scan_name(NameType::Entity)? else {
            return fatal("MSG_ENTITY_NAME_REQUIRED_IN_ENTITYDECL");
        };
        if !self.skip_separator(true, false)? {
            return fatal("MSG_SPACE_REQUIRED_AFTER_ENTITY_NAME_IN_ENTITYDECL");
        }
        let (system_id, _) = self.scan_external_id(false)?;
        if is_pe && system_id.is_some() {
            self.seen_external_pe = true;
        }
        let saw_space = self.skip_separator(true, false)?;
        let mut unparsed = false;
        if !is_pe && self.skip_string("NDATA")? {
            if !saw_space {
                return fatal("MSG_SPACE_REQUIRED_BEFORE_NDATA_IN_UNPARSED_ENTITYDECL");
            }
            if !self.skip_separator(true, false)? {
                return fatal("MSG_SPACE_REQUIRED_BEFORE_NOTATION_NAME_IN_UNPARSED_ENTITYDECL");
            }
            if self.scan_name(NameType::Notation)?.is_none() {
                return fatal("MSG_NOTATION_NAME_REQUIRED_FOR_UNPARSED_ENTITYDECL");
            }
            unparsed = true;
        }
        let mut value = Vec::new();
        if system_id.is_none() {
            value = self.scan_entity_value(&name, is_pe)?;
        }
        self.skip_separator(false, false)?;
        if !self.skip_char(b'>', None)? {
            return fatal("EntityDeclUnterminated");
        }
        self.dtd_markup_depth -= 1;
        let key = if is_pe { format!("%{name}") } else { name };
        let decl = if system_id.is_some() {
            EntityDecl::External { unparsed }
        } else {
            EntityDecl::Internal(Rc::from(value))
        };
        self.entities.entry(key).or_insert(decl);
        Ok(())
    }

    /// `scanEntityValue(entityName, isPEDecl, value, nonNormalizedValue)`.
    fn scan_entity_value(&mut self, name: &str, is_pe: bool) -> Result<Vec<u16>> {
        let quote = self.scan_char(None)?;
        if quote != i32::from(b'\'') && quote != i32::from(b'"') {
            return fatal("OpenQuoteMissingInDecl");
        }
        let entity_depth = self.dtd_entity_depth;
        let (literal, c, _) = self.scan_literal(quote, false)?;
        let value = if c == quote {
            self.check_declared_entity_limit(is_pe, name, literal.len())?;
            literal
        } else {
            let mut buffer: Vec<u16> = Vec::new();
            let mut literal = literal;
            loop {
                let mut count_char = 0;
                let offset = buffer.len();
                buffer.extend_from_slice(&literal);
                if self.skip_char(b'&', Some(NameType::Reference))? {
                    if self.skip_char(b'#', Some(NameType::Reference))? {
                        self.scan_char_reference_value(&mut buffer)?;
                    } else {
                        buffer.push(u16::from(b'&'));
                        let Some(reference) = self.scan_name(NameType::Reference)? else {
                            return fatal("NameRequiredInReference");
                        };
                        buffer.extend(reference.encode_utf16());
                        if !self.skip_char(b';', Some(NameType::Reference))? {
                            return fatal("SemicolonRequiredInReference");
                        }
                        buffer.push(u16::from(b';'));
                    }
                } else if self.skip_char(b'%', Some(NameType::Reference))? {
                    if self.scan_name(NameType::Reference)?.is_none() {
                        return fatal("NameRequiredInPEReference");
                    }
                    if !self.skip_char(b';', Some(NameType::Reference))? {
                        return fatal("SemicolonRequiredInPEReference");
                    }
                    return fatal("PEReferenceWithinMarkup");
                } else {
                    let c = self.peek_char()?;
                    if chars::is_high_surrogate(c) {
                        // Only the non-normalized value gets the pair.
                        count_char += 1;
                        let mut ignored = Vec::new();
                        self.scan_surrogates(&mut ignored)?;
                    } else if self.is_invalid_literal(c) {
                        return fatal("InvalidCharInLiteral");
                    } else if c != quote || entity_depth != self.dtd_entity_depth {
                        buffer.push(c as u16);
                        self.scan_char(None)?;
                    }
                }
                self.check_declared_entity_limit(is_pe, name, buffer.len() - offset + count_char)?;
                let (next, c, _) = self.scan_literal(quote, false)?;
                literal = next;
                if c == quote {
                    break;
                }
            }
            self.check_declared_entity_limit(is_pe, name, literal.len())?;
            buffer.extend_from_slice(&literal);
            buffer
        };
        if !self.skip_char(quote as u8, None)? {
            return fatal("CloseQuoteMissingInDecl");
        }
        Ok(value)
    }

    /// `scanNotationDecl()`.
    fn scan_notation_decl(&mut self) -> Result<()> {
        if !self.skip_separator(true, false)? {
            return fatal("MSG_SPACE_REQUIRED_BEFORE_NOTATION_NAME_IN_NOTATIONDECL");
        }
        if self.scan_name(NameType::Notation)?.is_none() {
            return fatal("MSG_NOTATION_NAME_REQUIRED_IN_NOTATIONDECL");
        }
        if !self.skip_separator(true, false)? {
            return fatal("MSG_SPACE_REQUIRED_AFTER_NOTATION_NAME_IN_NOTATIONDECL");
        }
        let (system_id, public_id) = self.scan_external_id(true)?;
        if system_id.is_none() && public_id.is_none() {
            return fatal("ExternalIDorPublicIDRequired");
        }
        self.skip_separator(false, false)?;
        if !self.skip_char(b'>', None)? {
            return fatal("NotationDeclUnterminated");
        }
        self.dtd_markup_depth -= 1;
        Ok(())
    }
}

/// `XMLDTDProcessor.normalizeDefaultAttrValue`, with `XMLString.toString`
/// of the (possibly negative) length it leaves.
fn normalize_default_value(value: &[u16]) -> Vec<u16> {
    let space = u16::from(b' ');
    let mut skip_space = true;
    let mut out: Vec<u16> = Vec::with_capacity(value.len());
    for &c in value {
        if c == space {
            if !skip_space {
                out.push(space);
                skip_space = true;
            }
        } else {
            out.push(c);
            skip_space = false;
        }
    }
    if out.len() != value.len() && skip_space {
        out.pop();
    }
    out
}
