//! The payload filters of Lucene 4.7.2 (`analysis/payloads/`): delimited
//! payloads with the float, integer and identity encoders, a fixed numeric
//! payload by type, the offsets as payload and the type as payload.

use super::super::arguments::Arguments;
use super::super::error::{AnalysisResult, JavaException};
use super::super::factory::TokenFilterFactory;
use super::super::java::{parse_float, trim};
use super::super::jdk_character::decimal_digit_value;
use super::super::resources::ResourceLoader;
use super::super::stream::{Attributes, TokenStream, delegate_to_input};
use super::super::version::Version;

/// The `org.apache.lucene.analysis.payloads` package.
const PACKAGE: &str = "org.apache.lucene.analysis.payloads.";

/// `PayloadHelper.encodeInt`: big-endian.
fn encode_int(value: i32) -> Vec<u8> {
    value.to_be_bytes().to_vec()
}

/// `PayloadHelper.encodeFloat`: `Float.floatToIntBits`, which makes every
/// NaN the canonical one.
fn encode_float(value: f32) -> Vec<u8> {
    let bits = if value.is_nan() {
        0x7fc0_0000
    } else {
        value.to_bits()
    };
    bits.to_be_bytes().to_vec()
}

/// `ArrayUtil.parseInt(chars, offset, length)`, radix 10, with its own
/// messages.
fn parse_int(units: &[u16]) -> Result<i32, JavaException> {
    if units.is_empty() {
        return Err(JavaException::number_format("chars length is 0"));
    }
    let negative = units[0] == u16::from(b'-');
    let digits = if negative { &units[1..] } else { units };
    if negative && digits.is_empty() {
        return Err(JavaException::number_format("can't convert to an int"));
    }
    let unable = || JavaException::number_format("Unable to parse");
    let max = i32::MIN / 10;
    let mut result: i32 = 0;
    for &unit in digits {
        let digit = decimal_digit_value(u32::from(unit)).ok_or_else(unable)?;
        if max > result {
            return Err(unable());
        }
        let next = result.wrapping_mul(10).wrapping_sub(i32::from(digit));
        if next > result {
            return Err(unable());
        }
        result = next;
    }
    if !negative {
        result = result.wrapping_neg();
        if result < 0 {
            return Err(unable());
        }
    }
    Ok(result)
}

/// `Charset.forName("UTF-8").encode(...)`: a lone surrogate becomes `?`.
fn encode_utf8_replacing(units: &[u16]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(units.len());
    for decoded in char::decode_utf16(units.iter().copied()) {
        let character = decoded.unwrap_or('?');
        let mut buffer = [0u8; 4];
        bytes.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
    }
    bytes
}

/// The `PayloadEncoder`s the bundle carries.
#[derive(Clone, Copy)]
enum Encoder {
    /// `FloatEncoder`.
    Float,
    /// `IntegerEncoder`.
    Integer,
    /// `IdentityEncoder`, UTF-8.
    Identity,
}

impl Encoder {
    /// `encoder.encode(buffer, offset, length)`.
    fn encode(self, units: &[u16]) -> AnalysisResult<Vec<u8>> {
        match self {
            Self::Float => {
                // An unpaired surrogate is never part of a float literal,
                // nor whitespace `trim` removes; the message quotes the
                // trimmed string.
                let Ok(text) = String::from_utf16(units) else {
                    let mut message: Vec<u16> = "For input string: \"".encode_utf16().collect();
                    message.extend_from_slice(trim(units));
                    message.push(u16::from(b'"'));
                    return Err(JavaException::with_units(
                        "java.lang.NumberFormatException",
                        &message,
                    )
                    .into());
                };
                Ok(encode_float(parse_float(&text)?))
            }
            Self::Integer => Ok(encode_int(parse_int(units)?)),
            Self::Identity => Ok(encode_utf8_replacing(units)),
        }
    }
}

/// The classes of the bundle that implement `PayloadEncoder`.
const ENCODERS: [&str; 5] = [
    "FloatEncoder",
    "IntegerEncoder",
    "IdentityEncoder",
    "PayloadEncoder",
    "AbstractEncoder",
];

/// `NodeStateResourceLoader.newInstance(name, PayloadEncoder.class)`:
/// `findClass`, then the no-argument constructor, every `Exception`
/// wrapped as "Failed to create instance of".
fn load_encoder(name: &str) -> AnalysisResult<Encoder> {
    let failed = |cause: JavaException| {
        JavaException::runtime(format!("Failed to create instance of {name}")).caused_by(cause)
    };
    let class = match super::super::osgi::find_class(name, |class| {
        class.in_oak_lucene()
            && class
                .name
                .strip_prefix(PACKAGE)
                .is_some_and(|simple| ENCODERS.contains(&simple))
    }) {
        Ok(class) => class,
        Err(super::super::osgi::ClassFailure::Exception(cause)) => return Err(failed(cause).into()),
        Err(other) => return Err(other.into()),
    };
    match class.name.strip_prefix(PACKAGE) {
        Some("FloatEncoder") => Ok(Encoder::Float),
        Some("IntegerEncoder") => Ok(Encoder::Integer),
        Some("IdentityEncoder") => Ok(Encoder::Identity),
        Some("PayloadEncoder") => Err(failed(JavaException::new(
            "java.lang.NoSuchMethodException",
            format!("{name}.<init>()"),
        ))
        .into()),
        _ => Err(failed(JavaException::without_message(
            "java.lang.InstantiationException",
        ))
        .into()),
    }
}

/// `DelimitedPayloadTokenFilter`: the part after the first delimiter is
/// encoded as the payload and cut from the term.
pub(crate) struct DelimitedPayloadTokenFilter {
    input: Box<dyn TokenStream>,
    delimiter: u16,
    encoder: Option<Encoder>,
}

impl TokenStream for DelimitedPayloadTokenFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if !self.input.increment_token(attributes)? {
            return Ok(false);
        }
        let Some(at) = attributes
            .term
            .iter()
            .position(|&unit| unit == self.delimiter)
        else {
            attributes.payload = None;
            return Ok(true);
        };
        let Some(encoder) = self.encoder else {
            return Err(JavaException::null_pointer().into());
        };
        attributes.payload = Some(encoder.encode(&attributes.term[at + 1..])?);
        attributes.term.truncate(at);
        Ok(true)
    }

    delegate_to_input!();
}

/// `DelimitedPayloadTokenFilterFactory`.
pub(crate) struct DelimitedPayloadTokenFilterFactory {
    encoder_class: String,
    delimiter: u16,
    encoder: Option<Encoder>,
}

impl DelimitedPayloadTokenFilterFactory {
    /// `DelimitedPayloadTokenFilterFactory(args)`.
    pub(crate) fn construct(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let encoder_class = arguments.require("encoder")?;
        let delimiter = arguments.get_char("delimiter", u16::from(b'|'))?;
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            encoder_class,
            delimiter,
            encoder: None,
        }))
    }
}

impl TokenFilterFactory for DelimitedPayloadTokenFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(Box::new(DelimitedPayloadTokenFilter {
            input,
            delimiter: self.delimiter,
            encoder: self.encoder,
        }))
    }

    fn inform(&mut self, _loader: &ResourceLoader<'_>) -> AnalysisResult<()> {
        self.encoder = Some(match self.encoder_class.as_str() {
            "float" => Encoder::Float,
            "integer" => Encoder::Integer,
            "identity" => Encoder::Identity,
            other => load_encoder(other)?,
        });
        Ok(())
    }

    fn is_resource_loader_aware(&self) -> bool {
        true
    }
}

/// `NumericPayloadTokenFilter`: a fixed float payload on tokens of one type.
pub(crate) struct NumericPayloadTokenFilter {
    input: Box<dyn TokenStream>,
    payload: Vec<u8>,
    type_match: String,
}

impl TokenStream for NumericPayloadTokenFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if !self.input.increment_token(attributes)? {
            return Ok(false);
        }
        if attributes.token_type == self.type_match {
            attributes.payload = Some(self.payload.clone());
        }
        Ok(true)
    }

    delegate_to_input!();
}

/// `NumericPayloadTokenFilterFactory`.
pub(crate) struct NumericPayloadTokenFilterFactory {
    payload: f32,
    type_match: String,
}

impl NumericPayloadTokenFilterFactory {
    /// `NumericPayloadTokenFilterFactory(args)`: `requireFloat` then
    /// `require`.
    pub(crate) fn construct(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let payload = parse_float(&arguments.require("payload")?)?;
        let type_match = arguments.require("typeMatch")?;
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            payload,
            type_match,
        }))
    }
}

impl TokenFilterFactory for NumericPayloadTokenFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(Box::new(NumericPayloadTokenFilter {
            input,
            payload: encode_float(self.payload),
            type_match: self.type_match.clone(),
        }))
    }
}

/// `TokenOffsetPayloadTokenFilter`: the offsets, big-endian, as payload.
pub(crate) struct TokenOffsetPayloadTokenFilter {
    input: Box<dyn TokenStream>,
}

impl TokenStream for TokenOffsetPayloadTokenFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if !self.input.increment_token(attributes)? {
            return Ok(false);
        }
        let mut payload = encode_int(attributes.start_offset);
        payload.extend_from_slice(&encode_int(attributes.end_offset));
        attributes.payload = Some(payload);
        Ok(true)
    }

    delegate_to_input!();
}

/// `TypeAsPayloadTokenFilter`: a non-empty type, UTF-8, as payload.
pub(crate) struct TypeAsPayloadTokenFilter {
    input: Box<dyn TokenStream>,
}

impl TokenStream for TypeAsPayloadTokenFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if !self.input.increment_token(attributes)? {
            return Ok(false);
        }
        if !attributes.token_type.is_empty() {
            attributes.payload = Some(attributes.token_type.as_bytes().to_vec());
        }
        Ok(true)
    }

    delegate_to_input!();
}

/// The parameterless payload factories.
pub(crate) enum PlainPayloadFilterFactory {
    /// `TokenOffsetPayloadTokenFilterFactory`.
    TokenOffset,
    /// `TypeAsPayloadTokenFilterFactory`.
    TypeAs,
}

impl PlainPayloadFilterFactory {
    /// `TokenOffsetPayloadTokenFilterFactory(args)`.
    pub(crate) fn token_offset(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        arguments.ensure_consumed()?;
        Ok(Box::new(Self::TokenOffset))
    }

    /// `TypeAsPayloadTokenFilterFactory(args)`.
    pub(crate) fn type_as(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        arguments.ensure_consumed()?;
        Ok(Box::new(Self::TypeAs))
    }
}

impl TokenFilterFactory for PlainPayloadFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(match self {
            Self::TokenOffset => Box::new(TokenOffsetPayloadTokenFilter { input }),
            Self::TypeAs => Box::new(TypeAsPayloadTokenFilter { input }),
        })
    }
}
