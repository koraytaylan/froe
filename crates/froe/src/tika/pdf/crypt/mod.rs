//! `PDFBox` 2.0.35's standard security handler
//! (`org.apache.pdfbox.pdmodel.encryption`) for the password Tika 1.28.5
//! opens every PDF with, `""`.
//!
//! Tika's `PDFParser` takes the password from a `PasswordProvider` in the
//! `ParseContext`, else the `org.apache.tika.parser.pdf.password`
//! metadata, else `""`; Oak supplies neither, so `PDDocument.load(…, "")`
//! runs. An `InvalidPasswordException` from it (the message
//! [`INVALID_PASSWORD`]) makes Tika set
//! `pdf:encrypted=true` and throw `EncryptedDocumentException`; any other
//! exception leaves the parser as it is.
//!
//! [`SecurityHandler::with_document_id`] is `COSParser.prepareDecryption`'s `try`
//! block: `new PDEncryption(dictionary)`, `getSecurityHandler()` and
//! `StandardSecurityHandler.prepareForDecryption`, with the `catch` that
//! turns a runtime exception into `IOException("Error (<class>) while
//! creating security handler for decryption")`. The decrypt methods are
//! `SecurityHandler.decrypt`, `decryptString` and `decryptStream`.
//!
//! Within this module a [`PdfError::Runtime`] carries the Java exception's
//! simple class name, which is all that `catch` keeps.
//!
//! The public-key handler (`/Filter /Adobe.PubSec`) never gets that far
//! in the image: see [`SecurityHandler::check_filter`].
//! [`SecurityHandler::decrypt_stream_object`] resolves an indirect
//! `/Type`.

mod aes;
mod encryption;
mod rc4;
mod sha512;
mod standard;
#[cfg(test)]
mod tests;

use crate::md5::md5;
use crate::tika::pdf::cos::{Dictionary, Object, ObjectKey, Objects, PdfError, PdfResult, Stream};

use self::aes::{Aes, decrypt_cbc_padded};
use self::encryption::filter;
use self::rc4::rc4;

/// `InvalidPasswordException`'s message when `""` is neither the owner
/// nor the user password.
pub(crate) const INVALID_PASSWORD: &str = "Cannot decrypt PDF, the password is incorrect";

/// Whether `error` is the `InvalidPasswordException` (Tika's
/// `EncryptedDocumentException` case) rather than another `IOException`.
#[cfg(test)]
pub(crate) fn is_invalid_password(error: &PdfError) -> bool {
    matches!(error, PdfError::Io(message) if message == INVALID_PASSWORD)
}

/// A Java runtime exception, by simple class name.
fn java_runtime(class: &str) -> PdfError {
    PdfError::Runtime(class.to_owned())
}

/// `SecurityHandler.AES_SALT`, appended to the object key for AES.
const AES_SALT: [u8; 4] = [0x73, 0x41, 0x6c, 0x54];

/// The first bytes of an unencrypted XMP packet (PDFBOX-3229).
const XPACKET: &[u8; 10] = b"<?xpacket ";

/// A prepared `StandardSecurityHandler`.
#[derive(Clone, Debug)]
pub(crate) struct SecurityHandler {
    /// `encryptionKey`.
    key: Vec<u8>,
    /// `getCurrentAccessPermission().getPermissionBytes()`.
    permissions: i32,
    /// `isAES()`.
    aes: bool,
    /// `isDecryptMetadata()`.
    decrypt_metadata: bool,
    /// `streamFilterName` (`/V` 4 and above): `/Identity` leaves streams
    /// as they are.
    stream_filter: Option<String>,
    /// `stringFilterName` (`/V` 4 and above): `/Identity` leaves strings
    /// as they are.
    string_filter: Option<String>,
}

impl SecurityHandler {
    /// `new PDEncryption(dictionary)` and `getSecurityHandler()`, which
    /// `prepareDecryption` runs before it reads the document's `/ID`:
    /// `SecurityHandlerFactory` makes a handler for `/Standard`; for
    /// `/Adobe.PubSec` it reflects on `PublicKeySecurityHandler`, whose
    /// verification needs Bouncy Castle — an optional import the image
    /// leaves unwired, so `NoClassDefFoundError` (a `LinkageError` no
    /// `catch` there takes); any other name has no handler.
    pub(crate) fn check_filter(encrypt: &Dictionary, objects: &Objects) -> PdfResult<()> {
        match filter(encrypt, objects)?.as_deref() {
            Some("Standard") => Ok(()),
            Some("Adobe.PubSec") => Err(PdfError::Runtime(
                "NoClassDefFoundError: org/bouncycastle/cms/CMSException".to_owned(),
            )),
            other => Err(PdfError::Io(format!(
                "No security handler for filter {}",
                other.unwrap_or("null")
            ))),
        }
    }

    /// `prepareDecryption` with the trailer's `/ID` array as
    /// `getCOSArray(ID)` finds it: its elements as stored (`None` when
    /// `/ID` is absent or not an array). `objects` must hold what `PDFBox`
    /// has loaded at that point.
    pub(crate) fn with_document_id(
        encrypt: &Dictionary,
        objects: &Objects,
        document_id: Option<&[Object]>,
    ) -> PdfResult<Self> {
        Self::check_filter(encrypt, objects)?;
        let prepared =
            standard::prepare(encrypt, objects, document_id).map_err(|error| match error {
                PdfError::Runtime(class) => PdfError::Io(format!(
                    "Error ({class}) while creating security handler for decryption"
                )),
                other => other,
            })?;
        Ok(Self {
            key: prepared.key,
            permissions: prepared.permissions,
            aes: prepared.aes,
            decrypt_metadata: prepared.decrypt_metadata,
            stream_filter: prepared.stream_filter,
            string_filter: prepared.string_filter,
        })
    }

    /// `AccessPermission.getPermissionBytes()`: `/P` for the user
    /// password, `~3` (every permission) for the owner password.
    pub(crate) fn permissions(&self) -> i32 {
        self.permissions
    }

    /// `decryptString`: the string's bytes afterwards. Strings stay as
    /// they are under an `/Identity` string filter, and when decryption
    /// throws (`PDFBox` logs and keeps the encrypted bytes).
    pub(crate) fn decrypt_string(&self, key: ObjectKey, data: &[u8]) -> PdfResult<Vec<u8>> {
        if self.string_filter.as_deref() == Some("Identity") {
            return Ok(data.to_vec());
        }
        match self.decrypt_data(key, data) {
            Err(PdfError::Io(_)) => Ok(data.to_vec()),
            result => result,
        }
    }

    /// `decryptStream`'s effect on the stream's bytes: unchanged under an
    /// `/Identity` stream filter, for `/Type /XRef`, for `/Type
    /// /Metadata` when metadata is not encrypted or the bytes start with
    /// `<?xpacket `; decrypted otherwise (an exception propagates). The
    /// caller still has to decrypt the dictionary's strings and set
    /// `/Length`, as [`SecurityHandler::decrypt_stream_object`] does. A
    /// stream's own `/Crypt` filter plays no part here: `PDFBox` 2.0.35
    /// ignores it when decrypting. `/Type` is resolved through `objects`.
    #[cfg(test)]
    pub(crate) fn decrypt_stream(
        &self,
        key: ObjectKey,
        dictionary: &Dictionary,
        data: &[u8],
        objects: &Objects,
    ) -> PdfResult<Vec<u8>> {
        let kind = match objects.lookup(dictionary, "Type")? {
            Some(Object::Name(name)) => Some(name.to_string()),
            _ => None,
        };
        if self.skips_stream(kind.as_deref(), data) {
            return Ok(data.to_vec());
        }
        self.decrypt_data(key, data)
    }

    /// `decryptStream(stream, number, generation)`: the stream afterwards —
    /// its dictionary decrypted as `decryptDictionary` does, its bytes
    /// decrypted and `/Length` set to their count — or as it was when
    /// `decryptStream` skips it. `/Type` is resolved
    /// through `objects`.
    pub(crate) fn decrypt_stream_object(
        &self,
        key: ObjectKey,
        stream: &Stream,
        objects: &Objects,
    ) -> PdfResult<Stream> {
        let kind = match objects.lookup(&stream.dictionary, "Type")? {
            Some(Object::Name(name)) => Some(name.to_string()),
            _ => None,
        };
        if self.skips_stream(kind.as_deref(), &stream.data) {
            return Ok(stream.clone());
        }
        let mut dictionary = self.decrypt_dictionary(key, &stream.dictionary, objects)?;
        let data = self.decrypt_data(key, &stream.data)?;
        dictionary.set("Length", Object::Integer(data.len() as i64));
        Ok(Stream {
            dictionary,
            data: data.into(),
        })
    }

    /// `SecurityHandler.decrypt(object, number, generation)`: strings,
    /// streams, and the strings inside dictionaries and arrays (direct
    /// values only; references stay). `PDFBox`'s set of already-decrypted
    /// instances is the caller's business: call this once per parsed
    /// object.
    pub(crate) fn decrypt_object(
        &self,
        key: ObjectKey,
        object: &Object,
        objects: &Objects,
    ) -> PdfResult<Object> {
        Ok(match object {
            Object::String(bytes) => Object::String(self.decrypt_string(key, bytes)?.into()),
            Object::Stream(stream) => {
                Object::Stream(self.decrypt_stream_object(key, stream, objects)?.into())
            }
            Object::Dictionary(dictionary) => {
                Object::Dictionary(self.decrypt_dictionary(key, dictionary, objects)?.into())
            }
            Object::Array(items) => Object::Array(
                items
                    .iter()
                    .map(|item| self.decrypt_object(key, item, objects))
                    .collect::<PdfResult<Vec<_>>>()?
                    .into(),
            ),
            other => other.clone(),
        })
    }

    /// `decryptDictionary`: nothing when the dictionary has a `/CF` entry
    /// (PDFBOX-2936); otherwise every string, array and dictionary value,
    /// except a signature's `/Contents` (`/Type /Sig` or `/DocTimeStamp`,
    /// or a string `/Contents` with an array `/ByteRange`).
    fn decrypt_dictionary(
        &self,
        key: ObjectKey,
        dictionary: &Dictionary,
        objects: &Objects,
    ) -> PdfResult<Dictionary> {
        if dictionary.contains("CF") {
            return Ok(dictionary.clone());
        }
        let is_signature = match objects.lookup(dictionary, "Type")? {
            Some(Object::Name(name)) if &*name == "Sig" || &*name == "DocTimeStamp" => true,
            _ => {
                matches!(
                    objects.lookup(dictionary, "Contents")?,
                    Some(Object::String(_))
                ) && matches!(
                    objects.lookup(dictionary, "ByteRange")?,
                    Some(Object::Array(_))
                )
            }
        };
        let mut decrypted = Dictionary::new();
        for (name, value) in dictionary.entries() {
            let value = match value {
                _ if is_signature && name == "Contents" => value.clone(),
                Object::String(_)
                | Object::Array(_)
                | Object::Dictionary(_)
                | Object::Stream(_) => self.decrypt_object(key, value, objects)?,
                _ => value.clone(),
            };
            decrypted.set(name, value);
        }
        Ok(decrypted)
    }

    /// The early returns of `decryptStream`.
    fn skips_stream(&self, kind: Option<&str>, data: &[u8]) -> bool {
        if self.stream_filter.as_deref() == Some("Identity") {
            return true;
        }
        match kind {
            Some("XRef") => true,
            Some("Metadata") => {
                if !self.decrypt_metadata {
                    return true;
                }
                // IOUtils.populateBuffer into a zeroed 10-byte buffer.
                let mut head = [0u8; 10];
                let count = data.len().min(10);
                head[..count].copy_from_slice(&data[..count]);
                &head == XPACKET
            }
            _ => false,
        }
    }

    /// `encryptData(number, generation, data, output, decrypt = true)`:
    /// algorithm 1.A (AES-256 with the file key) or algorithm 1 (RC4 or
    /// AES-128 with the object key).
    fn decrypt_data(&self, key: ObjectKey, data: &[u8]) -> PdfResult<Vec<u8>> {
        if self.aes && self.key.len() == 32 {
            return decrypt_aes_256(&self.key, data);
        }
        let object_key = self.object_key(key);
        if self.aes {
            decrypt_aes_other(&object_key, data)
        } else {
            rc4(&object_key, data)
        }
    }

    /// `calcFinalKey`: MD5 of the file key, the object number's low three
    /// bytes, the generation's low two (and the AES salt), cut to at most
    /// 16 bytes.
    fn object_key(&self, key: ObjectKey) -> Vec<u8> {
        let mut input = self.key.clone();
        input.extend_from_slice(&key.number.to_le_bytes()[..3]);
        input.extend_from_slice(&key.generation.to_le_bytes()[..2]);
        let length = input.len().min(16);
        if self.aes {
            input.extend_from_slice(&AES_SALT);
        }
        md5(&input)[..length].to_vec()
    }
}

/// `prepareAESInitializationVector` when decrypting: `None` (nothing
/// written) for empty data, the IV and the rest otherwise, or the
/// `IOException` for a partial IV.
fn split_iv(data: &[u8]) -> PdfResult<Option<([u8; 16], &[u8])>> {
    if data.is_empty() {
        return Ok(None);
    }
    if data.len() < 16 {
        return Err(PdfError::Io(format!(
            "AES initialization vector not fully read: only {} bytes read instead of 16",
            data.len()
        )));
    }
    let mut iv = [0u8; 16];
    iv.copy_from_slice(&data[..16]);
    Ok(Some((iv, &data[16..])))
}

/// `encryptDataAESother`: `Cipher.update` and `doFinal`; a
/// `GeneralSecurityException` becomes an `IOException`.
fn decrypt_aes_other(key: &[u8], data: &[u8]) -> PdfResult<Vec<u8>> {
    let Some((iv, rest)) = split_iv(data)? else {
        return Ok(Vec::new());
    };
    let cipher = Aes::new(key).map_err(PdfError::Io)?;
    decrypt_cbc_padded(&cipher, &iv, rest)
        .map_err(|failure| PdfError::Io(failure.message.to_owned()))
}

/// `encryptDataAES256`: a `CipherInputStream` copied out; the
/// `GeneralSecurityException` its end raises is swallowed, leaving what the
/// cipher had handed out.
fn decrypt_aes_256(key: &[u8], data: &[u8]) -> PdfResult<Vec<u8>> {
    let Some((iv, rest)) = split_iv(data)? else {
        return Ok(Vec::new());
    };
    let cipher = Aes::new(key).map_err(PdfError::Io)?;
    Ok(decrypt_cbc_padded(&cipher, &iv, rest).unwrap_or_else(|failure| failure.processed))
}
