//! The security handler against the image's `PDFBox`: the vectors under
//! `tests/fixtures/tika/pdf-crypt` (see its README), in the notation
//! `GenPdfCrypt.java` writes.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::rc::Rc;

use super::{SecurityHandler, is_invalid_password};
use crate::sha256::lower_hex;
use crate::tika::pdf::cos::{Dictionary, Object, ObjectKey, Objects, PdfError, Stream};

/// The fixture directory's files (`tests/fixtures/tika/pdf-crypt.pack.zip`).
fn fixtures() -> BTreeMap<String, Vec<u8>> {
    crate::tika::test_fixtures::files("pdf-crypt")
}

/// One text file of the fixture directory.
fn text(name: &str) -> String {
    crate::tika::test_fixtures::text("pdf-crypt", name)
}

/// The hexadecimal string as bytes.
fn unhex(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
        .collect()
}

/// The notation's tokens.
type Tokens<'a> = std::iter::Peekable<std::str::SplitWhitespace<'a>>;

/// One object from the token stream.
fn parse(tokens: &mut Tokens<'_>) -> Object {
    let token = tokens.next().expect("a token");
    let (tag, rest) = token.split_at(1);
    match tag {
        "n" => Object::Null,
        "t" => Object::Boolean(true),
        "f" => Object::Boolean(false),
        "i" => Object::Integer(rest.parse().unwrap()),
        "r" => Object::Real(crate::tika::pdf::cos::Real::from_f32(f32::from_bits(
            u32::from_str_radix(rest, 16).unwrap(),
        ))),
        "/" => Object::Name(Rc::from(String::from_utf8(unhex(rest)).unwrap())),
        "s" => Object::String(unhex(rest).into()),
        "R" => {
            let (number, generation) = rest.split_once('.').unwrap();
            Object::Reference(ObjectKey {
                number: number.parse().unwrap(),
                generation: generation.parse().unwrap(),
            })
        }
        "[" => {
            let mut items = Vec::new();
            while tokens.next_if_eq(&"]").is_none() {
                items.push(parse(tokens));
            }
            Object::Array(Rc::new(items))
        }
        "<" => Object::Dictionary(Rc::new(parse_dictionary(tokens))),
        "S" => {
            assert_eq!(tokens.next(), Some("<<"));
            let dictionary = parse_dictionary(tokens);
            let data = tokens.next().unwrap().strip_prefix('x').unwrap();
            Object::Stream(Rc::new(Stream {
                dictionary,
                data: unhex(data).into(),
            }))
        }
        other => panic!("unknown token {other}{rest}"),
    }
}

/// A dictionary's entries up to `>>` (the `<<` consumed).
fn parse_dictionary(tokens: &mut Tokens<'_>) -> Dictionary {
    let mut dictionary = Dictionary::new();
    loop {
        let token = tokens.next().unwrap();
        if token == ">>" {
            return dictionary;
        }
        let name = String::from_utf8(unhex(token.strip_prefix('/').unwrap())).unwrap();
        let value = parse(tokens);
        dictionary.set(&name, value);
    }
}

/// The object in the generator's notation.
fn serialise(object: &Object) -> String {
    match object {
        Object::Null => "n".to_owned(),
        Object::Boolean(value) => (if *value { "t" } else { "f" }).to_owned(),
        Object::Integer(value) => format!("i{value}"),
        Object::Real(real) => format!("r{:08x}", real.value.to_bits()),
        Object::Name(name) => format!("/{}", lower_hex(name.as_bytes())),
        Object::String(bytes) => format!("s{}", lower_hex(bytes)),
        Object::Reference(key) => format!("R{}.{}", key.number, key.generation),
        Object::Array(items) => {
            let mut text = "[".to_owned();
            for item in items.iter() {
                text.push(' ');
                text.push_str(&serialise(item));
            }
            text + " ]"
        }
        Object::Dictionary(dictionary) => serialise_dictionary(dictionary),
        Object::Stream(stream) => format!(
            "S {} x{}",
            serialise_dictionary(&stream.dictionary),
            lower_hex(&stream.data)
        ),
    }
}

/// A dictionary in the generator's notation.
fn serialise_dictionary(dictionary: &Dictionary) -> String {
    let mut text = "<<".to_owned();
    for (name, value) in dictionary.entries() {
        write!(
            text,
            " /{} {}",
            lower_hex(name.as_bytes()),
            serialise(value)
        )
        .unwrap();
    }
    text + " >>"
}

/// The whole of `text` as one object.
fn parse_all(text: &str) -> Object {
    let mut tokens = text.split_whitespace().peekable();
    let object = parse(&mut tokens);
    assert_eq!(tokens.next(), None, "trailing tokens in {text}");
    object
}

/// What the handler made of one `RESULT` line's case.
fn check_result(result: &Result<SecurityHandler, PdfError>, expected: &str, case: &str) {
    if let Some(ok) = expected.strip_prefix("OK ") {
        let fields: Vec<&str> = ok.split(' ').collect();
        let handler = result
            .as_ref()
            .unwrap_or_else(|error| panic!("{case}: {error:?}, expected {ok}"));
        assert_eq!(lower_hex(&handler.key), fields[0], "{case}: key");
        assert_eq!(
            handler.permissions().to_string(),
            fields[1],
            "{case}: permissions"
        );
        assert_eq!(handler.aes, fields[2] == "1", "{case}: AES");
        assert_eq!(
            handler.decrypt_metadata,
            fields[3] == "1",
            "{case}: metadata"
        );
        return;
    }
    let error = expected.strip_prefix("ERR ").unwrap();
    let (class, message) = error.split_once(' ').unwrap();
    let actual = result
        .as_ref()
        .err()
        .unwrap_or_else(|| panic!("{case}: succeeded, expected {error}"));
    assert_eq!(actual, &PdfError::Io(message.to_owned()), "{case}");
    assert_eq!(
        is_invalid_password(actual),
        class.ends_with("InvalidPasswordException"),
        "{case}"
    );
}

/// One `STR`, `OBJ` or `STM` line against the handler.
fn check_payload(handler: &SecurityHandler, line: &str, case: &str) {
    let (kind, rest) = line.split_once(' ').unwrap();
    let mut fields = rest.splitn(3, ' ');
    let key = ObjectKey {
        number: fields.next().unwrap().parse().unwrap(),
        generation: fields.next().unwrap().parse().unwrap(),
    };
    let (input, expected) = fields.next().unwrap().split_once(" | ").unwrap();
    let input = parse_all(input);
    let objects = Objects::default();
    let actual = match (kind, &input) {
        ("STR", Object::String(bytes)) => handler
            .decrypt_string(key, bytes)
            .map(|bytes| Object::String(bytes.into())),
        ("STM", Object::Stream(stream)) => {
            let object = handler.decrypt_stream_object(key, stream, &objects);
            let data = handler.decrypt_stream(key, &stream.dictionary, &stream.data, &objects);
            assert_eq!(
                data,
                object.clone().map(|stream| stream.data.to_vec()),
                "{case}: {line}"
            );
            object.map(|stream| Object::Stream(stream.into()))
        }
        ("OBJ", _) => handler.decrypt_object(key, &input, &objects),
        _ => panic!("{case}: bad line {line}"),
    };
    if let Some(ok) = expected.strip_prefix("OK ") {
        let actual = actual.unwrap_or_else(|error| panic!("{case}: {error:?} for {line}"));
        assert_eq!(serialise(&actual), ok, "{case}: {line}");
    } else {
        let (_, message) = expected
            .strip_prefix("ERR ")
            .unwrap()
            .split_once(' ')
            .unwrap();
        assert_eq!(
            actual,
            Err(PdfError::Io(message.to_owned())),
            "{case}: {line}"
        );
    }
}

/// The handler for a `DICT`/`ENCRYPT` and `ID` pair.
fn handler_for(dictionary: &str, id: &str) -> Result<SecurityHandler, PdfError> {
    let Object::Dictionary(encrypt) = parse_all(dictionary) else {
        panic!("not a dictionary: {dictionary}");
    };
    let id = (id != "absent").then(|| match parse_all(id) {
        Object::Array(items) => items,
        other => panic!("not an array: {other:?}"),
    });
    SecurityHandler::with_document_id(
        &encrypt,
        &Objects::default(),
        id.as_ref().map(|items| &items[..]),
    )
}

/// Runs every case of a vector file; the number of payload lines checked.
fn run_vectors(text: &str, name: &str) -> usize {
    let mut case = name.to_owned();
    let mut dictionary = String::new();
    let mut id = String::new();
    let mut handler = None;
    let mut payloads = 0;
    for line in text.lines() {
        let (kind, rest) = line.split_once(' ').unwrap();
        match kind {
            "CASE" => case = format!("{name}: {rest}"),
            "DICT" | "ENCRYPT" => dictionary = rest.to_owned(),
            "ID" => id = rest.to_owned(),
            "RESULT" => {
                let result = handler_for(&dictionary, &id);
                check_result(&result, rest, &case);
                handler = result.ok();
            }
            _ => {
                check_payload(handler.as_ref().unwrap(), line, &case);
                payloads += 1;
            }
        }
    }
    payloads
}

/// The documents `PDFBox` encrypted: the handler `PDDocument.load(…, "")`
/// prepares, and every object before and after decryption.
#[test]
fn decrypts_documents_as_pdfbox() {
    let mut documents = 0;
    let mut objects = 0;
    for (name, bytes) in fixtures() {
        if !name.ends_with(".vectors") {
            continue;
        }
        let text = String::from_utf8(bytes).unwrap();
        objects += run_vectors(&text, &name);
        documents += 1;
    }
    assert!(documents >= 9, "{documents} documents");
    assert!(objects >= 40, "{objects} objects");
}

/// Crafted and fuzzed encryption dictionaries, and strings, objects and
/// streams decrypted by each handler.
#[test]
fn prepares_and_decrypts_as_pdfbox() {
    let text = text("handlers.txt");
    let cases = text
        .lines()
        .filter(|line| line.starts_with("CASE "))
        .count();
    let payloads = run_vectors(&text, "handlers.txt");
    assert!(cases >= 1000, "{cases} cases");
    assert!(payloads >= 1000, "{payloads} payloads");
}

/// The fixture PDFs carry the dictionaries the vectors were dumped from.
#[test]
fn fixture_documents_hold_their_encrypt_dictionaries() {
    let fixtures = fixtures();
    for name in ["rc4-40-r2", "aes-128", "aes-256", "user-password"] {
        let bytes = &fixtures[&format!("{name}.pdf")];
        let vectors = std::str::from_utf8(&fixtures[&format!("{name}.vectors")]).unwrap();
        let encrypt = vectors
            .lines()
            .next()
            .unwrap()
            .strip_prefix("ENCRYPT ")
            .unwrap();
        let Object::Dictionary(encrypt) = parse_all(encrypt) else {
            panic!("{name}");
        };
        let Some(Object::String(user)) = encrypt.get("U") else {
            panic!("{name}: /U");
        };
        let hex = lower_hex(user).to_uppercase();
        let text = String::from_utf8_lossy(bytes).to_uppercase();
        assert!(text.contains(&hex), "{name}: /U <{hex}> not in the file");
    }
}

/// `decrypt_stream` and `decrypt_stream_object` resolve an indirect
/// `/Type`; references inside dictionaries stay.
#[test]
fn handles_references() {
    let text = text("rc4-128.vectors");
    let mut lines = text.lines();
    let encrypt = lines.next().unwrap().strip_prefix("ENCRYPT ").unwrap();
    let id = lines.next().unwrap().strip_prefix("ID ").unwrap();
    let handler = handler_for(encrypt, id).unwrap();
    let key = ObjectKey {
        number: 9,
        generation: 0,
    };
    let type_key = ObjectKey {
        number: 3,
        generation: 0,
    };
    let mut dictionary = Dictionary::new();
    dictionary.set("Type", Object::Reference(type_key));
    // Unresolved, the reference is `COSNull`: not a name, so decrypted.
    assert_eq!(
        handler.decrypt_stream(key, &dictionary, b"data", &Objects::default()),
        handler.decrypt_data(key, b"data")
    );
    let mut objects = Objects::default();
    objects
        .table
        .insert(type_key, Ok(Object::Name("XRef".into())));
    assert_eq!(
        handler.decrypt_stream(key, &dictionary, b"data", &objects),
        Ok(b"data".to_vec())
    );
    let stream = Stream {
        dictionary,
        data: b"data".to_vec().into(),
    };
    assert_eq!(
        handler.decrypt_stream_object(key, &stream, &objects),
        Ok(stream.clone())
    );
    let array = Object::Array(Rc::new(vec![Object::Reference(type_key)]));
    assert_eq!(
        handler.decrypt_object(key, &array, &objects),
        Ok(array.clone())
    );
}

/// `new PDEncryption` and `getSecurityHandler` in the image (`PubSec.java`
/// under the image's JVM): a UTF-16 string names `Standard` as well as the
/// name does; `/Adobe.PubSec` dies linking `PublicKeySecurityHandler`
/// without Bouncy Castle; a `PDFDocEncoding` string is decoded for the
/// message.
#[test]
fn filters_resolve_as_the_image_does() {
    let check = |filter: Object| {
        let mut encrypt = Dictionary::new();
        encrypt.set("Filter", filter);
        SecurityHandler::check_filter(&encrypt, &Objects::default())
    };
    let utf16: Vec<u8> = [0xFE, 0xFF]
        .into_iter()
        .chain("Standard".bytes().flat_map(|byte| [0, byte]))
        .collect();
    assert_eq!(check(Object::String(utf16.into())), Ok(()));
    assert_eq!(
        check(Object::Name("Adobe.PubSec".into())),
        Err(PdfError::Runtime(
            "NoClassDefFoundError: org/bouncycastle/cms/CMSException".to_owned()
        ))
    );
    assert_eq!(
        check(Object::String(b"Std\x80\x18".to_vec().into())),
        Err(PdfError::Io(
            "No security handler for filter Std\u{2022}\u{02D8}".to_owned()
        ))
    );
}
