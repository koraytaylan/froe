//! The image JDK's module image as a `jrt:` URL reads it
//! (`JavaRuntimeURLConnection`): `ImageReader.findLocation(module, name)`,
//! an exact match of `/module/name` against the image's resources, and the
//! resource's bytes, carried as `data/image/jrt/` says.

use super::super::super::super::super::image::EagerFailure;
use std::collections::HashMap;
use std::sync::OnceLock;

const LISTING: &str = include_str!("../../../../data/image/jrt/listing.txt");
const CONTENT: &[u8] = include_bytes!("../../../../data/image/jrt/contents.bin");

/// One resource of the module image.
#[derive(Debug)]
pub(super) struct Resource {
    /// Its size.
    pub(super) size: usize,
    /// Its carried first bytes.
    pub(super) bytes: &'static [u8],
    /// `UTF8Reader`'s first eager failure past them.
    pub(super) eager: Option<EagerFailure>,
}

/// The listing's escapes: `\s` a space, `\\` a backslash, `\uXXXX` a
/// UTF-16 unit.
fn unescape(text: &str) -> String {
    let mut units: Vec<u16> = Vec::new();
    let mut chars = text.chars();
    while let Some(unit) = chars.next() {
        if unit != '\\' {
            units.extend(unit.encode_utf16(&mut [0; 2]).iter());
            continue;
        }
        match chars.next() {
            Some('s') => units.push(u16::from(b' ')),
            Some('u') => {
                let code: String = chars.by_ref().take(4).collect();
                units.push(u16::from_str_radix(&code, 16).unwrap_or(0xFFFD));
            }
            Some(other) => units.extend(other.encode_utf16(&mut [0; 2]).iter()),
            None => {}
        }
    }
    String::from_utf16_lossy(&units)
}

/// Every resource by `module/name`.
fn resources() -> &'static HashMap<String, Resource> {
    static RESOURCES: OnceLock<HashMap<String, Resource>> = OnceLock::new();
    RESOURCES.get_or_init(|| {
        let mut out = HashMap::new();
        let mut previous = String::new();
        let mut at = 0;
        for line in LISTING.lines() {
            let fields: Vec<&str> = line.split(' ').collect();
            let (Some(shared), Some(suffix), Some(size), Some(carried)) = (
                fields.first().and_then(|field| field.parse::<usize>().ok()),
                fields.get(1),
                fields.get(2).and_then(|field| field.parse::<usize>().ok()),
                fields.get(3).and_then(|field| field.parse::<usize>().ok()),
            ) else {
                continue;
            };
            let prefix: String = previous.chars().take(shared).collect();
            let name = format!("{prefix}{}", unescape(suffix));
            let eager = fields.get(4).and_then(|field| {
                let (offset, bits) = field.strip_prefix('!')?.split_once(':')?;
                Some(EagerFailure {
                    offset: offset.parse().ok()?,
                    bits: u32::from_str_radix(bits, 16).ok()?,
                })
            });
            let bytes = CONTENT.get(at..at + carried).unwrap_or_default();
            at += carried;
            out.insert(name.clone(), Resource { size, bytes, eager });
            previous = name;
        }
        out
    })
}

/// Every resource, by `module/name`, in no order.
#[cfg(test)]
pub(super) fn all() -> impl Iterator<Item = (&'static str, &'static Resource)> {
    resources()
        .iter()
        .map(|(name, resource)| (name.as_str(), resource))
}

/// `findLocation(module, name)`: the resource `/module/name`, if any.
pub(super) fn find(module: &str, name: &str) -> Option<&'static Resource> {
    resources().get(&format!("{module}/{name}"))
}

#[cfg(test)]
mod tests {
    use super::{CONTENT, find, resources};

    #[test]
    fn the_listing_accounts_for_every_carried_byte() {
        let carried: usize = resources()
            .values()
            .map(|resource| resource.bytes.len())
            .sum();
        assert_eq!(carried, CONTENT.len());
        assert_eq!(resources().len(), 28_446);
        let manifest = find(
            "java.base",
            "META-INF/services/java.nio.file.spi.FileSystemProvider",
        );
        assert_eq!(manifest.map(|resource| resource.size), Some(41));
        assert!(find("java.base", "java/lang").is_none());
    }
}
