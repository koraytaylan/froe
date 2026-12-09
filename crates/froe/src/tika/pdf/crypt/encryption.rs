//! `PDEncryption` and `PDCryptFilterDictionary`: the encryption
//! dictionary's getters, with their defaults, `Arrays.copyOf` lengths and
//! `(COSString)` casts.

use crate::tika::pdf::cos::{Dictionary, Object, Objects, PdfError, PdfResult};

use super::java_runtime;

/// `COSDictionary.getInt(key, default)`: a number's `intValue`, else the
/// default.
pub(super) fn get_int(
    dictionary: &Dictionary,
    objects: &Objects,
    key: &str,
    default: i32,
) -> PdfResult<i32> {
    Ok(objects
        .lookup(dictionary, key)?
        .and_then(|value| value.as_i32())
        .unwrap_or(default))
}

/// `COSDictionary.getCOSName(key)`: the resolved value if it is a name.
pub(super) fn get_name(
    dictionary: &Dictionary,
    objects: &Objects,
    key: &str,
) -> PdfResult<Option<String>> {
    Ok(match objects.lookup(dictionary, key)? {
        Some(Object::Name(name)) => Some(name.to_string()),
        _ => None,
    })
}

/// `(COSString) dictionary.getDictionaryObject(key)` and `getBytes()`:
/// absent → `None`; anything but a string → `ClassCastException`.
pub(super) fn get_string(
    dictionary: &Dictionary,
    objects: &Objects,
    key: &str,
) -> PdfResult<Option<Vec<u8>>> {
    match objects.lookup(dictionary, key)? {
        None => Ok(None),
        Some(Object::String(bytes)) => Ok(Some(bytes.to_vec())),
        Some(_) => Err(java_runtime("ClassCastException")),
    }
}

/// `Arrays.copyOf(bytes, length)`: truncated or zero-padded.
pub(super) fn copy_of(mut bytes: Vec<u8>, length: usize) -> Vec<u8> {
    bytes.resize(length, 0);
    bytes
}

/// `PDEncryption.getFilter()` (`getNameAsString`): a name, or a string
/// decoded as `COSString.getString` does. Only strings of printable ASCII
/// without a byte-order mark are decoded (`PDFDocEncoding` maps those to
/// themselves); others answer Unsupported.
pub(super) fn filter(encrypt: &Dictionary, objects: &Objects) -> PdfResult<Option<String>> {
    match objects.lookup(encrypt, "Filter")? {
        Some(Object::Name(name)) => Ok(Some(name.to_string())),
        Some(Object::String(bytes)) => {
            if bytes.iter().all(|byte| (0x20..0x7f).contains(byte)) {
                Ok(Some(bytes.iter().map(|byte| char::from(*byte)).collect()))
            } else {
                Err(PdfError::Unsupported(
                    "an /Encrypt /Filter string outside printable ASCII".to_owned(),
                ))
            }
        }
        _ => Ok(None),
    }
}

/// `PDEncryption.isEncryptMetaData()`: a boolean's value, else true.
pub(super) fn is_encrypt_metadata(encrypt: &Dictionary, objects: &Objects) -> PdfResult<bool> {
    Ok(match objects.lookup(encrypt, "EncryptMetadata")? {
        Some(Object::Boolean(value)) => value,
        _ => true,
    })
}

/// `getStreamFilterName()` / `getStringFilterName()`: the name, or
/// `Identity` when absent or not a name.
pub(super) fn filter_name(encrypt: &Dictionary, objects: &Objects, key: &str) -> PdfResult<String> {
    Ok(get_name(encrypt, objects, key)?.unwrap_or_else(|| "Identity".to_owned()))
}

/// `getStdCryptFilterDictionary().getCryptFilterMethod()`: `/CF` and its
/// `/StdCF` must be dictionaries (a stream counts, as `instanceof
/// COSDictionary` does); `None` when either is not, or `/CFM` is not a
/// name.
pub(super) fn standard_crypt_filter_method(
    encrypt: &Dictionary,
    objects: &Objects,
) -> PdfResult<Option<String>> {
    let Some(filters) = objects.lookup(encrypt, "CF")? else {
        return Ok(None);
    };
    let Some(filters) = filters.as_dictionary() else {
        return Ok(None);
    };
    let Some(standard) = objects.lookup(filters, "StdCF")? else {
        return Ok(None);
    };
    match standard.as_dictionary() {
        Some(standard) => get_name(standard, objects, "CFM"),
        None => Ok(None),
    }
}

/// `getOwnerKey()` / `getUserKey()`: the string copied to 32 bytes for
/// revisions up to 4 and 48 for 5 and 6, as is otherwise.
pub(super) fn password_key(
    encrypt: &Dictionary,
    objects: &Objects,
    key: &str,
    revision: i32,
) -> PdfResult<Option<Vec<u8>>> {
    Ok(
        get_string(encrypt, objects, key)?.map(|bytes| match revision {
            ..=4 => copy_of(bytes, 32),
            5 | 6 => copy_of(bytes, 48),
            _ => bytes,
        }),
    )
}

/// `getOwnerEncryptionKey()` / `getUserEncryptionKey()`: copied to 32
/// bytes.
pub(super) fn file_key(
    encrypt: &Dictionary,
    objects: &Objects,
    key: &str,
) -> PdfResult<Option<Vec<u8>>> {
    Ok(get_string(encrypt, objects, key)?.map(|bytes| copy_of(bytes, 32)))
}

/// `getDocumentIDBytes(documentIDArray)`: the first element's bytes, empty
/// without an array or with an empty one; `COSArray.getObject(0)` resolves
/// a reference and answers `COSNull` as null (`NullPointerException`), and
/// anything but a string fails the cast.
pub(super) fn document_id_bytes(
    document_id: Option<&[Object]>,
    objects: &Objects,
) -> PdfResult<Vec<u8>> {
    let Some(first) = document_id.and_then(<[Object]>::first) else {
        return Ok(Vec::new());
    };
    match objects.resolve(first)? {
        Object::String(bytes) => Ok(bytes.to_vec()),
        Object::Null => Err(java_runtime("NullPointerException")),
        _ => Err(java_runtime("ClassCastException")),
    }
}
