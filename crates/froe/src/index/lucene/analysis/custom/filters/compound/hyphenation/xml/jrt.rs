//! The image JDK's module image as a `jrt:/<module>/<name>` URL reads it,
//! from the recorded data in `data/image/jrt/` (its README gives the
//! format and origin): each resource's size and the bytes of it carried.
//!
//! Spec: `docs/clean-room/spec-java-net-uri-url.md` §4. Written
//! clean-room; no JDK or prior-port source consulted.

use super::super::super::super::super::image::EagerFailure;
use std::collections::HashMap;
use std::sync::OnceLock;

/// One line per resource: `<shared> <suffix> <size> <carried> [!<offset>:<bits>]`.
const LISTING: &str = include_str!("../../../../data/image/jrt/listing.txt");
/// The carried bytes, in listing order.
const CONTENT: &[u8] = include_bytes!("../../../../data/image/jrt/contents.bin");

/// A resource of the module image.
#[derive(Clone, Copy, Debug)]
pub(super) struct Resource {
    /// The carried bytes (all of them when as many as `size`).
    pub(super) bytes: &'static [u8],
    /// The resource's size.
    pub(super) size: usize,
    /// The first eager `UTF8Reader` failure past the carried bytes.
    pub(super) eager: Option<EagerFailure>,
}

/// Every resource by `module/name`, in listing order.
fn resources() -> &'static (Vec<String>, HashMap<String, Resource>) {
    static RESOURCES: OnceLock<(Vec<String>, HashMap<String, Resource>)> = OnceLock::new();
    RESOURCES.get_or_init(|| {
        let mut order = Vec::new();
        let mut map = HashMap::new();
        let mut previous = String::new();
        let mut at = 0;
        for line in LISTING.lines() {
            let fields: Vec<&str> = line.split(' ').collect();
            let [shared, suffix, size, carried, rest @ ..] = fields.as_slice() else {
                continue;
            };
            let shared: usize = shared.parse().unwrap_or(0);
            let mut name: String = previous.chars().take(shared).collect();
            name.push_str(suffix);
            let size: usize = size.parse().unwrap_or(0);
            let carried: usize = carried.parse().unwrap_or(0);
            let eager = rest.first().and_then(|field| {
                let (offset, bits) = field.strip_prefix('!')?.split_once(':')?;
                Some(EagerFailure {
                    offset: offset.parse().ok()?,
                    bits: u32::from_str_radix(bits, 16).ok()?,
                })
            });
            let bytes = CONTENT.get(at..at + carried).unwrap_or_default();
            at += carried;
            map.insert(name.clone(), Resource { bytes, size, eager });
            order.push(name.clone());
            previous = name;
        }
        (order, map)
    })
}

/// The resource `name` of `module`, looked up exactly.
pub(super) fn find(module: &str, name: &str) -> Option<Resource> {
    resources().1.get(&format!("{module}/{name}")).copied()
}

/// Every resource, as `module/name`.
#[cfg(test)]
pub(super) fn all() -> impl Iterator<Item = (&'static str, Resource)> {
    let (order, map) = resources();
    order.iter().map(|name| (name.as_str(), map[name]))
}

#[cfg(test)]
mod tests {
    use super::{CONTENT, all, find};

    #[test]
    fn the_listing_carries_every_byte_once() {
        let resources: Vec<_> = all().collect();
        assert_eq!(resources.len(), 28_446);
        let carried: usize = resources
            .iter()
            .map(|(_, resource)| resource.bytes.len())
            .sum();
        assert_eq!(carried, CONTENT.len());
        let object = find("java.base", "java/lang/Object.class").expect("Object.class");
        assert!(object.bytes.starts_with(&[0xCA, 0xFE, 0xBA, 0xBE]));
        assert!(find("java.base", "java/lang/../lang/Object.class").is_none());
    }
}
